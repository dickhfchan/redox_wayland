//! M3 hardware self-test: make the GPU raise one interrupt with no ring
//! and no monitor, using an HPD pin.
//!
//! An HPD pin interrupts while its sense equals its polarity:
//! `dce_v6_0_hpd_set_polarity` arms a disconnected pin with POLARITY set
//! (fire on connect) and a connected one with it clear. Setting the
//! polarity to the current sense therefore fires at once on an idle pin.
//! That reading of the hardware is unverified, so [`polarity_attempts`]
//! also offers the opposite polarity as a second try. [`rearm_writes`]
//! then acks and arms the pin as Linux does, which must stop it.
use alloc::vec::Vec;

use super::{classify, IrqSource, IvEntry};
use crate::display::hpd::{
    hpd_ack_write, hpd_enable_write, hpd_polarity_write, hpd_regs, hpd_sense,
};
use crate::display::regs::hpd as h;
use crate::RegWrite;

/// An HPD pin's registers as read before the test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HpdPin {
    /// DC_HPDn_CONTROL.
    pub control: u32,
    /// DC_HPDn_INT_CONTROL.
    pub int_control: u32,
    /// DC_HPDn_INT_STATUS.
    pub int_status: u32,
}

/// POLARITY values to try, most likely to fire first.
pub fn polarity_attempts(pin: &HpdPin) -> [bool; 2] {
    let sense = hpd_sense(pin.int_status);
    [sense, !sense]
}

fn with_bit(value: u32, bit: u32, on: bool) -> u32 {
    if on {
        value | bit
    } else {
        value & !bit
    }
}

/// Enable the pin, ack anything stale, then enable its interrupt with
/// `polarity`.
pub fn fire_writes(n: usize, pin: &HpdPin, polarity: bool) -> Option<Vec<RegWrite>> {
    let regs = hpd_regs(n)?;
    let int_control = pin.int_control & !h::INT_ACK;
    let armed = with_bit(int_control | h::INT_EN, h::INT_POLARITY, polarity);
    Some(alloc::vec![
        hpd_enable_write(n, pin.control, true)?,
        hpd_ack_write(n, int_control & !h::INT_EN)?,
        RegWrite::new(regs.int_control, armed),
    ])
}

/// Arm for the next change of `sense` (`dce_v6_0_hpd_set_polarity`), then
/// ack (`dce_v6_0_hpd_int_ack`). Polarity goes first: while it still
/// matches the sense, a level-sensitive pin would latch again after an ack.
pub fn rearm_writes(n: usize, int_control: u32, sense: bool) -> Option<[RegWrite; 2]> {
    let polarity = hpd_polarity_write(n, int_control & !h::INT_ACK, sense)?;
    Some([polarity, hpd_ack_write(n, polarity.value)?])
}

/// Put the pin back as it was found (interrupt control first).
pub fn restore_writes(n: usize, original: &HpdPin) -> Option<[RegWrite; 2]> {
    let regs = hpd_regs(n)?;
    Some([
        RegWrite::new(regs.int_control, original.int_control & !h::INT_ACK),
        RegWrite::new(regs.control, original.control),
    ])
}

/// What the IH ring held after the test.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HpdFinding {
    /// Hot-plug IVs for the test pin.
    pub hits: usize,
    /// Every other IV, classified.
    pub others: Vec<IrqSource>,
}

/// Count the test pin's hot-plug IVs in `entries`.
pub fn find_hotplug(entries: &[IvEntry], n: u8) -> HpdFinding {
    let mut f = HpdFinding::default();
    for e in entries {
        match classify(e) {
            IrqSource::Hotplug { hpd } if hpd == n => f.hits += 1,
            other => f.others.push(other),
        }
    }
    f
}
