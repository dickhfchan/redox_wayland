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
mod firmware;
mod irq;
mod m2;
mod m3;
mod m4;
mod m4c;
mod mmio;
mod steps;
mod vbios;
mod vram;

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

/// Log the VBIOS identity Linux prints at probe time.
fn log_vbios(image: &VbiosImage<'_>, source: &str) {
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
        Ok(Some(fw)) => log::info!(
            "FirmwareInfo {}.{}: boot sclk {} MHz, mclk {} MHz, reference clock {} kHz",
            fw.format_revision,
            fw.content_revision,
            fw.default_engine_clock / 100,
            fw.default_memory_clock / 100,
            u32::from(fw.reference_clock) * 10,
        ),
        Ok(None) => log::warn!("VBIOS has no FirmwareInfo"),
        Err(e) => log::warn!("FirmwareInfo: {e}"),
    }
}

/// POST with ASIC_Init unless CONFIG_MEMSIZE says it has been done.
fn post_if_needed(mmio: &mut Mmio, image: VbiosImage<'_>) {
    let memsize = mmio.rreg(si::reg::CONFIG_MEMSIZE);
    if !si::needs_post(memsize) {
        log::info!("GPU already posted (CONFIG_MEMSIZE {memsize:#x})");
        return;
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
    let image = VbiosImage::parse(&vbios.bytes).unwrap_or_else(|e| fail(&e.to_string()));
    log_vbios(&image, &vbios.source);

    post_if_needed(&mut mmio, image);
    let memsize = mmio.rreg(si::reg::CONFIG_MEMSIZE);
    log::info!("VRAM: {} MiB", si::vram_bytes(memsize) >> 20);

    log::info!("amdgpud: M0 done, starting M2 (memory controller)");
    let mut m2 = m2::run(&mut mmio, &mut pcid, asic.chip);

    log::info!("amdgpud: M2 done, starting M3 (interrupts)");
    let mut m3 = m3::run(&mut mmio, &mut pcid, &mut m2);

    log::info!("amdgpud: M3 done, starting M4a (DMA engine jobs)");
    let m4 = m4::run(&mut mmio, &mut m2, &mut m3);

    log::info!("amdgpud: M4a done, starting M4c (graphics engine)");
    let m4c = m4c::run(&mut mmio, asic.chip, &mut m2, &mut m3);
    m4c::finish(&mut mmio, m3, m4c, m4);

    // M4c ends here: nothing is served yet.
    daemon.ready();
    log::info!("amdgpud: M0+M2+M3+M4a+M4c complete, exiting");
    process::exit(0);
}
