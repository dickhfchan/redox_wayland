//! The supplicant against a simulated authenticator (AP) that builds its
//! frames the way IEEE 802.11 12.7.6 describes, using the same primitives.
use super::*;

const AP: [u8; 6] = [0x78, 0x57, 0x73, 0xbf, 0x39, 0x1c];
const STA: [u8; 6] = [0xcc, 0xc7, 0x60, 0xf3, 0x57, 0xd2];
const RSN_IE: [u8; 22] = [
    48, 20, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 4, 1, 0, 0x00, 0x0f, 0xac, 2, 0, 0,
];
const GTK1: [u8; 16] = [0x61; 16];
const GTK2: [u8; 16] = [0x62; 16];

struct Ap {
    pmk: [u8; 32],
    anonce: [u8; 32],
    replay: u64,
    ptk: Option<Ptk>,
}

impl Ap {
    fn new() -> Self {
        Self { pmk: crypto::pmk("correct horse battery", b"TestNet"), anonce: [0xa1; 32], replay: 1, ptk: None }
    }

    fn signed(&self, mut out: KeyFrameOut) -> Vec<u8> {
        out.info |= info::VER_HMAC_SHA1_AES;
        let mut bytes = eapol::build(&out);
        if out.info & info::MIC != 0 {
            let m = crypto::mic(&self.ptk.as_ref().unwrap().kck, &bytes);
            eapol::set_mic(&mut bytes, &m);
        }
        bytes
    }

    fn msg1(&mut self) -> Vec<u8> {
        self.replay += 1;
        self.signed(KeyFrameOut {
            info: info::PAIRWISE | info::ACK,
            key_len: 16,
            replay: self.replay,
            nonce: self.anonce,
            ..Default::default()
        })
    }

    /// Checks message 2 as an AP does, and derives the PTK from its SNonce
    fn take_msg2(&mut self, frame: &[u8]) {
        let f = eapol::parse(frame).unwrap();
        assert_eq!(f.info, info::VER_HMAC_SHA1_AES | info::PAIRWISE | info::MIC);
        // hostapd accepts the counter of any message 1 it sent this handshake
        assert!(f.replay <= self.replay);
        assert_eq!(f.key_len, 0);
        assert_eq!(f.data, &RSN_IE[..], "message 2 must repeat the association RSN IE");
        let ptk = crypto::ptk(&self.pmk, &AP, &STA, &self.anonce, &f.nonce);
        assert!(crypto::mic_ok(&ptk.kck, &eapol::zero_mic(frame), &f.mic), "message 2 MIC");
        self.ptk = Some(ptk);
    }

    fn gtk_data(gtk: &[u8], index: u8, with_ie: bool) -> Vec<u8> {
        let mut d = if with_ie { RSN_IE.to_vec() } else { Vec::new() };
        d.extend_from_slice(&[0xdd, 6 + gtk.len() as u8, 0x00, 0x0f, 0xac, 1, index, 0]);
        d.extend_from_slice(gtk);
        d.extend_from_slice(&[0xdd, 0]); // pad to a multiple of 8
        while d.len() % 8 != 0 {
            d.push(0);
        }
        d
    }

    fn encrypted(&mut self, info_bits: u16, nonce: [u8; 32], plain: &[u8]) -> Vec<u8> {
        self.replay += 1;
        let kek = self.ptk.as_ref().unwrap().kek;
        self.signed(KeyFrameOut {
            info: info_bits | info::ACK | info::MIC | info::SECURE | info::ENCRYPTED,
            key_len: if info_bits & info::PAIRWISE != 0 { 16 } else { 0 },
            replay: self.replay,
            nonce,
            rsc: [9, 8, 7, 6, 5, 4, 0, 0],
            data: crypto::aes_wrap(&kek, plain).unwrap(),
        })
    }

    fn msg3(&mut self) -> Vec<u8> {
        self.msg3_with(&GTK1)
    }

    fn msg3_with(&mut self, gtk: &[u8]) -> Vec<u8> {
        let plain = Self::gtk_data(gtk, 1, true);
        self.encrypted(info::PAIRWISE | info::INSTALL, self.anonce, &plain)
    }

