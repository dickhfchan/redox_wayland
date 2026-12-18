//! Milestone M1c2b: the HPD pins of the DisplayPort connectors. Each is
//! armed for the next change of its sense line (`dce_v6_0_hpd_init`); an
//! HPD IV is acked and the pin re-armed at once (`dce_v6_0_hpd_irq`), and
//! the serving loop then looks at the connectors again (`kms_hotplug`).
use amdgpu_logic::display::hpd::{hpd_arm_writes, hpd_regs, hpd_sense};
use amdgpu_logic::ih::selftest::rearm_writes;

use crate::mmio::Mmio;

/// Whether pin `pin` (0-based) senses a monitor.
pub fn sense(mmio: &mut Mmio, pin: u8) -> Option<bool> {
    let r = hpd_regs(usize::from(pin))?;
    Some(hpd_sense(mmio.rreg(r.int_status)))
}

/// Enable the pin and its interrupt; the sense line as found.
pub fn arm(mmio: &mut Mmio, pin: u8) -> Option<bool> {
    let n = usize::from(pin);
    let r = hpd_regs(n)?;
    let connected = hpd_sense(mmio.rreg(r.int_status));
    let (control, int_control) = (mmio.rreg(r.control), mmio.rreg(r.int_control));
    for w in hpd_arm_writes(n, control, int_control, connected)? {
        mmio.wreg(w.reg, w.value);
    }
    Some(connected)
}

/// An HPD IV for `pin`: ack it and arm the pin for the next change.
pub fn ack(mmio: &mut Mmio, pin: u8) {
    let n = usize::from(pin);
    let Some(r) = hpd_regs(n) else { return };
    let connected = hpd_sense(mmio.rreg(r.int_status));
    let int_control = mmio.rreg(r.int_control);
    if let Some(writes) = rearm_writes(n, int_control, connected) {
        for w in writes {
            mmio.wreg(w.reg, w.value);
        }
    }
}
