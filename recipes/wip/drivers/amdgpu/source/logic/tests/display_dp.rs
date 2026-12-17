//! DisplayPort (M1a): AUX request encoding, the ATOM AUX parameter block,
//! receiver caps, link status and link configuration.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::display::dp::atom_aux::{aux_args, aux_result, sink_type_args, HPD_NONE};
use amdgpu_logic::display::dp::aux::{encode, request, AuxError, AuxMsg};
use amdgpu_logic::display::dp::dpcd::{
    adjust_train, bw_code_to_khz, khz_to_bw_code, link_config, LinkConfig, LinkStatus, ReceiverCaps,
};

fn msg(request: u8, address: u32, size: usize) -> AuxMsg {
    AuxMsg {
        request,
        address,
        size,
    }
}

#[test]
fn native_read_header() {
    // DPCD 0x00000, 15 bytes: header length 4 in the high nibble of byte 3
    let v = encode(&msg(request::NATIVE_READ, 0x0, 15), &[]).unwrap();
    assert_eq!(v, [0x00, 0x00, 0x90, 0x4E]);
    let v = encode(&msg(request::NATIVE_READ, 0x6_0203, 1), &[]).unwrap();
    assert_eq!(v, [0x03, 0x02, 0x96, 0x40]);
}

#[test]
fn native_write_header_and_payload() {
    let v = encode(&msg(request::NATIVE_WRITE, 0x103, 2), &[0x0A, 0x0B]).unwrap();
    assert_eq!(v, [0x03, 0x01, 0x80, 0x61, 0x0A, 0x0B]);
    // 12+ bytes: the length nibble wraps like the C's u8 store
    let data = [0u8; 12];
    let v = encode(&msg(request::NATIVE_WRITE, 0, 12), &data).unwrap();
    assert_eq!(v[3], 0x0B);
    assert_eq!(v.len(), 16);
}

#[test]
fn bare_address_i2c() {
    let mot = request::I2C_READ | request::I2C_MOT;
    let v = encode(&msg(mot, 0x50, 0), &[]).unwrap();
    assert_eq!(v, [0x50, 0x00, 0x50, 0x30]);
    let v = encode(&msg(request::I2C_WRITE, 0x50, 0), &[]).unwrap();
    assert_eq!(v, [0x50, 0x00, 0x00, 0x30]);
    assert!(msg(mot, 0x50, 0).is_i2c());
    assert!(!msg(mot, 0x50, 0).is_write());
    assert!(msg(request::I2C_WRITE | request::I2C_MOT, 0x50, 1).is_write());
    assert!(!msg(request::NATIVE_READ, 0, 1).is_i2c());
}

#[test]
fn bad_requests() {
    assert_eq!(
        encode(&msg(request::NATIVE_READ, 0, 17), &[]),
        Err(AuxError::BadRequest)
    );
    assert_eq!(
        encode(&msg(request::NATIVE_WRITE, 0, 2), &[1]),
        Err(AuxError::BadRequest)
    );
    assert_eq!(
        encode(&msg(request::NATIVE_READ, 0x10_0000, 1), &[]),
        Err(AuxError::BadRequest)
    );
    assert_eq!(encode(&msg(0x2, 0x50, 0), &[]), Err(AuxError::BadRequest));
    assert_eq!(encode(&msg(0xC, 0, 0), &[]), Err(AuxError::BadRequest));
}

#[test]
fn atom_parameter_block() {
    assert_eq!(aux_args(0x93, 2, 0), [4, 0, 20, 0, 0x93, 0, 0, 2]);
    assert_eq!(aux_args(0x90, HPD_NONE, 250)[5], 25);
    assert_eq!(sink_type_args(0x94), [0, 0, 0x94, 1, 0, 0, 0, 0]);
}

#[test]
fn atom_reply_status() {
    let mut a = aux_args(0x90, 0, 0);
    a[5] = 1;
    assert_eq!(aux_result(&a), Err(AuxError::Timeout));
    a[5] = 2;
    assert_eq!(aux_result(&a), Err(AuxError::Flags));
    a[5] = 3;
    assert_eq!(aux_result(&a), Err(AuxError::Hardware));
    a[5] = 0x00;
    a[6] = 15;
    assert_eq!(aux_result(&a), Ok((0, 15)));
    // the ack is the high nibble: 0x20 = native DEFER
    a[5] = 0x20;
    assert_eq!(aux_result(&a), Ok((2, 15)));
    a[5] = 0x80;
    assert_eq!(aux_result(&a), Ok((8, 15)));
}

const DP12: [u8; 15] = [
    0x12, 0x14, 0xC4, 0x01, 0x01, 0x00, 0x01, 0x80, 0x02, 0, 0, 0, 0, 0x01, 0x00,
];