    fn group1(&mut self, gtk: &[u8], index: u8) -> Vec<u8> {
        let plain = Self::gtk_data(gtk, index, false);
        self.encrypted(0, [0; 32], &plain)
    }

    fn check_signed_reply(&self, frame: &[u8], expect_info: u16) {
        let f = eapol::parse(frame).unwrap();
        assert_eq!(f.info, info::VER_HMAC_SHA1_AES | expect_info);
        assert_eq!(f.replay, self.replay);
        assert_eq!(f.nonce, [0; 32]);
        assert!(f.data.is_empty());
        assert!(crypto::mic_ok(&self.ptk.as_ref().unwrap().kck, &eapol::zero_mic(frame), &f.mic));
    }
}

fn supplicant() -> Supplicant {
    Supplicant::new(crypto::pmk("correct horse battery", b"TestNet"), STA, AP, RSN_IE.to_vec())
}

/// Message 1 to the supplicant, its message 2 checked by the AP
fn messages_1_and_2(s: &mut Supplicant, ap: &mut Ap) {
    let m1 = ap.msg1();
    let m2 = reply(s.handle(&m1, [0x5a; 32]).unwrap());
    ap.take_msg2(&m2);
}

fn reply(a: Action) -> Vec<u8> {
    match a {
        Action::Reply(f) => f,
        other => panic!("expected a reply only, got {other:?}"),
    }
}

/// Runs messages 1..4; returns the supplicant keyed and the AP
fn keyed() -> (Supplicant, Ap) {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    let m2 = reply(s.handle(&ap.msg1(), [0x5a; 32]).unwrap());
    ap.take_msg2(&m2);
    let m3 = ap.msg3();
    match s.handle(&m3, [0x5b; 32]).unwrap() {
        Action::ReplyAndInstall { frame, keys } => {
            ap.check_signed_reply(&frame, info::PAIRWISE | info::MIC | info::SECURE);
            assert_eq!(keys.pairwise, Some(ap.ptk.as_ref().unwrap().tk));
            let g = keys.group.unwrap();
            assert_eq!((g.index, g.key.as_slice(), g.rsc), (1, &GTK1[..], [9, 8, 7, 6, 5, 4]));
            assert_eq!(g.cipher, GroupCipher::Ccmp);
        }
        other => panic!("message 3 should install keys, got {other:?}"),
    }
    assert!(s.is_keyed());
    (s, ap)
}

#[test]
fn four_way_handshake_installs_ptk_and_gtk() {
    keyed();
}

#[test]
fn message_2_uses_the_fresh_nonce_as_snonce() {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    let m2 = reply(s.handle(&ap.msg1(), [0x5a; 32]).unwrap());
    assert_eq!(eapol::parse(&m2).unwrap().nonce, [0x5a; 32]);
    assert!(!s.is_keyed());
}

#[test]
fn message_3_with_a_bad_mic_is_rejected() {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    messages_1_and_2(&mut s, &mut ap);
    let mut m3 = ap.msg3();
    m3[eapol::MIC_OFFSET] ^= 1;
    assert_eq!(s.handle(&m3, [0; 32]), Err(HandshakeError::BadMic));
    assert!(!s.is_keyed());
}

#[test]
fn message_3_from_a_wrong_passphrase_fails_the_mic() {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    ap.pmk = crypto::pmk("another passphrase", b"TestNet");
    let m1 = ap.msg1();
    let m2 = reply(s.handle(&m1, [0x5a; 32]).unwrap());
    // The AP derives its PTK from its own PMK: compute it without take_msg2's MIC check
    let sn = eapol::parse(&m2).unwrap().nonce;
    ap.ptk = Some(crypto::ptk(&ap.pmk, &AP, &STA, &ap.anonce, &sn));
    assert_eq!(s.handle(&ap.msg3(), [0; 32]), Err(HandshakeError::BadMic));
}

#[test]
fn message_3_before_message_1_is_unexpected() {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    ap.ptk = Some(crypto::ptk(&ap.pmk, &AP, &STA, &ap.anonce, &[0; 32]));
    assert!(matches!(s.handle(&ap.msg3(), [0; 32]), Err(HandshakeError::Unexpected(_))));
}

