//! Milestone M2 on hardware: bring up the SI memory controller the way
//! Linux `gmc_v6_0_sw_init` + `gmc_v6_0_hw_init` do (mc_init, mc_program,
//! mc_load_microcode, gart_enable), check every step and log it as
//! `amdgpud: M2 step <name>: ok` or `... FAILED: <reason>` (ERROR level,
//! then exit). The sequences and checks come from amdgpu-logic; this file
//! only reads registers, runs steps and reports.
use std::process;

use amdgpu_logic::gmc::hw_init::{
    hdp_flush_steps, mc_idle_poll, mc_program_steps, readback_checks, D1VGA_CONTROL,
    FAULT_ADDR_REGS, FAULT_STATUS_REGS, HDP_NONSURFACE_BASE, VIEWPORT_SIZE,
};
use amdgpu_logic::gmc::mc_ucode::{
    mc_firmware_name, mc_is_running, mc_load_steps, MC_SEQ_MISC0, MC_SEQ_SUP_CNTL,
};
use amdgpu_logic::gmc::program::{gart_enable_writes, GartParams};
use amdgpu_logic::gmc::regs::MC_VM_FB_LOCATION;
use amdgpu_logic::gmc::setup::{mc_setup, GartTable, McReadings, McSetup, SetupInputs};
use amdgpu_logic::mem::vram_test::probe_pages;
use amdgpu_logic::mem::PAGE_SHIFT;
use amdgpu_logic::pci_ids::Chip;
use amdgpu_logic::si;
use amdgpu_logic::step::{run_steps, OnTimeout, PollTimeout, RegStep};
use amdgpu_logic::ucode::McFirmware;
use amdgpu_logic::RegWrite;
use common::dma::Dma;
use pcid_interface::PciFunctionHandle;

use crate::firmware;
use crate::mmio::Mmio;
use crate::vram::{self, Vram};

/// Pages the VRAM test probes across BAR0 (one per 4 MiB of 256 MiB).
const VRAM_PROBES: u64 = 64;
/// PCI config offset of the subsystem vendor ID.
const PCI_SUBSYSTEM_VENDOR: u16 = 0x2C;

type StepResult<T> = Result<T, String>;

/// Run one named step: log `ok`, or log `FAILED` at ERROR level and exit.
fn step<T>(name: &str, f: impl FnOnce() -> StepResult<T>) -> T {
    match f() {
        Ok(v) => {
            log::info!("amdgpud: M2 step {name}: ok");
            v
        }
        Err(reason) => {
            log::error!("amdgpud: M2 step {name}: FAILED: {reason}");
            log::error!("amdgpud: M2 stopped at {name}; remaining steps skipped");
            process::exit(1);
        }
    }
}

fn describe(t: &PollTimeout) -> String {
    format!(
        "reg {:#06x} & {:#010x} != {:#010x} after {} us (last {:#010x})",
        t.poll.reg, t.poll.mask, t.poll.value, t.poll.timeout_us, t.last
    )
}

/// Run register steps; timed-out warning polls are logged, a failing poll
/// becomes the step's error.
fn run_logged(mmio: &mut Mmio, name: &str, steps: &[RegStep]) -> StepResult<()> {
    let warnings = run_steps(mmio, steps).map_err(|t| format!("timeout: {}", describe(&t)))?;
    for t in &warnings {
        log::warn!(
            "amdgpud: M2 {name}: step {} timed out: {}",
            t.index,
            describe(t)
        );
    }
    Ok(())
}

/// Bring up the memory controller. Returns the setup and the dummy page,
/// which must stay allocated while the GART points at it.
pub fn run(
    mmio: &mut Mmio,
    pcid: &mut PciFunctionHandle,
    chip: Chip,
) -> (McSetup, Dma<[u8; 4096]>) {
    let mut setup = step("mc-setup", || mc_setup_step(mmio, pcid, chip));
    let fw = step("mc-firmware", || firmware_step(mmio, chip));
    step("mc-program", || program_step(mmio, &setup, chip));
    step("mc-ucode", || ucode_step(mmio, fw.as_deref()));
    step("mc-idle", || {
        run_logged(mmio, "mc-idle", &[mc_idle_poll(OnTimeout::Fail)])
    });
    let mut bar0 = step("vram-map", || map_step(pcid, &setup));
    step("vram-test", || vram_test_step(&mut bar0, &setup));
    let table = step("gart-table", || {
        gart_table_step(mmio, &mut bar0, &mut setup)
    });
    let (dummy, writes) = step("gart-enable", || gart_enable_step(mmio, &setup, &table));
    step("vm-check", || vm_check_step(mmio, &writes));
    let usage = setup.vram.usage();
    log::info!(
        "amdgpud: M2 VRAM in use: {} KiB of {} MiB ({} KiB reserved)",
        usage.used_bytes() >> 10,
        (usage.total_pages << PAGE_SHIFT) >> 20,
        (usage.reserved_pages << PAGE_SHIFT) >> 10,
    );
    (setup, dummy)
}

