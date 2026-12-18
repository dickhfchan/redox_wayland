//! EDID base block parsing (untrusted input).
//!
//! Written from the VESA E-EDID 1.4 structure: the 8-byte header, the
//! byte-sum checksum, vendor/product/serial, the input type, established
//! and standard timings, the four 18-byte descriptors (detailed timings,
//! range limits 0xFD, monitor name 0xFC) and the extension count.
//! Extension blocks are not parsed. Every read is bounds-checked; anything
//! malformed is an error or skipped, never a panic.
use alloc::string::String;
use alloc::vec::Vec;

use super::edid_timing::{detailed, established, standard};
use super::limits::{validate, ModeLimits};
use super::mode::{cvt_reduced, dmt_640x480_60, Mode};
use crate::bytes::{array, slice, u16_at, u32_at, u8_at};
use crate::ParseError;

/// Size of an EDID block.
pub const EDID_BLOCK_LEN: usize = 128;
const HEADER: [u8; 8] = [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0];
const DESCRIPTORS: [usize; 4] = [54, 72, 90, 108];

/// Why an EDID was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdidError {
    /// Less than one 128-byte block.
    TooShort,
    /// The fixed 00 FF .. FF 00 header is wrong.
    BadHeader,
    /// The base block does not sum to 0 (mod 256).
    BadChecksum,
}

impl From<ParseError> for EdidError {
    fn from(_: ParseError) -> Self {
        Self::TooShort
    }
}

/// A timing named by size and refresh (established / standard timings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StdTiming {
    /// Width.
    pub hdisplay: u32,
    /// Height.
    pub vdisplay: u32,
    /// Refresh rate (Hz).
    pub refresh: u32,
    /// Interlaced (only the 1024x768@87 established timing).
    pub interlaced: bool,
}

/// The display range limits descriptor (tag 0xFD).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeLimits {
    /// Minimum vertical rate (Hz).
    pub min_v_hz: u32,
    /// Maximum vertical rate (Hz).
    pub max_v_hz: u32,
    /// Minimum horizontal rate (kHz).
    pub min_h_khz: u32,
    /// Maximum horizontal rate (kHz).
    pub max_h_khz: u32,
    /// Maximum pixel clock (kHz), `None` if the byte is 0.
    pub max_pixel_clock_khz: Option<u32>,
}

/// The parsed base block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edid {
    /// Manufacturer ID, three letters.
    pub vendor: [u8; 3],
    /// Product code.
    pub product: u16,
    /// Serial number.
    pub serial: u32,
    /// EDID version (1).
    pub version: u8,
    /// EDID revision.
    pub revision: u8,
    /// Digital input.
    pub digital: bool,
    /// Number of extension blocks that follow (not parsed).
    pub extension_count: u8,
    /// The preferred timing: the first descriptor, if a usable timing.
    pub preferred: Option<Mode>,
    /// All usable detailed timings, in descriptor order.
    pub detailed: Vec<Mode>,
    /// Established timings.
    pub established: Vec<StdTiming>,
    /// Standard timings.
    pub standard: Vec<StdTiming>,
    /// Range limits, if present.
    pub range: Option<RangeLimits>,
    /// Monitor name, if present (printable ASCII only).
    pub name: Option<String>,
}

fn vendor_letters(raw: u16) -> [u8; 3] {
    let l = |shift: u16| {
        let v = ((raw >> shift) & 0x1F) as u8;
        if (1..=26).contains(&v) {
            b'A' + v - 1
        } else {
            b'?'
        }
    };
    [l(10), l(5), l(0)]
}

fn range_limits(d: &[u8]) -> Result<RangeLimits, ParseError> {
    let flags = u8_at(d, 4, "range")?;
    // EDID 1.4 rate offsets: +255 to the max (bits 1 / 3) and min (0 / 2).
    let off = |bit: u8| if flags & bit != 0 { 255 } else { 0 };
    let v = |i| u8_at(d, i, "range").map(u32::from);
    let pclk = v(9)?;
    Ok(RangeLimits {
        min_v_hz: v(5)? + if flags & 3 == 3 { 255 } else { 0 },
        max_v_hz: v(6)? + off(0x02),
        min_h_khz: v(7)? + if flags & 0xC == 0xC { 255 } else { 0 },
        max_h_khz: v(8)? + off(0x08),
        max_pixel_clock_khz: (pclk != 0).then_some(pclk * 10_000),
    })
}