#[test]
fn message_3_with_another_anonce_is_unexpected() {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    messages_1_and_2(&mut s, &mut ap);
    ap.anonce = [0xa2; 32];
    assert!(matches!(s.handle(&ap.msg3(), [0; 32]), Err(HandshakeError::Unexpected(_))));
}

#[test]
fn replayed_message_3_is_rejected() {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    messages_1_and_2(&mut s, &mut ap);
    let m3 = ap.msg3();
    s.handle(&m3, [0; 32]).unwrap();
    assert_eq!(s.handle(&m3, [0; 32]), Err(HandshakeError::Replayed));
}

#[test]
fn retransmitted_message_3_is_answered_without_reinstalling() {
    let (mut s, mut ap) = keyed();
    let again = ap.msg3(); // same ANonce, higher replay counter: message 4 was lost
    let frame = reply(s.handle(&again, [0; 32]).unwrap());
    ap.check_signed_reply(&frame, info::PAIRWISE | info::MIC | info::SECURE);
    assert!(s.is_keyed());
}

#[test]
fn group_rekey_installs_the_new_gtk() {
    let (mut s, mut ap) = keyed();
    match s.handle(&ap.group1(&GTK2, 2), [0; 32]).unwrap() {
        Action::ReplyAndInstall { frame, keys } => {
            ap.check_signed_reply(&frame, info::MIC | info::SECURE);
            assert_eq!(keys.pairwise, None);
            let g = keys.group.unwrap();
            assert_eq!((g.index, g.key.as_slice()), (2, &GTK2[..]));
        }
        other => panic!("group message 1 should install the GTK, got {other:?}"),
    }
}

#[test]
fn repeated_group_key_is_answered_without_reinstalling() {
    let (mut s, mut ap) = keyed();
    let frame = reply(s.handle(&ap.group1(&GTK1, 1), [0; 32]).unwrap());
    ap.check_signed_reply(&frame, info::MIC | info::SECURE);
}

#[test]
fn group_message_before_the_ptk_is_unexpected() {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    ap.ptk = Some(crypto::ptk(&ap.pmk, &AP, &STA, &ap.anonce, &[0; 32]));
    assert!(matches!(s.handle(&ap.group1(&GTK2, 2), [0; 32]), Err(HandshakeError::Unexpected(_))));
}

#[test]
fn new_message_1_after_keying_starts_a_rekey() {
    let (mut s, mut ap) = keyed();
    ap.anonce = [0xa3; 32];
    let m2 = reply(s.handle(&ap.msg1(), [0x5c; 32]).unwrap());
    ap.take_msg2(&m2);
    assert!(matches!(s.handle(&ap.msg3(), [0; 32]).unwrap(), Action::ReplyAndInstall { .. }));
}

#[test]
fn replayed_old_messages_1_and_3_never_reinstall_keys() {
    // Message 1 is not authenticated and may restart the handshake, but the
    // fresh SNonce makes a replayed message 3 fail its MIC
    let (mut s, mut ap) = (supplicant(), Ap::new());
    let m1 = ap.msg1();
    ap.take_msg2(&reply(s.handle(&m1, [0x5a; 32]).unwrap()));
    let m3 = ap.msg3();
    s.handle(&m3, [0; 32]).unwrap();
    reply(s.handle(&m1, [0x99; 32]).unwrap());
    // At most answered (as a lost message 4); never installed again
    assert!(!matches!(s.handle(&m3, [0; 32]), Ok(Action::ReplyAndInstall { .. })));
    assert!(s.is_keyed()); // the installed keys stay in use
}

#[test]
fn message_1_of_a_new_association_restarts_the_replay_window() {
    // The AP starts its counter again after reassociating
    let (mut s, mut ap) = keyed();
    ap.replay = 0;
    ap.anonce = [0xa4; 32];
    messages_1_and_2(&mut s, &mut ap);
    assert!(matches!(s.handle(&ap.msg3(), [0; 32]).unwrap(), Action::ReplyAndInstall { .. }));
}