/// `gmc_v6_0_mc_init` + VRAM reservations + scratch page.
fn mc_setup_step(mmio: &mut Mmio, pcid: &mut PciFunctionHandle, chip: Chip) -> StepResult<McSetup> {
    let aperture_bytes = vram::aperture_bytes(pcid).ok_or("BAR0 is not a memory BAR")?;
    // SAFETY: a config-space read through pcid of the type-0 header's
    // subsystem IDs; no side effects.
    let subsystem = unsafe { pcid.read_config(PCI_SUBSYSTEM_VENDOR) };
    let readings = McReadings {
        fb_location: mmio.rreg(MC_VM_FB_LOCATION),
        config_memsize: mmio.rreg(si::reg::CONFIG_MEMSIZE),
        d1vga_control: mmio.rreg(D1VGA_CONTROL),
        viewport_size: mmio.rreg(VIEWPORT_SIZE),
    };
    log::info!(
        "amdgpud: M2 mc-setup: {readings:x?}, BAR0 {} MiB",
        aperture_bytes >> 20
    );
    let inputs = SetupInputs {
        readings,
        aperture_bytes,
        chip,
        subsystem_vendor: (subsystem & 0xFFFF) as u16,
    };
    let s = mc_setup(&inputs).map_err(|e| format!("{e:?}"))?;
    let l = &s.layout;
    log::info!(
        "amdgpud: M2 mc-setup: VRAM {:#x}..={:#x} ({} MiB, {} MiB visible), GART {:#x}..={:#x}",
        l.vram_start,
        l.vram_end,
        l.real_vram_size >> 20,
        l.visible_vram_size >> 20,
        l.gart_start,
        l.gart_end
    );
    log::info!(
        "amdgpud: M2 mc-setup: reserved {:x?}, scratch {:#x}, HDP_NONSURFACE_BASE {:#x} (want {:#x})",
        s.reservations,
        s.scratch_offset,
        mmio.rreg(HDP_NONSURFACE_BASE),
        l.vram_start >> 8
    );
    Ok(s)
}

/// `gmc_v6_0_init_microcode`: choose and read `<chip>_mc.bin` / `si58_mc.bin`.
/// A missing or bad file is only fatal when the MC sequencer is not running.
fn firmware_step(mmio: &mut Mmio, chip: Chip) -> StepResult<Option<Vec<u8>>> {
    let misc0 = mmio.rreg(MC_SEQ_MISC0);
    let running = mc_is_running(mmio.rreg(MC_SEQ_SUP_CNTL));
    let name = mc_firmware_name(chip, misc0);
    log::info!(
        "amdgpud: M2 mc-firmware: MC_SEQ_MISC0 {misc0:#010x} -> {name}, sequencer {}",
        if running { "running" } else { "stopped" }
    );
    let loaded = firmware::read(name).and_then(|data| {
        let fw = McFirmware::parse(&data).map_err(|e| format!("{name}: {e}"))?;
        let h = fw.header();
        log::info!(
            "amdgpud: M2 mc-firmware: {name}: version {:#x}, {} io_debug pairs, {} dwords",
            h.ucode_version,
            fw.io_debug_pairs().count(),
            fw.ucode_words().count()
        );
        Ok(data)
    });
    match loaded {
        Ok(data) => Ok(Some(data)),
        Err(e) if running => {
            log::warn!("amdgpud: M2 mc-firmware: {e}; the MC already runs, so mc-ucode is skipped");
            Ok(None)
        }
        Err(e) => Err(format!("{e}, and the MC sequencer is not running")),
    }
}

/// `gmc_v6_0_mc_program` (+ BIF_FB_EN).
fn program_step(mmio: &mut Mmio, setup: &McSetup, chip: Chip) -> StepResult<()> {
    let scratch = setup
        .mc_addr(setup.scratch_offset)
        .ok_or("scratch page outside VRAM")?;
    let steps = mc_program_steps(&setup.layout, scratch, chip.has_display())
        .map_err(|e| format!("{e:?}"))?;
    run_logged(mmio, "mc-program", &steps)
}