fn monitor_name(d: &[u8]) -> Option<String> {
    let text = d.get(5..18)?;
    let end = text.iter().position(|&c| c == 0x0A).unwrap_or(text.len());
    let s: String = text.get(..end)?.iter().map(|&c| char::from(c)).collect();
    let s = String::from(s.trim_end());
    (!s.is_empty() && s.bytes().all(|c| (0x20..0x7F).contains(&c))).then_some(s)
}

impl Edid {
    /// Parse the base block of `data` (extensions may follow).
    pub fn parse(data: &[u8]) -> Result<Self, EdidError> {
        let block = data.get(..EDID_BLOCK_LEN).ok_or(EdidError::TooShort)?;
        if array::<8>(block, 0, "EDID header")? != HEADER {
            return Err(EdidError::BadHeader);
        }
        if block.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0 {
            return Err(EdidError::BadChecksum);
        }
        let revision = u8_at(block, 19, "EDID")?;
        let mut edid = Self {
            vendor: vendor_letters(u16::from_be_bytes(array(block, 8, "EDID")?)),
            product: u16_at(block, 10, "EDID")?,
            serial: u32_at(block, 12, "EDID")?,
            version: u8_at(block, 18, "EDID")?,
            revision,
            digital: u8_at(block, 20, "EDID")? & 0x80 != 0,
            extension_count: u8_at(block, 126, "EDID")?,
            preferred: None,
            detailed: Vec::new(),
            established: established(array(block, 35, "EDID")?),
            standard: Vec::new(),
            range: None,
            name: None,
        };
        for i in 0..8 {
            let [b0, b1] = array::<2>(block, 38 + 2 * i, "EDID")?;
            edid.standard.extend(standard(b0, b1, revision));
        }
        edid.parse_descriptors(block)?;
        Ok(edid)
    }

    fn parse_descriptors(&mut self, block: &[u8]) -> Result<(), ParseError> {
        for (n, &at) in DESCRIPTORS.iter().enumerate() {
            let d = slice(block, at, 18, "EDID descriptor")?;
            if u16_at(d, 0, "EDID descriptor")? != 0 {
                let mode = detailed(d);
                if n == 0 {
                    self.preferred = mode;
                }
                self.detailed.extend(mode);
                continue;
            }
            match u8_at(d, 3, "EDID descriptor")? {
                0xFD => self.range = Some(range_limits(d)?),
                0xFC => self.name = monitor_name(d),
                _ => {}
            }
        }
        Ok(())
    }

    /// The range descriptor's maximum pixel clock (kHz), if given.
    pub fn max_pixel_clock_khz(&self) -> Option<u32> {
        self.range.and_then(|r| r.max_pixel_clock_khz)
    }

    /// A CVT reduced-blanking mode (640x480@60: DMT) for each progressive
    /// standard and established timing, in EDID order.
    pub fn standard_modes(&self) -> Vec<Mode> {
        self.standard
            .iter()
            .chain(self.established.iter())
            .filter(|t| !t.interlaced)
            .filter_map(fallback_mode)
            .collect()
    }

    /// The mode to light the display with: the preferred timing if it
    /// passes `limits`; else the largest established/standard size whose
    /// CVT reduced-blanking mode (DMT for 640x480@60) passes `limits` and
    /// the range descriptor's pixel clock; else DMT 640x480@60.
    pub fn choose_mode(&self, limits: &ModeLimits) -> Mode {
        if let Some(m) = self.preferred.filter(|m| validate(m, limits).is_ok()) {
            return m;
        }
        let cap = self.max_pixel_clock_khz().unwrap_or(u32::MAX);
        let mut sizes: Vec<StdTiming> = self
            .standard
            .iter()
            .chain(self.established.iter())
            .filter(|t| !t.interlaced)
            .copied()
            .collect();
        sizes.sort_by_key(|t| core::cmp::Reverse(u64::from(t.hdisplay) * u64::from(t.vdisplay)));
        sizes
            .iter()
            .filter_map(fallback_mode)
            .find(|m| m.clock <= cap && validate(m, limits).is_ok())
            .unwrap_or_else(dmt_640x480_60)
    }
}

fn fallback_mode(t: &StdTiming) -> Option<Mode> {
    if (t.hdisplay, t.vdisplay, t.refresh) == (640, 480, 60) {
        return Some(dmt_640x480_60());
    }
    cvt_reduced(t.hdisplay, t.vdisplay, t.refresh)
}
