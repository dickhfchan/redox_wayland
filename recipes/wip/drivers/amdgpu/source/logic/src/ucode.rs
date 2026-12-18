/*
 * Copyright 2012 Advanced Micro Devices, Inc.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */
//! amdgpu firmware headers.
//!
//! Layouts from Linux amdgpu_ucode.h (MIT, notice above):
//! `struct common_firmware_header`, `struct mc_firmware_header_v1_0`,
//! `struct gfx_firmware_header_v1_0` and `struct rlc_firmware_header_v1_0`;
//! the size check is `amdgpu_ucode_validate`. Stricter than Linux, which
//! trusts the offsets and sizes: every array must lie inside the image,
//! after the header, in whole dwords (MC io_debug: whole index/data pairs),
//! the header version must be 1.0 and the ucode non-empty. The `crc32`
//! field is reported but, as in Linux, not checked.
use core::fmt;

use crate::bytes::{self, slice};
use crate::ParseError;

/// Bytes of `struct common_firmware_header`.
pub const COMMON_HEADER_BYTES: usize = 32;
/// Bytes of `struct mc_firmware_header_v1_0`.
pub const MC_HEADER_V1_0_BYTES: usize = 40;
/// Bytes of `struct gfx_firmware_header_v1_0` (PFP, ME, CE).
pub const GFX_HEADER_V1_0_BYTES: usize = 44;
/// Bytes of `struct rlc_firmware_header_v1_0`.
pub const RLC_HEADER_V1_0_BYTES: usize = 52;

/// Why a firmware image was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UcodeError {
    /// Shorter than its header.
    TooShort {
        /// Bytes needed.
        need: usize,
        /// Bytes available.
        have: usize,
    },
    /// `size_bytes` differs from the file size (amdgpu_ucode_validate).
    SizeMismatch {
        /// What the header says.
        header: u32,
        /// The file's size.
        file: usize,
    },
    /// `header_size_bytes` is smaller than the header or past the end.
    BadHeaderSize(u32),
    /// Not a header version this parser knows.
    UnsupportedVersion {
        /// header_version_major.
        major: u16,
        /// header_version_minor.
        minor: u16,
    },
    /// An array lies (partly) outside the image or inside the header.
    OutOfBounds {
        /// Which array.
        what: &'static str,
        /// Its offset.
        offset: u32,
        /// Its length.
        len: u32,
    },
    /// A size is not a whole number of dwords (or register pairs).
    Unaligned {
        /// Which size.
        what: &'static str,
        /// Its value.
        value: u32,
    },
    /// The ucode array is empty.
    NoUcode,
}

impl fmt::Display for UcodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort { need, have } => write!(f, "too short: need {need}, have {have}"),
            Self::SizeMismatch { header, file } => {
                write!(f, "header says {header} bytes, file has {file}")
            }
            Self::BadHeaderSize(s) => write!(f, "impossible header size {s}"),
            Self::UnsupportedVersion { major, minor } => {
                write!(f, "unsupported header version {major}.{minor}")
            }
            Self::OutOfBounds { what, offset, len } => {
                write!(f, "{what} at {offset:#x} (+{len:#x}) is outside the image")
            }
            Self::Unaligned { what, value } => write!(f, "{what} {value} is not whole dwords"),
            Self::NoUcode => f.write_str("no ucode"),
        }
    }
}

impl From<ParseError> for UcodeError {
    fn from(e: ParseError) -> Self {
        match e {
            ParseError::OutOfBounds { what, offset, len } => Self::OutOfBounds {
                what,
                offset: u32::try_from(offset).unwrap_or(u32::MAX),
                len: u32::try_from(len).unwrap_or(u32::MAX),
            },
            _ => Self::TooShort {
                need: COMMON_HEADER_BYTES,
                have: 0,
            },
        }
    }
}

/// `struct common_firmware_header`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct CommonHeader {
    pub size_bytes: u32,
    pub header_size_bytes: u32,
    pub header_version_major: u16,
    pub header_version_minor: u16,
    pub ip_version_major: u16,
    pub ip_version_minor: u16,
    pub ucode_version: u32,
    pub ucode_size_bytes: u32,
    pub ucode_array_offset_bytes: u32,
    pub crc32: u32,
}

