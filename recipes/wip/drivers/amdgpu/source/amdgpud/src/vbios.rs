//! VBIOS acquisition, in Linux `amdgpu_get_bios_dgpu` order as far as Redox
//! offers the sources: ACPI VFCT, then the PCI expansion ROM BAR, then a file
//! (development / QEMU without a ROM). Every candidate is validated with
//! `VbiosImage::parse` (Linux `check_atom_bios`) before it is used.
use std::fs;
use std::path::Path;

use amdgpu_logic::atom::VbiosImage;
use amdgpu_logic::rom_bar;
use amdgpu_logic::vfct::{self, PciLocation};
use common::{MemoryType, PhysBorrowed, Prot};
use pcid_interface::{PciFunction, PciFunctionHandle};

/// Where acpid publishes ACPI tables (`<SIG>-<OEMID hex>-<OEM table id hex>`).
const ACPI_TABLES: &str = "/scheme/acpi/tables";
/// PCI expansion ROM base address register and its enable bit.
const ROM_BAR: u16 = 0x30;
const ROM_ENABLE: u32 = 1;
/// Largest ROM we copy (SI boards have 64-128 KiB).
const MAX_ROM: usize = 1 << 20;

/// A validated VBIOS image and where it came from.
pub struct Vbios {
    pub bytes: Vec<u8>,
    pub source: String,
}

/// Find this GPU's VBIOS. `file` is an optional fallback path.
pub fn acquire(
    pcid: &mut PciFunctionHandle,
    func: &PciFunction,
    file: Option<&Path>,
) -> Option<Vbios> {
    if let Some(v) = accept("ACPI VFCT", from_vfct(func)) {
        return Some(v);
    }
    if let Some(v) = accept("PCI ROM BAR", from_rom_bar(pcid, func)) {
        return Some(v);
    }
    let path = file?;
    let bytes = fs::read(path)
        .map_err(|e| log::warn!("{}: {e}", path.display()))
        .ok();
    accept(&format!("file {}", path.display()), bytes)
}

/// Keep `bytes` from `source` if they hold an ATOM VBIOS.
fn accept(source: &str, bytes: Option<Vec<u8>>) -> Option<Vbios> {
    let Some(bytes) = bytes else {
        log::info!("{source}: no VBIOS");
        return None;
    };
    if let Err(e) = VbiosImage::parse(&bytes) {
        log::warn!("{source}: not an ATOM VBIOS: {e}");
        return None;
    }
    Some(Vbios {
        bytes,
        source: source.into(),
    })
}

/// The VFCT image whose firmware-time PCI location and IDs match `func`.
///
/// NOTE: Linux matches the bus number the firmware saw at POST; pcid does
/// not renumber buses today, so the current bus number is used.
fn from_vfct(func: &PciFunction) -> Option<Vec<u8>> {
    let name = fs::read_dir(ACPI_TABLES)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| n.starts_with("VFCT-"))?;
    let table = fs::read(Path::new(ACPI_TABLES).join(&name)).ok()?;
    let id = &func.full_device_id;
    let location = PciLocation {
        bus: u32::from(func.addr.bus()),
        device: u32::from(func.addr.device()),
        function: u32::from(func.addr.function()),
    };
    match vfct::find_image(&table, location, id.vendor_id, id.device_id) {
        Ok(found) => found.map(|img| img.image.to_vec()),
        Err(e) => {
            log::warn!("{name}: {e}");
            None
        }
    }
}

/// Copy the expansion ROM: enable its decode, map it, copy, restore.
fn from_rom_bar(pcid: &mut PciFunctionHandle, func: &PciFunction) -> Option<Vec<u8>> {
    let rom = func.rom?;
    if let Err(why) = rom_bar::assigned(rom.addr, rom.size) {
        log::info!(
            "PCI ROM BAR: {:#010x} ({} KiB) is not assigned ({why:?})",
            rom.addr,
            rom.size / 1024
        );
        return None;
    }
    let size = usize::try_from(rom.size).ok()?.min(MAX_ROM);
    log::info!("PCI ROM BAR: {:#010x}, {} KiB", rom.addr, rom.size / 1024);
    // SAFETY: config space access through pcid; 0x30 is the ROM BAR of a
    // type-0 header, and the original value is written back below.
    let saved = unsafe { pcid.read_config(ROM_BAR) };
    // SAFETY: as above; this only turns on ROM address decoding.
    unsafe { pcid.write_config(ROM_BAR, rom.addr | ROM_ENABLE) };
    let copy = PhysBorrowed::map(rom.addr as usize, size, Prot::RO, MemoryType::Uncacheable)
        .ok()
        .map(|map| {
            let base = map.as_ptr().cast::<u8>();
            (0..size)
                // SAFETY: `map` covers `size` bytes of ROM and outlives this loop.
                .map(|i| unsafe { base.add(i).read_volatile() })
                .collect::<Vec<u8>>()
        });
    // SAFETY: restore the value read above.
    unsafe { pcid.write_config(ROM_BAR, saved) };
    copy
}
