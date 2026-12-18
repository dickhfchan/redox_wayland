//! Hotplug and display interrupts (M1): HPD sense/ack/polarity, the
//! DISP_INTERRUPT_STATUS bits, and the IV source IDs, which must agree
//! with the ih module's classification.
use amdgpu_logic::display::hpd::{
    crtc_irq_ack, disp_int_status, hpd_ack_write, hpd_arm_writes, hpd_enable_write,
    hpd_int_enable_write, hpd_irq_pending, hpd_polarity_write, hpd_regs, hpd_sense, pflip_ack,
    pflip_src_id, status_reg_for, vblank_src_id, HpdRegs, HPD_SRC_ID,
};
use amdgpu_logic::ih::{classify, decode_iv, src, CrtcEvent, IrqSource};
use amdgpu_logic::RegWrite;

#[test]
fn hpd_register_blocks() {
    assert_eq!(
        hpd_regs(0),
        Some(HpdRegs {
            int_status: 0x1807,
            int_control: 0x1808,
            control: 0x1809
        })
    );
    assert_eq!(
        hpd_regs(5),
        Some(HpdRegs {
            int_status: 0x1816,
            int_control: 0x1817,
            control: 0x1818
        })
    );
    assert_eq!(hpd_regs(6), None);
}

#[test]
fn hpd_sense_ack_polarity_enable() {
    assert!(hpd_sense(0x0000_0002));
    assert!(!hpd_sense(0x0000_0011));
    assert_eq!(
        hpd_ack_write(1, 0x0001_0100),
        Some(RegWrite::new(0x180B, 0x0001_0101))
    );
    // Connected: interrupt on disconnect (polarity 0); else on connect.
    assert_eq!(
        hpd_polarity_write(2, 0x0001_0100, true),
        Some(RegWrite::new(0x180E, 0x0001_0000))
    );
    assert_eq!(
        hpd_polarity_write(2, 0x0001_0000, false),
        Some(RegWrite::new(0x180E, 0x0001_0100))
    );
    assert_eq!(
        hpd_enable_write(0, 0x0000_1234, true),
        Some(RegWrite::new(0x1809, 0x1000_1234))
    );
    assert_eq!(
        hpd_enable_write(0, 0x1000_1234, false),
        Some(RegWrite::new(0x1809, 0x0000_1234))
    );
    assert_eq!(
        hpd_int_enable_write(3, 0x100, true),
        Some(RegWrite::new(0x1811, 0x0001_0100))
    );
    assert_eq!(hpd_ack_write(6, 0), None);
}

#[test]
fn disp_interrupt_status_layout() {
    let regs: Vec<_> = (0..6).map(|n| disp_int_status(n).unwrap().reg).collect();
    assert_eq!(regs, vec![0x183D, 0x183E, 0x183F, 0x1840, 0x1853, 0x1854]);
    let s = disp_int_status(4).unwrap();
    assert_eq!((s.vblank, s.vline, s.hpd), (0x8, 0x4, 0x2_0000));
    assert!(disp_int_status(6).is_none());
}

#[test]
fn source_ids_agree_with_the_ih_module() {
    assert_eq!(HPD_SRC_ID, src::HPD);
    for c in 0..6u8 {
        let iv = decode_iv([vblank_src_id(c).unwrap(), 0, 0, 0]);
        assert_eq!(
            classify(&iv),
            IrqSource::Crtc {
                crtc: c,
                event: CrtcEvent::Vblank
            }
        );
        let iv = decode_iv([pflip_src_id(c).unwrap(), 0, 0, 0]);
        assert_eq!(classify(&iv), IrqSource::PageFlip { crtc: c });
        let iv = decode_iv([HPD_SRC_ID, u32::from(c), 0, 0]);
        assert_eq!(classify(&iv), IrqSource::Hotplug { hpd: c });
    }
    assert_eq!(vblank_src_id(6), None);
    assert_eq!(pflip_src_id(6), None);
}

#[test]
fn status_register_to_read_per_source() {
    let vbl = IrqSource::Crtc {
        crtc: 2,
        event: CrtcEvent::Vblank,
    };
    assert_eq!(status_reg_for(&vbl), Some(0x183F));
    assert_eq!(status_reg_for(&IrqSource::Hotplug { hpd: 5 }), Some(0x1854));
    assert_eq!(
        status_reg_for(&IrqSource::PageFlip { crtc: 1 }),
        Some(0x1A16 + 0x300)
    );
    assert_eq!(status_reg_for(&IrqSource::DmaTrap { instance: 0 }), None);
}

#[test]
fn acks_like_dce_v6_0_irq_handlers() {
    // dce_v6_0_crtc_irq: ack only when the status bit is set.
    assert_eq!(
        crtc_irq_ack(1, CrtcEvent::Vblank, 0x8),
        Some(RegWrite::new(0x1AEF + 0x300, 0x10))
    );
    assert_eq!(
        crtc_irq_ack(1, CrtcEvent::Vline, 0x4),
        Some(RegWrite::new(0x1AEE + 0x300, 0x10))
    );
    assert_eq!(crtc_irq_ack(1, CrtcEvent::Vblank, 0x4), None);
    assert_eq!(crtc_irq_ack(1, CrtcEvent::Other(7), 0xFF), None);
    assert_eq!(crtc_irq_ack(6, CrtcEvent::Vblank, 0x8), None);
    // dce_v6_0_hpd_irq
    assert!(hpd_irq_pending(3, 0x2_0000));
    assert!(!hpd_irq_pending(3, 0x8));
    assert!(!hpd_irq_pending(9, 0x2_0000));
    // dce_v6_0_pageflip_irq
    assert_eq!(pflip_ack(0, 0x1), Some(RegWrite::new(0x1A16, 0x100)));
    assert_eq!(pflip_ack(0, 0x0), None);
}

#[test]
fn arming_a_pin_like_dce_v6_0_hpd_init() {
    // pin 3 (HPD4), a monitor on it: enable the pin, arm for a
    // disconnect (polarity bit clear), ack what was latched, enable the
    // interrupt; other bits are kept
    let got = hpd_arm_writes(3, 0x0000_0FA0, 0x0000_0102, true).unwrap();
    assert_eq!(
        got,
        vec![
            RegWrite::new(0x1812, 0x1000_0FA0),
            RegWrite::new(0x1811, 0x0000_0002),
            RegWrite::new(0x1811, 0x0000_0003),
            RegWrite::new(0x1811, 0x0001_0002),
        ]
    );
    // nothing connected: arm for a connect; a latched ack bit is not kept
    let got = hpd_arm_writes(0, 0, 0x1, false).unwrap();
    assert_eq!(got.get(1), Some(&RegWrite::new(0x1808, 0x100)));
    assert_eq!(got.get(3), Some(&RegWrite::new(0x1808, 0x1_0100)));
    assert_eq!(hpd_arm_writes(6, 0, 0, true), None);
}