#[test]
fn encrypted_data_that_does_not_unwrap_is_rejected() {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    messages_1_and_2(&mut s, &mut ap);
    let mut m3 = ap.msg3();
    m3[eapol::KEY_FRAME_HEADER + 3] ^= 0xff; // corrupt the wrapped data, then re-sign
    let m = crypto::mic(&ap.ptk.as_ref().unwrap().kck, &eapol::zero_mic(&m3));
    eapol::set_mic(&mut m3, &m);
    assert_eq!(s.handle(&m3, [0; 32]), Err(HandshakeError::BadKeyData));
}

#[test]
fn tkip_descriptor_version_is_unsupported() {
    let mut s = supplicant();
    let mut m1 = Ap::new().msg1();
    m1[6] = (m1[6] & !0x07) | 1; // descriptor version 1: HMAC-MD5/RC4 (TKIP)
    assert!(matches!(s.handle(&m1, [0; 32]), Err(HandshakeError::Unsupported(_))));
}

#[test]
fn garbage_is_a_frame_error() {
    assert_eq!(supplicant().handle(&[1, 3, 0, 5, 2], [0; 32]), Err(HandshakeError::Frame(EapolError::TooShort)));
}

#[test]
fn request_frames_from_the_ap_are_unexpected() {
    let mut s = supplicant();
    let mut m1 = Ap::new().msg1();
    m1[5] |= (info::REQUEST >> 8) as u8;
    assert!(matches!(s.handle(&m1, [0; 32]), Err(HandshakeError::Unexpected(_))));
}

#[test]
fn ethernet_padding_after_message_3_is_not_covered_by_the_mic() {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    messages_1_and_2(&mut s, &mut ap);
    let mut m3 = ap.msg3();
    m3.extend_from_slice(&[0; 7]);
    assert!(matches!(s.handle(&m3, [0; 32]).unwrap(), Action::ReplyAndInstall { .. }));
}

#[test]
fn retransmitted_message_1_keeps_the_snonce() {
    // hostapd may already hold our first message 2: its SNonce must stay valid
    let (mut s, mut ap) = (supplicant(), Ap::new());
    let first = reply(s.handle(&ap.msg1(), [0x5a; 32]).unwrap());
    let again = reply(s.handle(&ap.msg1(), [0x77; 32]).unwrap()); // same ANonce, new replay
    assert_eq!(eapol::parse(&again).unwrap().nonce, [0x5a; 32]);
    ap.take_msg2(&first);
    assert!(matches!(s.handle(&ap.msg3(), [0; 32]).unwrap(), Action::ReplyAndInstall { .. }));
}

#[test]
fn ptk_rekey_does_not_reinstall_an_unchanged_gtk() {
    let (mut s, mut ap) = keyed();
    ap.anonce = [0xa3; 32];
    messages_1_and_2(&mut s, &mut ap);
    match s.handle(&ap.msg3(), [0; 32]).unwrap() {
        Action::ReplyAndInstall { keys, .. } => {
            assert!(keys.pairwise.is_some());
            assert_eq!(keys.group, None, "same GTK: its replay counter must not be reset");
        }
        other => panic!("rekey should install the new PTK, got {other:?}"),
    }
}

#[test]
fn group_key_index_0_is_rejected() {
    let (mut s, mut ap) = keyed();
    assert_eq!(s.handle(&ap.group1(&GTK2, 0), [0; 32]), Err(HandshakeError::BadKeyData));
}

#[test]
fn tkip_group_key_of_a_mixed_mode_network_is_accepted() {
    // WPA/WPA2 mixed mode: CCMP pairwise, TKIP group (32-byte GTK)
    let (mut s, mut ap) = (supplicant(), Ap::new());
    messages_1_and_2(&mut s, &mut ap);
    match s.handle(&ap.msg3_with(&[0x33; 32]), [0; 32]).unwrap() {
        Action::ReplyAndInstall { keys, .. } => {
            let g = keys.group.unwrap();
            assert_eq!((g.cipher, g.key.len()), (GroupCipher::Tkip, 32));
        }
        other => panic!("message 3 should install keys, got {other:?}"),
    }
}

#[test]
fn group_keys_of_other_lengths_are_unsupported() {
    let (mut s, mut ap) = (supplicant(), Ap::new());
    messages_1_and_2(&mut s, &mut ap);
    assert!(matches!(s.handle(&ap.msg3_with(&[0x33; 24]), [0; 32]), Err(HandshakeError::Unsupported(_))));
}
