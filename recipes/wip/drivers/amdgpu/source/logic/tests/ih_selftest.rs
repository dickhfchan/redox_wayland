//! M3 hardware self-test plan: fire an HPD interrupt without a display,
//! stop it, restore the pin; find its IV; shut the IH ring down.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::display::regs::{hpd as h, DC_HPD1_CONTROL, DC_HPD1_INT_CONTROL};
use amdgpu_logic::ih::selftest::{
    find_hotplug, fire_writes, polarity_attempts, rearm_writes, restore_writes, HpdPin,
};
use amdgpu_logic::ih::{disable_writes, regs, IrqSource, IvEntry};
use amdgpu_logic::RegWrite;

const PIN1: u32 = 3; // HPD_OFFSETS[1]

fn pin(sense: bool) -> HpdPin {
    HpdPin {
        control: 0x0000_09C4,
        int_control: 0x0000_0000,
        int_status: if sense { h::INT_STATUS_SENSE } else { 0 },
    }
}

#[test]
fn first_tries_the_polarity_that_matches_the_sense() {
    assert_eq!(polarity_attempts(&pin(false)), [false, true]);
    assert_eq!(polarity_attempts(&pin(true)), [true, false]);
}

#[test]
fn fire_enables_the_pin_acks_then_arms() {
    let w = fire_writes(1, &pin(false), false).unwrap();
    assert_eq!(
        w,
        vec![
            RegWrite::new(DC_HPD1_CONTROL + PIN1, 0x09C4 | h::EN),
            RegWrite::new(DC_HPD1_INT_CONTROL + PIN1, h::INT_ACK),
            RegWrite::new(DC_HPD1_INT_CONTROL + PIN1, h::INT_EN),
        ]
    );
    let w = fire_writes(0, &pin(false), true).unwrap();
    assert_eq!(
        w[2],
        RegWrite::new(DC_HPD1_INT_CONTROL, h::INT_EN | h::INT_POLARITY)
    );
}

#[test]
fn rearm_arms_for_the_next_change_then_acks() {
    // Disconnected: Linux waits for a connect (POLARITY set)
    let w = rearm_writes(0, h::INT_EN, false).unwrap();
    assert_eq!(
        w,
        [
            RegWrite::new(DC_HPD1_INT_CONTROL, h::INT_EN | h::INT_POLARITY),
            RegWrite::new(
                DC_HPD1_INT_CONTROL,
                h::INT_EN | h::INT_POLARITY | h::INT_ACK
            ),
        ]
    );
    let w = rearm_writes(0, h::INT_EN | h::INT_POLARITY | h::INT_ACK, true).unwrap();
    assert_eq!(
        w,
        [
            RegWrite::new(DC_HPD1_INT_CONTROL, h::INT_EN),
            RegWrite::new(DC_HPD1_INT_CONTROL, h::INT_EN | h::INT_ACK),
        ]
    );
}

#[test]
fn restore_puts_back_the_interrupt_control_then_the_pin() {
    let orig = HpdPin {
        control: 0x09C4,
        int_control: h::INT_POLARITY | h::INT_ACK,
        int_status: 0,
    };
    assert_eq!(
        restore_writes(2, &orig).unwrap(),
        [
            RegWrite::new(DC_HPD1_INT_CONTROL + 6, h::INT_POLARITY),
            RegWrite::new(DC_HPD1_CONTROL + 6, 0x09C4),
        ]
    );
}

#[test]
fn pins_past_the_sixth_are_rejected() {
    assert!(fire_writes(6, &pin(false), false).is_none());
    assert!(rearm_writes(6, 0, false).is_none());
    assert!(restore_writes(6, &pin(false)).is_none());
}

fn iv(src_id: u32, src_data: u32) -> IvEntry {
    IvEntry {
        client_id: 0,
        src_id,
        src_data,
        ring_id: 0,
        vmid: 0,
        pasid: 0,
    }
}

#[test]
fn finds_the_pins_hotplug_and_lists_the_rest() {
    let entries = [iv(42, 1), iv(42, 0), iv(1, 0), iv(42, 0), iv(999, 7)];
    let f = find_hotplug(&entries, 0);
    assert_eq!(f.hits, 2);
    assert_eq!(
        f.others,
        vec![
            IrqSource::Hotplug { hpd: 1 },
            IrqSource::Crtc {
                crtc: 0,
                event: amdgpu_logic::ih::CrtcEvent::Vblank
            },
            IrqSource::Unknown {
                src_id: 999,
                data: 7
            },
        ]
    );
    assert_eq!(find_hotplug(&[], 0).hits, 0);
}

#[test]
fn disable_clears_the_ring_and_interrupt_enables_then_the_pointers() {
    let rb_cntl = 0x8001_0119; // enabled, overflow clear, writeback, 64 KiB
    let ih_cntl = 0x0108_0011; // credits, RPTR_REARM, ENABLE_INTR
    assert_eq!(
        disable_writes(rb_cntl, ih_cntl),
        [
            RegWrite::new(regs::IH_RB_CNTL, rb_cntl & !1),
            RegWrite::new(regs::IH_CNTL, ih_cntl & !1),
            RegWrite::new(regs::IH_RB_RPTR, 0),
            RegWrite::new(regs::IH_RB_WPTR, 0),
        ]
    );
}