/// `gmc_v6_0_mc_load_microcode`, then check the sequencer runs.
fn ucode_step(mmio: &mut Mmio, fw: Option<&[u8]>) -> StepResult<()> {
    let sup = mmio.rreg(MC_SEQ_SUP_CNTL);
    let Some(data) = fw else {
        return if mc_is_running(sup) {
            log::info!("amdgpud: M2 mc-ucode: no firmware; MC_SEQ_SUP_CNTL {sup:#x} (running)");
            Ok(())
        } else {
            Err(format!(
                "no firmware and MC_SEQ_SUP_CNTL {sup:#x} (stopped)"
            ))
        };
    };
    let fw = McFirmware::parse(data).map_err(|e| e.to_string())?;
    let Some(steps) = mc_load_steps(&fw, sup) else {
        log::info!("amdgpud: M2 mc-ucode: sequencer already running ({sup:#x}), not reloaded");
        return Ok(());
    };
    log::info!(
        "amdgpud: M2 mc-ucode: uploading ({} register steps)",
        steps.len()
    );
    run_logged(mmio, "mc-ucode", &steps)?;
    let sup = mmio.rreg(MC_SEQ_SUP_CNTL);
    if !mc_is_running(sup) {
        return Err(format!(
            "sequencer not running after upload (MC_SEQ_SUP_CNTL {sup:#x})"
        ));
    }
    Ok(())
}

/// Map BAR0 and check it covers the visible VRAM the layout assumes.
fn map_step(pcid: &mut PciFunctionHandle, setup: &McSetup) -> StepResult<Vram> {
    let want = setup.layout.visible_vram_size;
    log::info!("amdgpud: M2 vram-map: mapping BAR0 write-combined");
    let bar0 = Vram::map(pcid);
    if (bar0.len() as u64) < want {
        return Err(format!("BAR0 maps {} bytes, need {want}", bar0.len()));
    }
    Ok(bar0)
}

/// The bounded pattern test over free pages of the visible window.
fn vram_test_step(bar0: &mut Vram, setup: &McSetup) -> StepResult<()> {
    let visible_pages = setup.layout.visible_vram_size >> PAGE_SHIFT;
    let pages = probe_pages(&setup.vram.free_extents(), visible_pages, VRAM_PROBES);
    log::info!(
        "amdgpud: M2 vram-test: {} pages from VRAM {:#x} to {:#x}, 4 patterns each",
        pages.len(),
        pages.first().map_or(0, |p| p << PAGE_SHIFT),
        pages.last().map_or(0, |p| p << PAGE_SHIFT)
    );
    vram::test(bar0, &pages)
}

/// `amdgpu_gart_table_vram_alloc` + clear (all PTEs invalid) + HDP flush.
fn gart_table_step(mmio: &mut Mmio, bar0: &mut Vram, setup: &mut McSetup) -> StepResult<GartTable> {
    let t = setup.alloc_gart_table().map_err(|e| format!("{e:?}"))?;
    log::info!(
        "amdgpud: M2 gart-table: {} KiB at VRAM {:#x} (MC {:#x})",
        t.bytes >> 10,
        t.offset,
        t.mc_addr
    );
    vram::clear(bar0, t.offset, t.bytes)?;
    run_logged(mmio, "gart-table", &hdp_flush_steps())?;
    Ok(t)
}

/// `gmc_v6_0_gart_enable` with a DMA page as `adev->dummy_page_addr`.
fn gart_enable_step(
    mmio: &mut Mmio,
    setup: &McSetup,
    table: &GartTable,
) -> StepResult<(Dma<[u8; 4096]>, Vec<RegWrite>)> {
    let dummy = Dma::new([0u8; 4096]).map_err(|e| format!("dummy page: {e}"))?;
    let params = GartParams {
        table_addr: table.mc_addr,
        dummy_page_addr: dummy.physical() as u64,
        fault_enable_default: true,
    };
    let writes =
        gart_enable_writes(&setup.layout, &setup.vm, &params).map_err(|e| format!("{e:?}"))?;
    let steps: Vec<RegStep> = writes.iter().map(|w| RegStep::Write(*w)).collect();
    run_logged(mmio, "gart-enable", &steps)?;
    log::info!(
        "amdgpud: M2 gart-enable: PCIE GART of {}M enabled (table at {:#018x}, dummy page {:#x})",
        setup.layout.gart_size >> 20,
        table.mc_addr,
        params.dummy_page_addr
    );
    Ok((dummy, writes))
}

/// No protection faults, and the TLB/L2/context controls read back.
fn vm_check_step(mmio: &mut Mmio, gart_writes: &[RegWrite]) -> StepResult<()> {
    let mut problems = Vec::new();
    for (ctx, (status_reg, addr_reg)) in FAULT_STATUS_REGS.iter().zip(FAULT_ADDR_REGS).enumerate() {
        let status = mmio.rreg(*status_reg);
        let addr = mmio.rreg(addr_reg);
        log::info!(
            "amdgpud: M2 vm-check: VM_CONTEXT{ctx} fault status {status:#010x}, addr {addr:#010x}"
        );
        if status != 0 {
            problems.push(format!(
                "VM_CONTEXT{ctx} protection fault status {status:#010x} (addr {addr:#010x})"
            ));
        }
    }
    for want in readback_checks(gart_writes) {
        let got = mmio.rreg(want.reg);
        if got != want.value {
            problems.push(format!(
                "reg {:#06x} reads {got:#010x}, wrote {:#010x}",
                want.reg, want.value
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}
