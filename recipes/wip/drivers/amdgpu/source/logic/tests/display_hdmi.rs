//! The HDMI packets of a DIG: the AVI infoframe and the AFMT registers
//! that send it, against the values Linux's dce_v6_0.c writes.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::display::hdmi::{afmt_writes, avi_info_words, avi_infoframe, reg, AfmtReads};

#[test]
fn avi_infoframe_is_rgb_it_content() {
    let f = avi_infoframe();
    // type AVI, version 2, 13 payload bytes
    assert_eq!(f[..3], [0x82, 0x02, 0x0D]);
    // RGB with active format present; "same as picture"; VIC 0
    assert_eq!(f[4..9], [0x10, 0x08, 0, 0, 0]);
    assert!(f[9..].iter().all(|&b| b == 0));
    // every byte of the packet sums to zero
    assert_eq!(f.iter().fold(0u8, |a, &b| a.wrapping_add(b)), 0);
    assert_eq!(f[3], 0x57);
}

#[test]
fn avi_words_start_at_the_checksum() {
    // AFMT_AVI_INFO0..3: checksum first, the version in INFO3's top byte
    assert_eq!(
        avi_info_words(&avi_infoframe()),
        [0x0008_1057, 0, 0, 0x0200_0000]
    );
}

#[test]
fn afmt_writes_on_dig5() {
    let off = 0x2F00;
    let reads = AfmtReads {
        gc: 0x4,
        vbi: 0x0100,
        infoframe0: 0xC0,
        infoframe1: 0x3F3F,
    };
    let w: Vec<_> = afmt_writes(5, reads)
        .unwrap()
        .iter()
        .map(|w| (w.reg, w.value))
        .collect();
    assert_eq!(
        w,
        [
            // AV mute while the packets change
            (reg::HDMI_GC + off, 0x5),
            // null and general control packets, every frame
            (reg::HDMI_VBI_PACKET_CONTROL + off, 0x0131),
            (reg::AFMT_AVI_INFO0 + off, 0x0008_1057),
            (reg::AFMT_AVI_INFO0 + 1 + off, 0),
            (reg::AFMT_AVI_INFO0 + 2 + off, 0),
            (reg::AFMT_AVI_INFO0 + 3 + off, 0x0200_0000),
            (reg::HDMI_GC + off, 0x4),
            // AVI infoframe sent and repeated; audio infoframe bits kept
            (reg::HDMI_INFOFRAME_CONTROL0 + off, 0xC3),
            // both infoframes on line 2
            (reg::HDMI_INFOFRAME_CONTROL1 + off, 0x0202),
        ]
    );
    assert!(afmt_writes(6, reads).is_none());
}
