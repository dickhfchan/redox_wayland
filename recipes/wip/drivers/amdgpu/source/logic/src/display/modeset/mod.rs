//! M1b: light one DisplayPort monitor. The modeset of Linux's legacy
//! DCE6 path for one CRTC and one DIG encoder, in the order the DRM
//! helpers call it (`drm_crtc_helper_set_mode`): the `dce_v6_0_hw_init`
//! pieces it needs, `mode_fixup` (AdjustDisplayPll, PLL and DIG choice),
//! encoder `prepare`, CRTC `prepare`, CRTC `mode_set` (pixel clock, DTD
//! timing, scanout surface, line buffer and watermarks), encoder
//! `mode_set`, CRTC `commit` and encoder `commit` (DIG setup, transmitter
//! enable, link training, DP video on). See [`seq::modeset`].
//!
//! The hardware is behind [`DisplayHw`]: ATOM command tables, MMIO and the
//! connector's AUX channel. [`atom_hw::AtomDisplayHw`] implements it over
//! the interpreter; tests use recording fakes.
use alloc::vec::Vec;
use core::fmt;

use super::atom_args::ArgsError;
use super::dp::aux::AuxChannel;
use super::dp::train::TrainError;
use super::pll::PllError;
use super::surface::SurfaceError;

pub mod atom_hw;
pub mod blank;
pub mod init;
pub mod seq;
mod source;

/// What a modeset needs from the hardware.
pub trait DisplayHw: AuxChannel {
    /// `(frev, crev)` of command table `index`, `None` if the VBIOS has
    /// no such table.
    fn table_rev(&mut self, index: usize) -> Option<(u8, u8)>;
    /// Run command table `index` with `args` as its parameter space; the
    /// parameter space bytes afterwards (at least `args.len()`).
    fn run_table(&mut self, index: usize, args: &[u8]) -> Result<Vec<u8>, ModesetError>;
    /// Read MMIO register `reg`.
    fn rreg(&mut self, reg: u32) -> u32;
    /// Write MMIO register `reg`.
    fn wreg(&mut self, reg: u32, value: u32);
    /// Progress: the sequence is at `name` (for the log).
    fn step(&mut self, _name: &'static str) {}
}

/// Why the modeset stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModesetError {
    /// The VBIOS lacks a table the step needs.
    MissingTable(&'static str),
    /// A table failed to run.
    Table(&'static str),
    /// Arguments could not be built (often an unknown table revision).
    Args(&'static str, ArgsError),
    /// No PLL dividers for the clock.
    Pll(PllError),
    /// The scanout surface does not fit the mode.
    Surface(SurfaceError),
    /// A register poll timed out.
    Timeout(&'static str),
    /// The output is not one this path drives (not a UNIPHY, bad CRTC...).
    BadOutput(&'static str),
    /// Link training failed.
    Train(TrainError),
}

impl fmt::Display for ModesetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTable(s) => write!(f, "{s}: VBIOS has no such table"),
            Self::Table(s) => write!(f, "{s}: table failed"),
            Self::Args(s, e) => write!(f, "{s}: arguments: {e:?}"),
            Self::Pll(e) => write!(f, "PLL: {e:?}"),
            Self::Surface(e) => write!(f, "surface: {e:?}"),
            Self::Timeout(s) => write!(f, "{s}: timed out"),
            Self::BadOutput(s) => write!(f, "output: {s}"),
            Self::Train(e) => write!(f, "link training: {e:?}"),
        }
    }
}
