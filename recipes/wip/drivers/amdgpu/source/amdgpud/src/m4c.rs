//! Milestone M4c on hardware: the graphics engine. Golden registers,
//! `gfx_v6_0_constants_init`, the RLC and the command processor (CP) with
//! their firmware (`gfx_v6_0_hw_init`), then the tests amdgpu runs at
//! probe: the CP ring test, an IB test, and end-of-pipe fences with their
//! interrupt (`ring.rs`).
//!
//! Runs on what M3 left running (IH, MSI, the writeback page). Once the RLC
//! or the CP may run, a failure halts both before M3's teardown frees the
//! memory they read; if they do not halt, the daemon parks. Steps log
//! `amdgpud: M4c step <name>: ok` or FAILED.
//!
//! Differs from Linux: the GUI idle interrupt stays off after the CP
//! starts (Linux re-enables it at the end of `gfx_v6_0_cp_resume`), so the
//! only interrupts the tests see are their own end-of-pipe ones.
pub(crate) mod ring;

use std::sync::atomic::{fence, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use amdgpu_logic::gfx::config::{self, GfxConfig, RbRead, SpiRead, GRBM_GFX_INDEX_BROADCAST};
use amdgpu_logic::gfx::cp::{self, GfxRing};
use amdgpu_logic::gfx::regs as gregs;
use amdgpu_logic::gfx::rlc::{self, RlcBuffers, Step};
use amdgpu_logic::gfx::{golden, tiling};
use amdgpu_logic::pci_ids::Chip;
use amdgpu_logic::ucode::{GfxFirmware, RlcFirmware};
use common::dma::Dma;

use crate::firmware;
use crate::m2::M2;
use crate::m3::dma::dbg;
use crate::m3::{live_in, map_pages, park, write_all, M3};
use crate::mmio::Mmio;
use crate::steps::{self, StepResult};

/// GART pages after M4a's 18..=26: the ring, the IB, the RLC's two blocks.
const RING_GART_PAGE: u64 = 27;
const RING_PAGES: u64 = cp::GFX_RING_BYTES as u64 / 4096;
const IB_GART_PAGE: u64 = RING_GART_PAGE + RING_PAGES;
const SR_GART_PAGE: u64 = IB_GART_PAGE + 1;
const CS_GART_PAGE: u64 = SR_GART_PAGE + 1;
/// How long the halted CP gets to report itself idle.
const HALT_WAIT: Duration = Duration::from_millis(100);

/// The firmware files, as read: parsed again where used (parsing borrows).
pub struct Firmware {
    pfp: Vec<u8>,
    me: Vec<u8>,
    ce: Vec<u8>,
    rlc: Vec<u8>,
}

/// The graphics engine's memory, freed only after the CP and RLC halt.
pub struct M4c {
    ring_mem: Dma<[u32]>,
    ib: Dma<[u32; 1024]>,
    sr: Dma<[u32; 1024]>,
    cs: Dma<[u32; 1024]>,
    ring_mc: u64,
    ib_mc: u64,
    sr_mc: u64,
    cs_mc: u64,
    ring: GfxRing,
    /// The last fence sequence number emitted on the gfx ring.
    seq: u32,
}

/// A step while the RLC or CP may run: on failure, halt them first.
fn live<T>(mmio: &mut Mmio, name: &str, result: StepResult<T>) -> T {
    if let Err(e) = &result {
        if let Err(h) = halt(mmio) {
            log::error!("amdgpud: M4c step {name}: FAILED: {e}");
            log::error!("amdgpud: M4c {name}: could not halt the CP/RLC: {h}");
            park("M4c");
        }
    }
    live_in("M4c", mmio, name, result)
}

impl M4c {
    /// The last fence value put on the gfx ring (`sync_seq`).
    pub(crate) fn last_seq(&self) -> u32 {
        self.seq
    }

    /// Record `seq` as emitted, once its frame is on the ring.
    pub(crate) fn set_seq(&mut self, seq: u32) {
        self.seq = seq;
    }
}

/// Run M4c. The memory it returns must outlive [`finish`].
pub fn run(mmio: &mut Mmio, chip: Chip, m2: &mut M2, m3: &mut M3) -> M4c {
    let r = firmware_step(chip);
    let fw = live(mmio, "gfx-firmware", r);
    let r = map_step(mmio, m2);
    let mut g = live(mmio, "gfx-map", r);
    let r = golden_step(mmio, chip);
    live(mmio, "gfx-golden", r);
    let r = constants_step(mmio, chip);
    let raster = live(mmio, "gfx-constants", r);
    let r = rlc_step(mmio, &fw, &mut g, raster);
    live(mmio, "rlc-resume", r);
    let r = cp_load_step(mmio, &fw);
    live(mmio, "cp-load", r);
    let r = ring::start_step(mmio, m3, &mut g);
    live(mmio, "cp-start", r);
    let r = ring::ring_test_step(mmio, m3, &mut g);
    live(mmio, "ring-test", r);
    let r = ring::ib_test_step(mmio, m3, &mut g);
    live(mmio, "ib-test", r);
    let r = ring::fences_step(mmio, m3, &mut g);
    live(mmio, "gfx-fences", r);
    let r = crate::m4::vm_check(mmio);
    live(mmio, "vm-check", r);
    g
}

/// Halt the CP and the RLC (`gfx_v6_0_hw_fini` without the clock and
/// power gating): then `m4c` and M3's memory can go with `m3::finish`.
pub fn finish<K>(mmio: &mut Mmio, m3: M3, m4c: M4c, keep: K) {
    if let Err(e) = halt(mmio) {
        log::error!("amdgpud: M4c teardown: could not halt the CP/RLC: {e}");
        park("M4c");
    }
    steps::step("M4c", "gfx-halt", || Ok(()));
    crate::m3::finish(mmio, m3, (m4c, keep));
}

/// End-of-pipe interrupt off, CP halted (`gfx_v6_0_cp_gfx_enable(false)`),
/// RLC stopped; check the halt took.
fn halt(mmio: &mut Mmio) -> StepResult<()> {
    let mut s = vec![Step::Reg(cp::eop_interrupt(false))];
    s.extend(cp::gfx_enable(false));
    s.extend(rlc::stop());
    run_gfx(mmio, "M4c halt", &s)?;
    let me_cntl = mmio.rreg(cp::regs::CP_ME_CNTL);
    if me_cntl & cp::regs::CP_HALT_ALL != cp::regs::CP_HALT_ALL {
        return Err(format!("CP_ME_CNTL {me_cntl:#010x} not halted"));
    }
    // CP_ME_CNTL only echoes the write: wait for the CP to go idle, so
    // nothing it fetches or writes outlives its memory.
    let start = Instant::now();
    loop {
        let status = mmio.rreg(gregs::GRBM_STATUS);
        if status & gregs::GRBM_STATUS_CP_BUSY == 0 {
            break;
        }
        if start.elapsed() > HALT_WAIT {
            return Err(format!(
                "GRBM_STATUS {status:#010x}: CP still busy {} ms after the halt",
                HALT_WAIT.as_millis()
            ));
        }
        thread::sleep(Duration::from_micros(100));
    }
    // Let a write already in flight land before the memory goes.
    thread::sleep(Duration::from_millis(1));
    Ok(())
}

/// Run gfx steps (register steps and delays); warnings are logged.
pub(crate) fn run_gfx(mmio: &mut Mmio, label: &str, s: &[Step]) -> StepResult<()> {
    let warnings = rlc::run(mmio, s).map_err(|t| format!("timeout: {}", steps::describe(&t)))?;
    for t in &warnings {
        log::warn!(
            "amdgpud: {label}: step {} timed out: {}",
            t.index,
            steps::describe(t)
        );
    }
    Ok(())
}

/// `gfx_v6_0_init_microcode`: read and check `<chip>_{pfp,me,ce,rlc}.bin`.
fn firmware_step(chip: Chip) -> StepResult<Firmware> {
    let name = format!("{chip:?}").to_lowercase();
    let read = |kind: &str| firmware::read(&format!("{name}_{kind}.bin"));
    let fw = Firmware {
        pfp: read("pfp")?,
        me: read("me")?,
        ce: read("ce")?,
        rlc: read("rlc")?,
    };
    for (kind, data) in [("pfp", &fw.pfp), ("me", &fw.me), ("ce", &fw.ce)] {
        let p = GfxFirmware::parse(data).map_err(|e| format!("{name}_{kind}.bin: {e:?}"))?;
        log::info!(
            "amdgpud: M4c {name}_{kind}.bin: {} bytes, feature {}, {} ucode dwords",
            data.len(),
            p.feature_version(),
            p.ucode_dwords()
        );
    }
    let r = RlcFirmware::parse(&fw.rlc).map_err(|e| format!("{name}_rlc.bin: {e:?}"))?;
    log::info!(
        "amdgpud: M4c {name}_rlc.bin: {} bytes, feature {}, {} ucode dwords",
        fw.rlc.len(),
        r.feature_version(),
        r.ucode_dwords()
    );
    Ok(fw)
}

fn page() -> StepResult<Dma<[u32; 1024]>> {
    Dma::new([0u32; 1024]).map_err(|e| format!("page: {e}"))
}

/// The ring, the IB page and the RLC's two blocks, mapped for the GPU.
fn map_step(mmio: &mut Mmio, m2: &mut M2) -> StepResult<M4c> {
    let dwords = cp::GFX_RING_BYTES as usize / 4;
    let ring_mem = Dma::<[u32]>::zeroed_slice(dwords).map_err(|e| format!("gfx ring: {e}"))?;
    // SAFETY: the memory is zeroed, a valid u32 slice.
    let ring_mem = unsafe { ring_mem.assume_init() };
    let (ib, sr, cs) = (page()?, page()?, page()?);
    let ring_mc = map_pages(mmio, m2, RING_GART_PAGE, ring_mem.physical(), RING_PAGES)?;
    let ib_mc = map_pages(mmio, m2, IB_GART_PAGE, ib.physical(), 1)?;
    let sr_mc = map_pages(mmio, m2, SR_GART_PAGE, sr.physical(), 1)?;
    let cs_mc = map_pages(mmio, m2, CS_GART_PAGE, cs.physical(), 1)?;
    let ring = GfxRing::new(cp::GFX_RING_BYTES).map_err(dbg)?;
    log::info!(
        "amdgpud: M4c gfx-map: ring {} KiB at MC {ring_mc:#x}, IB at {ib_mc:#x}, \
         RLC save/restore at {sr_mc:#x}, clear state at {cs_mc:#x}",
        cp::GFX_RING_BYTES >> 10
    );
    Ok(M4c {
        ring_mem,
        ib,
        sr,
        cs,
        ring_mc,
        ib_mc,
        sr_mc,
        cs_mc,
        ring,
        seq: 0,
    })
}

/// `si_init_golden_registers`: the three Pitcairn tables.
fn golden_step(mmio: &mut Mmio, chip: Chip) -> StepResult<()> {
    let s = golden::golden_steps(chip).map_err(dbg)?;
    steps::run_logged(mmio, "M4c golden", &s)?;
    log::info!("amdgpud: M4c gfx-golden: {} register updates", s.len());
    Ok(())
}

fn select(mmio: &mut Mmio, gfx_index: u32) {
    mmio.wreg(gregs::GRBM_GFX_INDEX, gfx_index);
}

/// `gfx_v6_0_constants_init`, with `setup_rb` and `setup_spi`; returns the
/// raster config SE0/SH0 holds (Linux `rb_config[0][0]`, for the RLC).
fn constants_step(mmio: &mut Mmio, chip: Chip) -> StepResult<u32> {
    let cfg = GfxConfig::for_chip(chip).map_err(dbg)?;
    write_all(mmio, &config::constants_head_writes());
    let ramcfg = mmio.rreg(gregs::MC_ARB_RAMCFG);
    let gb = config::gb_addr_config(chip, ramcfg).map_err(dbg)?;
    write_all(mmio, &config::addr_config_writes(gb));
    let row_kb = config::mem_row_size_kb(ramcfg);
    write_all(mmio, &tiling::tile_mode_writes(chip, row_kb).map_err(dbg)?);

    let list = config::se_sh_list(&cfg);
    let mut rb = Vec::with_capacity(list.len());
    for t in &list {
        select(mmio, t.gfx_index);
        rb.push(RbRead {
            cc_rb_backend_disable: mmio.rreg(gregs::CC_RB_BACKEND_DISABLE),
            gc_user_rb_backend_disable: mmio.rreg(gregs::GC_USER_RB_BACKEND_DISABLE),
        });
    }
    select(mmio, GRBM_GFX_INDEX_BROADCAST);
    let active = config::active_rbs(&cfg, &rb).map_err(dbg)?;
    write_all(mmio, &config::setup_rb_writes(&cfg, &rb).map_err(dbg)?);
    let first = list.first().ok_or("no shader engines")?;
    select(mmio, first.gfx_index);
    let raster = mmio.rreg(gregs::PA_SC_RASTER_CONFIG);
    select(mmio, GRBM_GFX_INDEX_BROADCAST);

    let mut spi = Vec::with_capacity(list.len());
    for t in &list {
        select(mmio, t.gfx_index);
        spi.push(SpiRead {
            spi_static_thread_mgmt_3: mmio.rreg(gregs::SPI_STATIC_THREAD_MGMT_3),
            cc_gc_shader_array_config: mmio.rreg(gregs::CC_GC_SHADER_ARRAY_CONFIG),
            gc_user_shader_array_config: mmio.rreg(gregs::GC_USER_SHADER_ARRAY_CONFIG),
        });
    }
    select(mmio, GRBM_GFX_INDEX_BROADCAST);
    write_all(mmio, &config::setup_spi_writes(&cfg, &spi).map_err(dbg)?);
    steps::run_logged(mmio, "M4c constants", &config::constants_tail_steps(&cfg))?;
    thread::sleep(Duration::from_micros(
        config::CONSTANTS_INIT_DELAY_US.into(),
    ));
    let cus: Vec<String> = spi
        .iter()
        .map(|r| format!("{:#x}", config::cu_enabled(&cfg, r)))
        .collect();
    log::info!(
        "amdgpud: M4c gfx-constants: MC_ARB_RAMCFG {ramcfg:#x} (row {row_kb} KiB), \
         GB_ADDR_CONFIG {gb:#010x}, RBs {active:#x} of {} SE/SH, raster config {raster:#010x}, \
         CUs per SE/SH [{}]",
        list.len(),
        cus.join(", ")
    );
    Ok(raster)
}

/// Copy `data` into a page the GPU reads.
fn fill_page(p: &mut Dma<[u32; 1024]>, data: &[u32], what: &str) -> StepResult<()> {
    if data.len() > 1024 {
        return Err(format!("{what}: {} dwords do not fit a page", data.len()));
    }
    let base = p.virt().cast::<u32>();
    for (i, &d) in data.iter().enumerate() {
        // SAFETY: `i < 1024` dwords of the live page.
        unsafe { base.add(i).write_volatile(d) };
    }
    Ok(())
}

/// `gfx_v6_0_rlc_init`'s two blocks, then `gfx_v6_0_rlc_resume`.
fn rlc_step(mmio: &mut Mmio, fw: &Firmware, g: &mut M4c, raster: u32) -> StepResult<()> {
    let rlc_fw = RlcFirmware::parse(&fw.rlc).map_err(dbg)?;
    fill_page(&mut g.sr, rlc::save_restore_buffer(), "save/restore list")?;
    let cs = rlc::clear_state_buffer(g.cs_mc, raster).map_err(dbg)?;
    fill_page(&mut g.cs, &cs, "clear state")?;
    fence(Ordering::SeqCst);
    let misc0 = mmio.rreg(gregs::MC_SEQ_MISC0);
    let bufs = RlcBuffers {
        save_restore_addr: g.sr_mc,
        clear_state_addr: g.cs_mc,
    };
    let s = rlc::resume(&rlc_fw, &bufs, misc0).map_err(dbg)?;
    run_gfx(mmio, "M4c rlc-resume", &s)?;
    let cntl = mmio.rreg(rlc::regs::RLC_CNTL);
    let stat = mmio.rreg(rlc::regs::RLC_STAT);
    log::info!(
        "amdgpud: M4c rlc-resume: {} ucode dwords, clear state {} dwords, MC_SEQ_MISC0 {misc0:#x} \
         (LBPW {}), RLC_CNTL {cntl:#x}, RLC_STAT {stat:#x}",
        rlc_fw.ucode_dwords(),
        cs.len(),
        if rlc::lbpw_supported(misc0) {
            "on"
        } else {
            "off"
        }
    );
    if cntl & rlc::regs::RLC_ENABLE_F32 == 0 {
        return Err(format!("RLC_CNTL {cntl:#x}: the RLC did not start"));
    }
    Ok(())
}

/// `gfx_v6_0_cp_resume` up to the ring: GUI idle interrupt off, then
/// `gfx_v6_0_cp_gfx_load_microcode` (halts the CP, uploads PFP, CE, ME).
fn cp_load_step(mmio: &mut Mmio, fw: &Firmware) -> StepResult<()> {
    let pfp = GfxFirmware::parse(&fw.pfp).map_err(dbg)?;
    let me = GfxFirmware::parse(&fw.me).map_err(dbg)?;
    let ce = GfxFirmware::parse(&fw.ce).map_err(dbg)?;
    run_gfx(mmio, "M4c cp-load", &cp::gui_idle_interrupt(false))?;
    run_gfx(mmio, "M4c cp-load", &cp::load_microcode(&pfp, &ce, &me))?;
    log::info!(
        "amdgpud: M4c cp-load: PFP {} + CE {} + ME {} dwords, CP_ME_CNTL {:#x}",
        pfp.ucode_dwords(),
        ce.ucode_dwords(),
        me.ucode_dwords(),
        mmio.rreg(cp::regs::CP_ME_CNTL)
    );
    Ok(())
}
