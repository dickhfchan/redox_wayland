//! ACPI VFCT: the platform firmware's copy of each GPU's VBIOS.
//!
//! Apple's EFI publishes one (Linux on this Mac Pro logs "Fetched VBIOS from
//! VFCT"). Mirrors `amdgpu_acpi_vfct_bios` in Linux amdgpu_bios.c (MIT), with
//! UEFI_ACPI_VFCT / VFCT_IMAGE_HEADER from atombios.h (MIT).
use crate::bytes::{slice, u16_at, u32_at};
use crate::ParseError;

/// sizeof(UEFI_ACPI_VFCT): ACPI header, UUID, two image offsets, reserved.
const VFCT_HEADER_LEN: usize = 0x4C;
/// Offset of VBIOSImageOffset.
const IMAGE_OFFSET_FIELD: usize = 0x34;
/// sizeof(VFCT_IMAGE_HEADER).
const IMAGE_HEADER_LEN: usize = 0x1C;

/// A PCI bus/device/function as recorded by the firmware at POST.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PciLocation {
    /// Bus number.
    pub bus: u32,
    /// Device (slot) number.
    pub device: u32,
    /// Function number.
    pub function: u32,
}

/// One VBIOS image in the VFCT.
#[derive(Debug, Clone, Copy)]
pub struct VfctImage<'a> {
    /// Where the GPU was at POST.
    pub location: PciLocation,
    /// PCI vendor ID.
    pub vendor_id: u16,
    /// PCI device ID.
    pub device_id: u16,
    /// The VBIOS bytes (not yet validated as ATOM).
    pub image: &'a [u8],
}

/// Iterator over the images in a VFCT table.
#[derive(Debug, Clone)]
pub struct Images<'a> {
    table: &'a [u8],
    offset: usize,
    failed: bool,
}

impl<'a> Iterator for Images<'a> {
    type Item = Result<VfctImage<'a>, ParseError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.offset >= self.table.len() {
            return None;
        }
        let item = self.parse_next();
        self.failed = item.is_err();
        Some(item)
    }
}

impl<'a> Images<'a> {
    /// Parse the image at `self.offset` and advance past it, as Linux does.
    fn parse_next(&mut self) -> Result<VfctImage<'a>, ParseError> {
        let h = slice(
            self.table,
            self.offset,
            IMAGE_HEADER_LEN,
            "VFCT image header",
        )?;
        let len = u32_at(h, 0x18, "VFCT image header")?;
        let len = usize::try_from(len).map_err(|_| ParseError::OutOfBounds {
            what: "VFCT image",
            offset: self.offset,
            len: usize::MAX,
        })?;
        let image = slice(
            self.table,
            self.offset + IMAGE_HEADER_LEN,
            len,
            "VFCT image",
        )?;
        self.offset += IMAGE_HEADER_LEN + len;
        Ok(VfctImage {
            location: PciLocation {
                bus: u32_at(h, 0x00, "VFCT image header")?,
                device: u32_at(h, 0x04, "VFCT image header")?,
                function: u32_at(h, 0x08, "VFCT image header")?,
            },
            vendor_id: u16_at(h, 0x0C, "VFCT image header")?,
            device_id: u16_at(h, 0x0E, "VFCT image header")?,
            image,
        })
    }
}

/// Validate the VFCT header and iterate its images.
pub fn images(table: &[u8]) -> Result<Images<'_>, ParseError> {
    if table.len() < VFCT_HEADER_LEN {
        return Err(ParseError::TooShort {
            need: VFCT_HEADER_LEN,
            have: table.len(),
        });
    }
    if table.get(..4) != Some(&b"VFCT"[..]) {
        return Err(ParseError::BadAcpiSignature);
    }
    // Trust the ACPI length only as far as the bytes we were given.
    let len = u32_at(table, 4, "ACPI header")? as usize;
    if len < VFCT_HEADER_LEN {
        return Err(ParseError::TooShort {
            need: VFCT_HEADER_LEN,
            have: len,
        });
    }
    let table = slice(table, 0, len, "VFCT table")?;
    let offset = u32_at(table, IMAGE_OFFSET_FIELD, "VFCT header")? as usize;
    Ok(Images {
        table,
        offset,
        failed: false,
    })
}

/// The non-empty image for the GPU at `location` with these IDs, if any.
pub fn find_image(
    table: &[u8],
    location: PciLocation,
    vendor_id: u16,
    device_id: u16,
) -> Result<Option<VfctImage<'_>>, ParseError> {
    for image in images(table)? {
        let image = image?;
        if !image.image.is_empty()
            && image.location == location
            && image.vendor_id == vendor_id
            && image.device_id == device_id
        {
            return Ok(Some(image));
        }
    }
    Ok(None)
}

/// How [`find_for_device`] matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfctMatch {
    /// Bus, device, function and IDs all match.
    Exact,
    /// Only vendor and device ID match: the firmware recorded another bus
    /// (Mac Pro 2013: one image tagged bus 2 for the GPUs at 02:00.0 and
    /// 06:00.0).
    DeviceIdentity,
}

/// An image found by [`find_for_device`].
#[derive(Debug, Clone, Copy)]
pub struct VfctFound<'a> {
    /// The image.
    pub image: VfctImage<'a>,
    /// How it matched.
    pub how: VfctMatch,
}

/// The image for this GPU as Linux `amdgpu_acpi_vfct_bios` finds it: an
/// exact match anywhere in the table first, else the first non-empty image
/// with the same vendor and device ID ("VFCT bus number mismatch ...
/// matching by device identity").
pub fn find_for_device(
    table: &[u8],
    location: PciLocation,
    vendor_id: u16,
    device_id: u16,
) -> Result<Option<VfctFound<'_>>, ParseError> {
    let mut by_identity = None;
    for image in images(table)? {
        let image = image?;
        if image.image.is_empty() || image.vendor_id != vendor_id || image.device_id != device_id {
            continue;
        }
        if image.location == location {
            return Ok(Some(VfctFound {
                image,
                how: VfctMatch::Exact,
            }));
        }
        by_identity.get_or_insert(image);
    }
    Ok(by_identity.map(|image| VfctFound {
        image,
        how: VfctMatch::DeviceIdentity,
    }))
}