impl CommonHeader {
    /// Parse and check `size_bytes` against `data.len()` and the header size.
    pub fn parse(data: &[u8]) -> Result<Self, UcodeError> {
        if data.len() < COMMON_HEADER_BYTES {
            return Err(UcodeError::TooShort {
                need: COMMON_HEADER_BYTES,
                have: data.len(),
            });
        }
        let u32_at = |off| bytes::u32_at(data, off, "firmware header");
        let u16_at = |off| bytes::u16_at(data, off, "firmware header");
        let h = Self {
            size_bytes: u32_at(0)?,
            header_size_bytes: u32_at(4)?,
            header_version_major: u16_at(8)?,
            header_version_minor: u16_at(10)?,
            ip_version_major: u16_at(12)?,
            ip_version_minor: u16_at(14)?,
            ucode_version: u32_at(16)?,
            ucode_size_bytes: u32_at(20)?,
            ucode_array_offset_bytes: u32_at(24)?,
            crc32: u32_at(28)?,
        };
        if usize::try_from(h.size_bytes).ok() != Some(data.len()) {
            return Err(UcodeError::SizeMismatch {
                header: h.size_bytes,
                file: data.len(),
            });
        }
        let hs = usize::try_from(h.header_size_bytes).unwrap_or(usize::MAX);
        if hs < COMMON_HEADER_BYTES || hs > data.len() {
            return Err(UcodeError::BadHeaderSize(h.header_size_bytes));
        }
        Ok(h)
    }
}

/// An array of `len` bytes at `offset`, after the header and inside `data`,
/// `len` a multiple of `unit`.
fn array<'a>(
    data: &'a [u8],
    header_size: u32,
    offset: u32,
    len: u32,
    unit: u32,
    what: &'static str,
) -> Result<&'a [u8], UcodeError> {
    if !len.is_multiple_of(unit) {
        return Err(UcodeError::Unaligned { what, value: len });
    }
    let oob = UcodeError::OutOfBounds { what, offset, len };
    if offset < header_size {
        return Err(oob);
    }
    let (Ok(o), Ok(l)) = (usize::try_from(offset), usize::try_from(len)) else {
        return Err(oob);
    };
    slice(data, o, l, what).map_err(|_| oob)
}

fn le_words(data: &[u8]) -> impl Iterator<Item = u32> + '_ {
    data.chunks_exact(4).map(|c| {
        let mut w = [0u8; 4];
        w.copy_from_slice(c);
        u32::from_le_bytes(w)
    })
}

/// A validated `mc_firmware_header_v1_0` image (`*_mc.bin`).
#[derive(Debug, Clone, Copy)]
pub struct McFirmware<'a> {
    header: CommonHeader,
    io_debug: &'a [u8],
    ucode: &'a [u8],
}

impl<'a> McFirmware<'a> {
    /// Validate `data` as an MC v1.0 firmware image.
    pub fn parse(data: &'a [u8]) -> Result<Self, UcodeError> {
        let header = CommonHeader::parse(data)?;
        let (major, minor) = (header.header_version_major, header.header_version_minor);
        if (major, minor) != (1, 0) {
            return Err(UcodeError::UnsupportedVersion { major, minor });
        }
        let hs = header.header_size_bytes;
        if usize::try_from(hs).unwrap_or(0) < MC_HEADER_V1_0_BYTES {
            return Err(UcodeError::BadHeaderSize(hs));
        }
        let io_size = bytes::u32_at(data, 32, "MC header")?;
        let io_offset = bytes::u32_at(data, 36, "MC header")?;
        let io_debug = array(data, hs, io_offset, io_size, 8, "io_debug array")?;
        let ucode = array(
            data,
            hs,
            header.ucode_array_offset_bytes,
            header.ucode_size_bytes,
            4,
            "ucode array",
        )?;
        if ucode.is_empty() {
            return Err(UcodeError::NoUcode);
        }
        Ok(Self {
            header,
            io_debug,
            ucode,
        })
    }

    /// The common header (ucode_version is `adev->gmc.fw_version`).
    pub fn header(&self) -> &CommonHeader {
        &self.header
    }

    /// The (MC_SEQ_IO_DEBUG_INDEX, MC_SEQ_IO_DEBUG_DATA) pairs.
    pub fn io_debug_pairs(&self) -> impl Iterator<Item = (u32, u32)> + 'a {
        let words: &'a [u8] = self.io_debug;
        words.chunks_exact(8).map(|pair| {
            let mut w = le_words(pair);
            (w.next().unwrap_or(0), w.next().unwrap_or(0))
        })
    }

    /// The ucode dwords for MC_SEQ_SUP_PGM.
    pub fn ucode_words(&self) -> impl Iterator<Item = u32> + 'a {
        le_words(self.ucode)
    }
}

