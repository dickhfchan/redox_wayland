//! VBIOS identity strings (part number, build date), as Linux atom.c
//! `atom_get_vbios_pn` / `atom_get_vbios_date` find them, with offsets from
//! atomfirmware.h (MIT). Bounded and ASCII-only: the strings are untrusted.
use alloc::string::String;

use super::rom::VbiosImage;

/// OFFSET_TO_GET_ATOMBIOS_NUMBER_OF_STRINGS.
const NUMBER_OF_STRINGS: usize = 0x2F;
/// OFFSET_TO_GET_ATOMBIOS_STRING_START.
const STRING_START: usize = 0x6E;
/// OFFSET_TO_VBIOS_PART_NUMBER.
const PART_NUMBER: usize = 0x80;
/// OFFSET_TO_VBIOS_DATE.
const DATE: usize = 0x50;
/// BIOS_ATOM_PREFIX and the window atom.c searches for it.
const ATOM_PREFIX: &[u8] = b"ATOMBIOS";
const SEARCH: core::ops::RangeInclusive<usize> = 3..=1024;
/// BIOS_STRING_LENGTH.
const MAX_LEN: usize = 43;

impl<'a> VbiosImage<'a> {
    /// The VBIOS part number, e.g. "113-C4012PA-012".
    pub fn part_number(&self) -> Option<&'a str> {
        let data = self.data;
        let primary = if data.get(NUMBER_OF_STRINGS).copied().unwrap_or(0) != 0 {
            let lo = data.get(STRING_START).copied()?;
            let hi = data.get(STRING_START + 1).copied()?;
            usize::from(u16::from_le_bytes([lo, hi]))
        } else {
            PART_NUMBER
        };
        let start = match data.get(primary) {
            Some(&b) if b != 0 => primary,
            _ => find_prefix(data)? + ATOM_PREFIX.len(),
        };
        let start = if data.get(start) == Some(&0) {
            start + 1
        } else {
            start
        };
        let tail = data.get(start..)?;
        let len = tail
            .iter()
            .take(MAX_LEN)
            .take_while(|&&c| (b' '..=b'z').contains(&c))
            .count();
        let s = core::str::from_utf8(tail.get(..len)?).ok()?;
        (!s.is_empty()).then_some(s)
    }

    /// The build date as "YYYY/MM/DD HH:MM", from the "MM/DD/YY HH:MM" stamp.
    pub fn build_date(&self) -> Option<String> {
        let d = self.data.get(DATE..DATE + 14)?;
        if !d.iter().all(|c| (b' '..=b'~').contains(c)) {
            return None;
        }
        let pick = |r: core::ops::Range<usize>| d.get(r).and_then(|b| core::str::from_utf8(b).ok());
        let mut out = String::from("20");
        for part in [
            pick(6..8)?,
            "/",
            pick(0..2)?,
            "/",
            pick(3..5)?,
            " ",
            pick(9..14)?,
        ] {
            out.push_str(part);
        }
        Some(out)
    }
}

fn find_prefix(data: &[u8]) -> Option<usize> {
    SEARCH
        .clone()
        .find(|&at| data.get(at..at + ATOM_PREFIX.len()) == Some(ATOM_PREFIX))
}
