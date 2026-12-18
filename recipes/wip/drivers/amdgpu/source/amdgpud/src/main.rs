//! amdgpud: AMD GCN 1.0 (Southern Islands) driver for Redox.
//!
//! Milestone M0 (recipes/wip/drivers/amdgpu/PLAN.md): attach through pcid,
//! map the register BAR, fetch and validate the VBIOS, POST the GPU with the
//! VBIOS ASIC_Init table if nobody has, and log what was found. Then M2
//! (`m2.rs`): bring up the memory controller, test VRAM through BAR0 and
//! enable the GART, checking each step. Then M3 (`m3.rs`): the IH ring
//! through the GART, MSI, and DMA fences with their trap interrupt; then
//! M4a (`m4.rs`): DMA engine IBs, a VRAM fill and system <-> VRAM copies;
//! then M4c (`m4c.rs`): the graphics engine (RLC, CP firmware, the gfx
//! ring, IB and fence tests); then stop the engines and exit. Everything that parses
//! device data, interprets VBIOS bytecode or builds register sequences is in
//! amdgpu-logic; this crate only touches hardware.
//!
//! Options: `--vbios <path>` (or `AMDGPUD_VBIOS=<path>`) gives a VBIOS file
//! to use when neither ACPI VFCT nor the ROM BAR has one (QEMU development).
mod adapter;
mod client;
mod cursor;
mod firmware;
mod gem;
mod gem_meta;
mod hotplug;
mod info;
mod irq;
mod jobs;
mod kms;
mod kms_hotplug;
mod kms_output;
mod m1;
mod m1_ddc;
mod m1b;
mod m2;
mod m3;
mod m4;
mod m4c;
mod mmio;
mod serve;
mod steps;
mod syncobj;
mod ufence;
mod vbios;
mod vmm;
mod vram;
mod waits;

use std::path::PathBuf;
use std::process;

use amdgpu_logic::atom::{Interpreter, VbiosImage};
use amdgpu_logic::{pci_ids, si};
use common::MemoryType;
use pcid_interface::{PciBar, PciFunctionHandle};

use crate::mmio::Mmio;

fn main() {
    pcid_interface::pci_daemon(daemon);
}

fn vbios_path_option() -> Option<PathBuf> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--vbios" {
            return args.next().map(PathBuf::from);
        }
    }
    std::env::var_os("AMDGPUD_VBIOS").map(PathBuf::from)
}

fn fail(msg: &str) -> ! {
    log::error!("amdgpud: {msg}");
    process::exit(1);
}

/// Map the SI register BAR.
fn map_mmio(pcid: &mut PciFunctionHandle) -> Mmio {
    let bar = pcid.config().func.bars[usize::from(si::MMIO_BAR)];
    if !matches!(bar, PciBar::Memory32 { .. } | PciBar::Memory64 { .. }) {
        fail(&format!("BAR{} is {bar:?}, not a memory BAR", si::MMIO_BAR));
    }
    // SAFETY: BAR 2 of an SI GPU is its register aperture; mapped uncached.
    let mapped = unsafe { pcid.map_bar(si::MMIO_BAR, MemoryType::Uncacheable) };
    log::info!("MMIO: BAR{} {} KiB", si::MMIO_BAR, mapped.bar_size / 1024);
    // SAFETY: the mapping lives as long as `pcid`, which outlives `Mmio`
    // (both live until the process exits) and nothing else uses it.
    unsafe { Mmio::new(mapped.ptr, mapped.bar_size) }
}

/// Log the VBIOS identity Linux prints at probe time; its clocks.
fn log_vbios(image: &VbiosImage<'_>, source: &str) -> info::Clocks {
    let h = image.rom_header();
    log::info!(
        "VBIOS from {source}: {} bytes, part {}, built {}, subsystem {:04x}:{:04x}, checksum {}",
        image.bytes().len(),
        image.part_number().unwrap_or("?"),
        image.build_date().as_deref().unwrap_or("?"),
        h.subsystem_vendor_id,
        h.subsystem_id,
        if image.checksum_ok() { "ok" } else { "BAD" },
    );
    match image.firmware_info() {
        Ok(Some(fw)) => {
            log::info!(
                "FirmwareInfo {}.{}: boot sclk {} MHz, mclk {} MHz, reference clock {} kHz",
                fw.format_revision,
                fw.content_revision,
                fw.default_engine_clock / 100,
                fw.default_memory_clock / 100,
                u32::from(fw.reference_clock) * 10,
            );
            info::Clocks {
                engine: fw.default_engine_clock,
                memory: fw.default_memory_clock,
                reference: u32::from(fw.reference_clock),
            }
        }
        Ok(None) => {
            log::warn!("VBIOS has no FirmwareInfo");
            info::Clocks::default()
        }
        Err(e) => {
            log::warn!("FirmwareInfo: {e}");
            info::Clocks::default()
        }
    }
}

/// POST with ASIC_Init unless CONFIG_MEMSIZE says it has been done. Whether
/// it ran.
fn post_if_needed(mmio: &mut Mmio, image: VbiosImage<'_>) -> bool {
    let memsize = mmio.rreg(si::reg::CONFIG_MEMSIZE);
    if !si::needs_post(memsize) {
        log::info!("GPU already posted (CONFIG_MEMSIZE {memsize:#x})");
        return false;
    }
    log::info!("GPU not posted (CONFIG_MEMSIZE {memsize:#x}): running ASIC_Init");
    match Interpreter::new(image).asic_init(mmio) {
        Ok(()) => log::info!("ASIC_Init done"),
        Err(e) => fail(&format!("ASIC_Init failed: {e}")),
    }
    let memsize = mmio.rreg(si::reg::CONFIG_MEMSIZE);
    if si::needs_post(memsize) {
        fail(&format!(
            "still not posted after ASIC_Init (CONFIG_MEMSIZE {memsize:#x})"
        ));
    }
    true
}