/// The common header of a v1.0 image whose header is at least `min` bytes,
/// and its ucode array (whole dwords, after the header, non-empty).
fn v1_ucode(data: &[u8], min: usize) -> Result<(CommonHeader, &[u8]), UcodeError> {
    let header = CommonHeader::parse(data)?;
    let (major, minor) = (header.header_version_major, header.header_version_minor);
    if (major, minor) != (1, 0) {
        return Err(UcodeError::UnsupportedVersion { major, minor });
    }
    let hs = header.header_size_bytes;
    if usize::try_from(hs).unwrap_or(0) < min {
        return Err(UcodeError::BadHeaderSize(hs));
    }
    let ucode = array(
        data,
        hs,
        header.ucode_array_offset_bytes,
        header.ucode_size_bytes,
        4,
        "ucode array",
    )?;
    if ucode.is_empty() {
        return Err(UcodeError::NoUcode);
    }
    Ok((header, ucode))
}

/// A validated `gfx_firmware_header_v1_0` image (`*_pfp.bin`, `*_me.bin`,
/// `*_ce.bin`), as `gfx_v6_0_cp_gfx_load_microcode` uploads it.
#[derive(Debug, Clone, Copy)]
pub struct GfxFirmware<'a> {
    header: CommonHeader,
    feature_version: u32,
    jt: (u32, u32),
    ucode: &'a [u8],
}

impl<'a> GfxFirmware<'a> {
    /// Validate `data` as a GFX v1.0 firmware image. The jump table
    /// (dwords into the ucode; unused on SI) must lie inside the ucode.
    pub fn parse(data: &'a [u8]) -> Result<Self, UcodeError> {
        let (header, ucode) = v1_ucode(data, GFX_HEADER_V1_0_BYTES)?;
        let at = |off| bytes::u32_at(data, off, "GFX header");
        let (feature_version, jt_offset, jt_size) = (at(32)?, at(36)?, at(40)?);
        let dwords = (ucode.len() / 4) as u64;
        if u64::from(jt_offset) + u64::from(jt_size) > dwords {
            return Err(UcodeError::OutOfBounds {
                what: "jump table",
                offset: jt_offset,
                len: jt_size,
            });
        }
        Ok(Self {
            header,
            feature_version,
            jt: (jt_offset, jt_size),
            ucode,
        })
    }

    /// The common header (ucode_version is the `*_fw_version`).
    pub fn header(&self) -> &CommonHeader {
        &self.header
    }

    /// `ucode_feature_version`.
    pub fn feature_version(&self) -> u32 {
        self.feature_version
    }

    /// (`jt_offset`, `jt_size`) in dwords.
    pub fn jump_table(&self) -> (u32, u32) {
        self.jt
    }

    /// Number of ucode dwords.
    pub fn ucode_dwords(&self) -> usize {
        self.ucode.len() / 4
    }

    /// The ucode dwords, in upload order.
    pub fn ucode_words(&self) -> impl Iterator<Item = u32> + 'a {
        le_words(self.ucode)
    }
}

/// A validated `rlc_firmware_header_v1_0` image (`*_rlc.bin`), as
/// `gfx_v6_0_rlc_resume` uploads it.
#[derive(Debug, Clone, Copy)]
pub struct RlcFirmware<'a> {
    header: CommonHeader,
    feature_version: u32,
    avail_scratch_ram_locations: u32,
    ucode: &'a [u8],
}

impl<'a> RlcFirmware<'a> {
    /// Validate `data` as an RLC v1.0 firmware image.
    pub fn parse(data: &'a [u8]) -> Result<Self, UcodeError> {
        let (header, ucode) = v1_ucode(data, RLC_HEADER_V1_0_BYTES)?;
        let at = |off| bytes::u32_at(data, off, "RLC header");
        Ok(Self {
            header,
            feature_version: at(32)?,
            avail_scratch_ram_locations: at(44)?,
            ucode,
        })
    }

    /// The common header.
    pub fn header(&self) -> &CommonHeader {
        &self.header
    }

    /// `ucode_feature_version`.
    pub fn feature_version(&self) -> u32 {
        self.feature_version
    }

    /// `avail_scratch_ram_locations`.
    pub fn avail_scratch_ram_locations(&self) -> u32 {
        self.avail_scratch_ram_locations
    }

    /// Number of ucode dwords.
    pub fn ucode_dwords(&self) -> usize {
        self.ucode.len() / 4
    }

    /// The ucode dwords, in upload order.
    pub fn ucode_words(&self) -> impl Iterator<Item = u32> + 'a {
        le_words(self.ucode)
    }
}
