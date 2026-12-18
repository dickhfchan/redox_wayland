//! The VBIOS option-ROM image and its ATOM ROM header.
use crate::bytes::{array, slice, u16_at, u8_at};
use crate::ParseError;

/// Offset of the 16-bit pointer to the ATOM ROM header (OFFSET_TO_POINTER_TO_ATOM_ROM_HEADER).
const ROM_HEADER_PTR: usize = 0x48;
/// sizeof(ATOM_ROM_HEADER).
const ROM_HEADER_LEN: usize = 36;
/// Offset of the 16-bit pointer to the PCI data structure ("PCIR").
const PCIR_PTR: usize = 0x18;

/// ATOM_COMMON_TABLE_HEADER, present at the start of every ATOM table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableHeader {
    /// usStructureSize: the whole table, header included.
    pub structure_size: u16,
    /// ucTableFormatRevision.
    pub format_revision: u8,
    /// ucTableContentRevision.
    pub content_revision: u8,
}

/// The ROM header signature; Linux accepts both spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomSignature {
    /// "ATOM".
    Atom,
    /// "MOTA" (byte-reversed).
    Mota,
}

/// The fields of ATOM_ROM_HEADER the driver uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtomRomHeader {
    /// Offset of the header within the image.
    pub offset: usize,
    /// Its common table header.
    pub header: TableHeader,
    /// Its signature.
    pub signature: AtomSignature,
    /// usSubsystemVendorID.
    pub subsystem_vendor_id: u16,
    /// usSubsystemID.
    pub subsystem_id: u16,
    /// usMasterCommandTableOffset (0 = none).
    pub master_command_table: u16,
    /// usMasterDataTableOffset (0 = none).
    pub master_data_table: u16,
}

/// A validated ATOM VBIOS image (borrowed).
#[derive(Debug, Clone, Copy)]
pub struct VbiosImage<'a> {
    pub(crate) data: &'a [u8],
    pub(crate) header: AtomRomHeader,
}

impl<'a> VbiosImage<'a> {
    /// Validate `data` as an ATOM VBIOS, like Linux's `check_atom_bios`.
    pub fn parse(data: &'a [u8]) -> Result<Self, ParseError> {
        let need = ROM_HEADER_PTR + 2;
        if data.len() < need {
            return Err(ParseError::TooShort {
                need,
                have: data.len(),
            });
        }
        if data.get(..2) != Some(&[0x55, 0xAA][..]) {
            return Err(ParseError::BadRomSignature);
        }
        let offset = usize::from(u16_at(data, ROM_HEADER_PTR, "ROM header pointer")?);
        if offset == 0 {
            return Err(ParseError::NoAtomHeader);
        }
        let signature = match &array::<4>(data, offset + 4, "ROM header")? {
            b"ATOM" => AtomSignature::Atom,
            b"MOTA" => AtomSignature::Mota,
            _ => return Err(ParseError::BadAtomSignature),
        };
        let raw = slice(data, offset, ROM_HEADER_LEN, "ROM header")?;
        let header = AtomRomHeader {
            offset,
            header: table_header(raw, 0)?,
            signature,
            subsystem_vendor_id: u16_at(raw, 24, "ROM header")?,
            subsystem_id: u16_at(raw, 26, "ROM header")?,
            master_command_table: u16_at(raw, 30, "ROM header")?,
            master_data_table: u16_at(raw, 32, "ROM header")?,
        };
        Ok(Self { data, header })
    }

    /// The parsed ROM header.
    pub fn rom_header(&self) -> &AtomRomHeader {
        &self.header
    }

    /// The whole image.
    pub fn bytes(&self) -> &'a [u8] {
        self.data
    }

    /// Image size declared at byte 2, in bytes (units of 512).
    pub fn declared_size(&self) -> usize {
        self.data
            .get(2)
            .map_or(0, |&blocks| usize::from(blocks) * 512)
    }

    /// Whether the declared image is present and sums to zero (mod 256).
    pub fn checksum_ok(&self) -> bool {
        let size = self.declared_size();
        self.data
            .get(..size)
            .is_some_and(|img| size > 0 && img.iter().fold(0u8, |a, b| a.wrapping_add(*b)) == 0)
    }

    /// (vendor, device) from the PCI data structure, if it is well formed.
    pub fn pci_ids(&self) -> Option<(u16, u16)> {
        let pcir = usize::from(u16_at(self.data, PCIR_PTR, "PCIR pointer").ok()?);
        if array::<4>(self.data, pcir, "PCIR").ok()? != *b"PCIR" {
            return None;
        }
        let vendor = u16_at(self.data, pcir + 4, "PCIR").ok()?;
        let device = u16_at(self.data, pcir + 6, "PCIR").ok()?;
        Some((vendor, device))
    }
}

/// Read a common table header at `offset`.
pub(crate) fn table_header(data: &[u8], offset: usize) -> Result<TableHeader, ParseError> {
    Ok(TableHeader {
        structure_size: u16_at(data, offset, "table header")?,
        format_revision: u8_at(data, offset + 2, "table header")?,
        content_revision: u8_at(data, offset + 3, "table header")?,
    })
}