#[test]
fn receiver_caps_fields() {
    let c = ReceiverCaps::new(DP12);
    assert!(c.present());
    assert_eq!(c.rev(), 0x12);
    assert_eq!(c.max_bw_code(), 0x14);
    assert_eq!(c.max_link_rate_khz(), 540_000);
    assert_eq!(c.max_lanes(), 4);
    assert!(c.enhanced_frame() && c.tps3() && c.downspread() && c.oui_support());
    assert_eq!((c.cr_delay_us(), c.eq_delay_us()), (100, 400));

    let mut raw = [0u8; 15];
    raw[0] = 0x11;
    raw[1] = 0x0A;
    raw[2] = 0x02;
    raw[14] = 2;
    let c = ReceiverCaps::new(raw);
    assert!(!c.enhanced_frame() && !c.tps3() && !c.downspread() && !c.oui_support());
    assert_eq!((c.max_link_rate_khz(), c.max_lanes()), (270_000, 2));
    assert_eq!((c.cr_delay_us(), c.eq_delay_us()), (8000, 8000));
    // DPCD 1.4: clock recovery always waits 100 us
    raw[0] = 0x14;
    assert_eq!(ReceiverCaps::new(raw).cr_delay_us(), 100);
    assert!(!ReceiverCaps::new([0; 15]).present());
}

#[test]
fn bw_codes() {
    assert_eq!(bw_code_to_khz(0x06), 162_000);
    assert_eq!(bw_code_to_khz(0x0A), 270_000);
    assert_eq!(khz_to_bw_code(540_000), 0x14);
    assert_eq!(khz_to_bw_code(u32::MAX), 0xFF);
}

#[test]
fn link_config_picks_slowest_then_fewest() {
    let c = ReceiverCaps::new(DP12);
    let cfg = |rate_khz, lanes| Some(LinkConfig { lanes, rate_khz });
    // 1080p60 (148.5 MHz, 24 bpp): 3564 Mb/s; RBR x4 carries 5184 Mb/s
    assert_eq!(link_config(&c, 148_500, 8), cfg(162_000, 4));
    // 640x480: one RBR lane
    assert_eq!(link_config(&c, 25_175, 8), cfg(162_000, 1));
    // 1440p60 RB (241.5 MHz): HBR x4
    assert_eq!(link_config(&c, 241_500, 8), cfg(270_000, 4));
    // 4K60 (533.25 MHz): HBR2 x4
    assert_eq!(link_config(&c, 533_250, 8), cfg(540_000, 4));
    // bpc 0 counts as 8; 10 bpc still fits RBR x4, 12 bpc does not
    assert_eq!(link_config(&c, 148_500, 0), cfg(162_000, 4));
    assert_eq!(link_config(&c, 148_500, 10), cfg(162_000, 4));
    assert_eq!(link_config(&c, 148_500, 12), cfg(270_000, 4));
    // too fast for the sink
    assert_eq!(link_config(&c, 800_000, 8), None);
    let mut raw = DP12;
    raw[1] = 0x0A;
    raw[2] = 0x02;
    assert_eq!(link_config(&ReceiverCaps::new(raw), 241_500, 8), None);
    assert_eq!(link_config(&ReceiverCaps::new([0; 15]), 25_175, 8), None);
}

#[test]
fn link_status_cr_eq() {
    // lanes 0,1 CR+EQ+lock, lane 2 CR only, aligned
    let s = LinkStatus::new([0x77, 0x01, 0x01, 0, 0, 0]);
    assert!(s.cr_ok(1) && s.cr_ok(2) && s.cr_ok(3));
    assert!(!s.cr_ok(4));
    assert!(s.eq_ok(2));
    assert!(!s.eq_ok(4));
    // not aligned
    let s = LinkStatus::new([0x77, 0x77, 0x00, 0, 0, 0]);
    assert!(s.cr_ok(4) && !s.eq_ok(4));
    let s = LinkStatus::new([0x77, 0x77, 0x01, 0, 0, 0]);
    assert!(s.eq_ok(4));
}

#[test]
fn adjust_requests() {
    // lane0: swing 1 pre 0; lane1: swing 2 pre 1; lane2: swing 0 pre 3
    let s = LinkStatus::new([0, 0, 0, 0, 0x01 | 0x06 << 4, 0x0C]);
    assert_eq!((s.adjust_voltage(0), s.adjust_pre_emphasis(0)), (1, 0));
    assert_eq!((s.adjust_voltage(1), s.adjust_pre_emphasis(1)), (2, 1 << 3));
    assert_eq!((s.adjust_voltage(2), s.adjust_pre_emphasis(2)), (0, 3 << 3));
    // max over the active lanes, same for all four
    assert_eq!(adjust_train(&s, 2), [2 | 1 << 3; 4]);
    // pre-emphasis 3 is the maximum
    assert_eq!(adjust_train(&s, 4), [2 | 3 << 3 | 0x20; 4]);
    let s = LinkStatus::new([0, 0, 0, 0, 0x03, 0]);
    assert_eq!(adjust_train(&s, 1), [3 | 0x04; 4]);
}
