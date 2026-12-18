//! Milestone M1c2b: what a running CRTC shows besides its surface.
//! Nothing to show (SETCRTC without a mode, the primary plane without a
//! framebuffer: a VT with no client, a client that left) blanks it: the
//! timing and the link stay up, the monitor shows black, and the next
//! framebuffer unblanks without a modeset. And the gamma ramp of
//! MODE_SETGAMMA, kept across modesets.
use amdgpu_logic::atom::Interpreter;
use amdgpu_logic::display::dp::atom_aux::HPD_NONE;
use amdgpu_logic::display::modeset::atom_hw::AtomDisplayHw;
use amdgpu_logic::display::modeset::blank::set_blank;
use amdgpu_logic::display::pipe::{gamma_lut_writes, load_lut_writes};

use crate::kms::Display;
use crate::m1b::{Logged, CRTC};
use crate::mmio::Mmio;

/// How many blanks and unblanks are logged.
const BLANK_LOGS: u8 = 6;

impl Display {
    /// Blank the output if it runs.
    pub fn blank(&mut self, mmio: &mut Mmio) {
        if self.running.is_none() || self.blanked {
            return;
        }
        if self.run_blank(mmio, true) {
            self.blanked = true;
        }
    }

    /// Show the picture again after [`Display::blank`].
    pub fn unblank(&mut self, mmio: &mut Mmio) {
        if self.blanked && self.run_blank(mmio, false) {
            self.blanked = false;
        }
    }

    fn run_blank(&mut self, mmio: &mut Mmio, blank: bool) -> bool {
        let Some(f) = self.running.and_then(|(_, s)| self.sinks.get(s)) else {
            return false;
        };
        let Some(ddc) = f.path.ddc else { return false };
        let hpd = f.path.hpd.map_or(HPD_NONE, |h| h.pin);
        let mut interp = Interpreter::new(self.image);
        let hw = AtomDisplayHw::new(self.image, &mut interp, mmio, ddc.i2c_id, hpd);
        // the first few are worth a line and the table's steps
        let quiet = self.blank_logs >= BLANK_LOGS;
        let r = if quiet {
            let mut hw = hw;
            set_blank(&mut hw, CRTC, blank)
        } else {
            set_blank(&mut Logged(hw, "M1c2"), CRTC, blank)
        };
        match r {
            Ok(()) => {
                if !quiet {
                    log::info!(
                        "amdgpud: M1c2 output: {} (BlankCRTC)",
                        if blank { "blanked" } else { "unblanked" }
                    );
                }
                self.blank_logs = self.blank_logs.saturating_add(1);
                true
            }
            Err(e) => {
                log::warn!("amdgpud: M1c2 output: BlankCRTC({blank}): {e}");
                false
            }
        }
    }

    /// MODE_SETGAMMA's ramp (`None`: the identity ramp).
    pub fn set_gamma(&mut self, mmio: &mut Mmio, lut: Option<Vec<[u16; 3]>>) {
        if lut == self.gamma {
            return;
        }
        self.gamma = lut;
        if self.running.is_some() {
            log::info!(
                "amdgpud: M1c2 gamma: {}",
                if self.gamma.is_some() {
                    "a client's ramp"
                } else {
                    "the identity ramp"
                }
            );
            self.load_gamma(mmio);
        }
    }

    /// Write the ramp (after a modeset, which loads the identity one).
    pub(crate) fn load_gamma(&self, mmio: &mut Mmio) {
        let crtc = usize::from(CRTC);
        let writes = match &self.gamma {
            Some(lut) => gamma_lut_writes(crtc, lut),
            None => load_lut_writes(crtc),
        };
        for w in writes.unwrap_or_default() {
            mmio.wreg(w.reg, w.value);
        }
    }
}
