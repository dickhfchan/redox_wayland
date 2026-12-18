//! EDID blocks over DDC (E-DDC: EEPROM at 0x50, segment pointer at 0x30),
//! with the re-reads of a bad block that `drm_do_get_edid` does.
use alloc::vec::Vec;
use core::fmt;

use super::bitbang::{transfer, I2cError, Msg};
use super::I2cLines;
use crate::display::edid::EDID_BLOCK_LEN;

/// The EDID EEPROM.
const EDID_ADDR: u8 = 0x50;
/// The E-DDC segment pointer.
const SEGMENT_ADDR: u8 = 0x30;
/// Reads of one block before giving up on it.
pub const EDID_TRIES: u32 = 4;
/// What every base block starts with.
const HEADER: [u8; 8] = [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0];
/// Offset of the extension count in the base block.
const EXTENSION_COUNT: usize = 126;

/// Why no EDID was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DdcError {
    /// The bus failed.
    I2c(I2cError),
    /// Block n kept failing its checksum.
    Checksum(u8),
    /// The base block's checksum is right but it is not an EDID.
    Header,
}

impl fmt::Display for DdcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::I2c(e) => write!(f, "{e}"),
            Self::Checksum(n) => write!(f, "EDID block {n}: bad checksum"),
            Self::Header => f.write_str("EDID block 0: no EDID header"),
        }
    }
}

fn read_once<L: I2cLines>(lines: &mut L, block: u8) -> Result<[u8; EDID_BLOCK_LEN], I2cError> {
    let mut out = [0u8; EDID_BLOCK_LEN];
    let segment = [block / 2];
    let offset = [(block % 2) * 128];
    let read = Msg::Read(EDID_ADDR, &mut out);
    if segment[0] == 0 {
        transfer(lines, &mut [Msg::Write(EDID_ADDR, &offset), read])?;
    } else {
        let seg = Msg::Write(SEGMENT_ADDR, &segment);
        transfer(lines, &mut [seg, Msg::Write(EDID_ADDR, &offset), read])?;
    }
    Ok(out)
}

fn read_block<L: I2cLines>(lines: &mut L, block: u8) -> Result<[u8; EDID_BLOCK_LEN], DdcError> {
    let mut last = DdcError::Checksum(block);
    for _ in 0..EDID_TRIES {
        match read_once(lines, block) {
            Ok(b) if b.iter().fold(0u8, |a, &x| a.wrapping_add(x)) == 0 => return Ok(b),
            Ok(_) => last = DdcError::Checksum(block),
            // Nobody there: asking again does not help.
            Err(e @ (I2cError::AddrNack(_) | I2cError::BusStuck { .. })) => {
                return Err(DdcError::I2c(e))
            }
            Err(e) => last = DdcError::I2c(e),
        }
    }
    Err(last)
}

/// Read the base block and up to `max_extensions` extension blocks. An
/// extension that cannot be read ends the list early; the base block
/// must be good.
pub fn read_edid<L: I2cLines>(
    lines: &mut L,
    max_extensions: u8,
) -> Result<Vec<[u8; EDID_BLOCK_LEN]>, DdcError> {
    let base = read_block(lines, 0)?;
    if !base.starts_with(&HEADER) {
        return Err(DdcError::Header);
    }
    let extensions = base
        .get(EXTENSION_COUNT)
        .map_or(0, |&n| n.min(max_extensions));
    let mut blocks = Vec::with_capacity(1 + usize::from(extensions));
    blocks.push(base);
    for n in 1..=extensions {
        match read_block(lines, n) {
            Ok(b) => blocks.push(b),
            Err(_) => break,
        }
    }
    Ok(blocks)
}
