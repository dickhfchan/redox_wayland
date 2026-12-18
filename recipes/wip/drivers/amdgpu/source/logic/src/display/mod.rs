//! DCE 6.0 display (M1): the pure parts of Linux's legacy (non-DC) display
//! path for SI (Pitcairn/Tahiti/Verde/Oland).
//!
//! Everything here turns inputs into computed values, [`crate::RegWrite`] lists
//! or ATOM command-table argument bytes; the daemon replays the writes
//! through MMIO and runs the tables through [`crate::atom::Interpreter`].
//! Read-modify-write registers take the value the daemon read as an input.
//!
//! - [`edid`]: EDID base block (header, checksum, identity, timings, range).
//! - [`mode`], [`limits`]: DRM-style modes, CVT reduced blanking, DCE6
//!   mode validation.
//! - [`pll`]: the `amdgpu_pll_compute` divider search.
//! - [`vbios`]: Object_Header display paths, GPIO_I2C_Info, GPIO_Pin_LUT,
//!   PPLL limits from FirmwareInfo.
//! - [`surface`], [`bandwidth`], [`crtc`]: dce_v6_0.c register programming.
//! - [`atom_args`]: SetPixelClock, SetCRTC_Timing, EnableCRTC, BlankCRTC,
//!   DIG encoder/transmitter control arguments.
//! - [`hpd`]: hotplug and display interrupt decoding.
//! - [`dp`]: DisplayPort AUX, DPCD, EDID over AUX, link training.
//! - [`ddc`], [`cea`]: EDID over bit-banged I2C for HDMI/DVI sinks, and
//!   the HDMI vendor block.
//! - [`kms`]: a sink's mode list, dumb buffer layout, plane updates.
//! - [`hdmi`]: the AVI infoframe and the registers that send it.
//! - [`modeset`]: the M1b modeset of one DP output.
//! - [`pipe`]: LUT, cursor, FMT and interleave registers.
pub mod atom_args;
pub mod bandwidth;
pub mod cea;
pub mod crtc;
pub mod cursor;
pub mod ddc;
pub mod dp;
pub mod edid;
mod edid_timing;
mod fixed;
pub mod hdmi;
pub mod hpd;
pub mod kms;
pub mod limits;
pub mod mode;
pub mod modeset;
pub mod pipe;
pub mod pll;
pub mod regs;
pub mod surface;
pub mod test_pattern;
pub mod tiling;
pub mod vbios;

/// CRTCs on Tahiti / Pitcairn / Verde (Oland has 2).
pub const MAX_CRTCS: usize = 6;
/// HPD pins on DCE6.
pub const MAX_HPD: usize = 6;