fn daemon(daemon: daemon::Daemon, mut pcid: PciFunctionHandle) -> ! {
    let func = pcid.config().func;
    let name = format!("{}_amdgpu", func.name());
    common::setup_logging(
        "graphics",
        "pci",
        &name,
        common::output_level(),
        common::file_level(),
    );

    let id = func.full_device_id;
    let Some(asic) = pci_ids::lookup(id.vendor_id, id.device_id) else {
        fail(&format!(
            "{:04x}:{:04x} is not a supported GPU",
            id.vendor_id, id.device_id
        ));
    };
    log::info!(
        "amdgpud: {:?}{} rev {:#04x} at {}",
        asic.chip,
        if asic.mobility { " (mobility)" } else { "" },
        id.revision,
        func.display()
    );

    pcid.enable_device();
    let mut mmio = map_mmio(&mut pcid);

    let file = vbios_path_option();
    let Some(vbios) = vbios::acquire(&mut pcid, &func, file.as_deref()) else {
        fail("no VBIOS found (ACPI VFCT, ROM BAR, --vbios)");
    };
    // The display keeps running VBIOS tables for as long as amdgpud serves.
    let vbios: &'static vbios::Vbios = Box::leak(Box::new(vbios));
    let image = VbiosImage::parse(&vbios.bytes).unwrap_or_else(|e| fail(&e.to_string()));
    let clocks = log_vbios(&image, &vbios.source);

    let posted_here = post_if_needed(&mut mmio, image);
    let memsize = mmio.rreg(si::reg::CONFIG_MEMSIZE);
    log::info!("VRAM: {} MiB", si::vram_bytes(memsize) >> 20);

    log::info!("amdgpud: M0 done, starting M1a (display probe)");
    // The display test images own the card, whoever posted it.
    let display_test = m1::stop_after("M1a") || m1::stop_after("M1b");
    let found = m1::probe(&mut mmio, image, posted_here || display_test);
    if m1::stop_after("M1a") {
        log::info!(
            "amdgpud: M0+M1a complete; stopping as {} asks",
            m1::STOP_AFTER
        );
        process::exit(0);
    }
    if m1::stop_after("M1b") {
        log::info!("amdgpud: M1a done, starting M1b (modeset and test pattern)");
        m1b::run(&mut mmio, &mut pcid, image, found.first(), &clocks);
        log::info!(
            "amdgpud: M0+M1a+M1b complete; stopping as {} asks",
            m1::STOP_AFTER
        );
        process::exit(0);
    }

    log::info!("amdgpud: M1a done, starting M2 (memory controller)");
    let mut m2 = m2::run(&mut mmio, &mut pcid, asic.chip);

    log::info!("amdgpud: M2 done, starting M3 (interrupts)");
    let mut m3 = m3::run(&mut mmio, &mut pcid, &mut m2);

    log::info!("amdgpud: M3 done, starting M4a (DMA engine jobs)");
    let m4 = m4::run(&mut mmio, &mut m2, &mut m3);

    log::info!("amdgpud: M4a done, starting M4c (graphics engine)");
    let m4c = m4c::run(&mut mmio, asic.chip, &mut m2, &mut m3);

    log::info!("amdgpud: M4c done, starting M5a (render node)");
    let pci = info::PciIdent {
        device_id: id.device_id,
        revision: id.revision,
        unique: format!("pci:{}", func.addr),
    };
    let (mut dev, facts) = info::Device::new(mmio, asic.chip, pci, clocks, m2, m3, m4, m4c);
    dev.display = kms::Display::new(image, found, clocks);
    if let Err(e) = facts {
        log::error!("amdgpud: M5a step device-facts: FAILED: {e}");
        dev.shutdown();
        process::exit(1);
    }
    log_facts(dev.facts());
    serve::serve(daemon, dev)
}

/// The headline of what INFO will report.
fn log_facts(f: &amdgpu_logic::uapi::DeviceFacts) {
    log::info!(
        "amdgpud: M5a device-facts: {:04x} rev {:#x} (rev_id {}), xclk {} kHz, sclk {} MHz, mclk {} MHz, \
         VRAM {} MiB ({} MiB visible, type {}, {}-bit), GTT {} MiB, RBs {:#x}, CUs {:?}, \
         fw ME {:#x}/{} PFP {:#x}/{} CE {:#x}/{} RLC {:#x}/{} MC {:#x}",
        f.device_id,
        f.pci_rev,
        f.rev_id,
        f.xclk * 10,
        f.default_sclk / 100,
        f.default_mclk / 100,
        f.real_vram_size >> 20,
        f.visible_vram_size >> 20,
        f.vram_type,
        f.vram_width,
        f.gtt_size >> 20,
        f.backend_enable_mask,
        f.cu_bitmap,
        f.fw.me.ver,
        f.fw.me.feature,
        f.fw.pfp.ver,
        f.fw.pfp.feature,
        f.fw.ce.ver,
        f.fw.ce.feature,
        f.fw.rlc.ver,
        f.fw.rlc.feature,
        f.fw.mc.ver,
    );
}
