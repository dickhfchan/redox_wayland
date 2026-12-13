//! EAPOL-Key frames (IEEE 802.11-2020 12.7.2) with the RSN key descriptor,
//! their Ethernet framing, and the elements found in their key data (GTK
//! KDE) and in association IEs (RSN element). Every frame comes from the
//! air: nothing here trusts a length field without checking it.

pub const ETHERTYPE_EAPOL: u16 = 0x888e;
const ETH_HEADER: usize = 14;

/// EAPOL header (4) + RSN key descriptor up to the key data (95)
pub const KEY_FRAME_HEADER: usize = 99;
const EAPOL_TYPE_KEY: u8 = 3;
const DESC_TYPE_RSN: u8 = 2;
/// The version sent in our frames (802.1X-2001, as wpa_supplicant's default)
const EAPOL_VERSION: u8 = 1;
pub const MIC_OFFSET: usize = 81;

/// Key Information bits
pub mod info {
    pub const VERSION_MASK: u16 = 0x0007;
    /// HMAC-SHA1-128 MIC, AES key wrap: WPA2 with CCMP
    pub const VER_HMAC_SHA1_AES: u16 = 2;
    pub const PAIRWISE: u16 = 1 << 3;
    pub const INSTALL: u16 = 1 << 6;
    pub const ACK: u16 = 1 << 7;
    pub const MIC: u16 = 1 << 8;
    pub const SECURE: u16 = 1 << 9;
    pub const ERROR: u16 = 1 << 10;
    pub const REQUEST: u16 = 1 << 11;
    pub const ENCRYPTED: u16 = 1 << 12;
}

#[derive(Debug, PartialEq, Eq)]
pub enum EapolError {
    TooShort,
    NotKeyFrame,
    NotRsnDescriptor,
    BadLength,
}

/// A received EAPOL-Key frame; `data` borrows the frame's key data
#[derive(Debug)]
pub struct KeyFrame<'a> {
    pub info: u16,
    pub key_len: u16,
    pub replay: u64,
    pub nonce: [u8; 32],
    pub rsc: [u8; 8],
    pub mic: [u8; 16],
    pub data: &'a [u8],
    /// Length of the EAPOL PDU (what the MIC covers), padding excluded
    pub pdu_len: usize,
}

/// An EAPOL-Key frame to send; build() leaves the MIC zero
#[derive(Debug, Default)]
pub struct KeyFrameOut {
    pub info: u16,
    pub key_len: u16,
    pub replay: u64,
    pub nonce: [u8; 32],
    pub rsc: [u8; 8],
    pub data: Vec<u8>,
}

/// Parses an EAPOL PDU (what follows the Ethernet header). Bytes past the
/// EAPOL length (Ethernet padding) are ignored.
pub fn parse(eapol: &[u8]) -> Result<KeyFrame<'_>, EapolError> {
    if eapol.len() < KEY_FRAME_HEADER {
        return Err(EapolError::TooShort);
    }
    if eapol[1] != EAPOL_TYPE_KEY {
        return Err(EapolError::NotKeyFrame);
    }
    let body = be16(&eapol[2..4]) as usize;
    if body < KEY_FRAME_HEADER - 4 || 4 + body > eapol.len() {
        return Err(EapolError::BadLength);
    }
    if eapol[4] != DESC_TYPE_RSN {
        return Err(EapolError::NotRsnDescriptor);
    }
    let data_len = be16(&eapol[97..99]) as usize;
    if KEY_FRAME_HEADER + data_len > 4 + body {
        return Err(EapolError::BadLength);
    }
    Ok(KeyFrame {
        info: be16(&eapol[5..7]),
        key_len: be16(&eapol[7..9]),
        replay: u64::from_be_bytes(eapol[9..17].try_into().expect("8 bytes")),
        nonce: eapol[17..49].try_into().expect("32 bytes"),
        rsc: eapol[65..73].try_into().expect("8 bytes"),
        mic: eapol[MIC_OFFSET..MIC_OFFSET + 16].try_into().expect("16 bytes"),
        data: &eapol[KEY_FRAME_HEADER..KEY_FRAME_HEADER + data_len],
        pdu_len: 4 + body,
    })
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

/// The EAPOL PDU for `f`, MIC field zero
pub fn build(f: &KeyFrameOut) -> Vec<u8> {
    let body = (KEY_FRAME_HEADER - 4 + f.data.len()) as u16;
    let mut out = Vec::with_capacity(KEY_FRAME_HEADER + f.data.len());
    out.extend_from_slice(&[EAPOL_VERSION, EAPOL_TYPE_KEY]);
    out.extend_from_slice(&body.to_be_bytes());
    out.push(DESC_TYPE_RSN);
    out.extend_from_slice(&f.info.to_be_bytes());
    out.extend_from_slice(&f.key_len.to_be_bytes());
    out.extend_from_slice(&f.replay.to_be_bytes());
    out.extend_from_slice(&f.nonce);
    out.extend_from_slice(&[0; 16]); // key IV: unused with AES key wrap
    out.extend_from_slice(&f.rsc);
    out.extend_from_slice(&[0; 8]); // reserved
    out.extend_from_slice(&[0; 16]); // MIC, filled in by set_mic
    out.extend_from_slice(&(f.data.len() as u16).to_be_bytes());
    out.extend_from_slice(&f.data);
    out
}

/// Writes `mic` into a built frame
pub fn set_mic(eapol: &mut [u8], mic: &[u8; 16]) {
    eapol[MIC_OFFSET..MIC_OFFSET + 16].copy_from_slice(mic);
}

/// A copy of the frame with its MIC field zeroed: what the MIC covers
pub fn zero_mic(eapol: &[u8]) -> Vec<u8> {
    let mut copy = eapol.to_vec();
    if copy.len() >= MIC_OFFSET + 16 {
        copy[MIC_OFFSET..MIC_OFFSET + 16].fill(0);
    }
    copy
}

/// An Ethernet II frame carrying an EAPOL PDU
pub fn ethernet(dst: &[u8; 6], src: &[u8; 6], eapol: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ETH_HEADER + eapol.len());
    out.extend_from_slice(dst);
    out.extend_from_slice(src);
    out.extend_from_slice(&ETHERTYPE_EAPOL.to_be_bytes());
    out.extend_from_slice(eapol);
    out
}

/// If `frame` is an Ethernet II EAPOL frame: its source address and PDU
pub fn from_ethernet(frame: &[u8]) -> Option<([u8; 6], &[u8])> {
    if frame.len() < ETH_HEADER || be16(&frame[12..14]) != ETHERTYPE_EAPOL {
        return None;
    }
    Some((frame[6..12].try_into().expect("6 bytes"), &frame[ETH_HEADER..]))
}

/// A group key from a GTK KDE
#[derive(Clone, PartialEq, Eq)]
pub struct Gtk {
    pub index: u8,
    pub key: Vec<u8>,
}

impl std::fmt::Debug for Gtk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Gtk {{ index: {}, len: {} }}", self.index, self.key.len())
    }
}

/// The GTK KDE (dd len 00-0f-ac 01 keyid rsvd GTK) in decrypted key data
pub fn find_gtk(key_data: &[u8]) -> Option<Gtk> {
    const GTK_KDE: [u8; 4] = [0x00, 0x0f, 0xac, 1];
    elements(key_data)
        .filter(|(id, body)| *id == 0xdd && body.len() > 6 && body[..4] == GTK_KDE)
        .map(|(_, body)| Gtk { index: body[4] & 0x03, key: body[6..].to_vec() })
        .next()
}

/// The (id, body) elements of a TLV list; stops at the first one that does
/// not fit (truncation, or the 0xdd 0x00.. padding of key data)
fn elements(mut list: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let (&id, rest) = list.split_first()?;
        let (&len, rest) = rest.split_first()?;
        let len = len as usize;
        if (len == 0 && id == 0xdd) || len > rest.len() {
            return None;
        }
        let (body, next) = rest.split_at(len);
        list = next;
        Some((id, body))
    })
}

/// The RSN element (id 48), header included, in a list of IEs
pub fn find_rsn_ie(ies: &[u8]) -> Option<&[u8]> {
    const RSN: u8 = 48;
    let mut off = 0;
    for (id, body) in elements(ies) {
        if id == RSN {
            return Some(&ies[off..off + 2 + body.len()]);
        }
        off += 2 + body.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> KeyFrameOut {
        KeyFrameOut {
            info: info::VER_HMAC_SHA1_AES | info::PAIRWISE | info::ACK,
            key_len: 16,
            replay: 0x0102_0304_0506_0708,
            nonce: [0xa5; 32],
            rsc: [1, 2, 3, 4, 5, 6, 0, 0],
            data: vec![0x30, 2, 1, 0],
        }
    }

    #[test]
    fn build_then_parse_round_trips() {
        let out = sample();
        let bytes = build(&out);
        assert_eq!(bytes.len(), KEY_FRAME_HEADER + 4);
        assert_eq!(&bytes[..5], &[EAPOL_VERSION, EAPOL_TYPE_KEY, 0, 99, DESC_TYPE_RSN]);
        let f = parse(&bytes).unwrap();
        assert_eq!(f.info, out.info);
        assert_eq!(f.key_len, 16);
        assert_eq!(f.replay, out.replay);
        assert_eq!(f.nonce, out.nonce);
        assert_eq!(f.rsc, out.rsc);
        assert_eq!(f.mic, [0; 16]);
        assert_eq!(f.data, &out.data[..]);
    }

    #[test]
    fn fields_are_big_endian_at_their_offsets() {
        let bytes = build(&sample());
        assert_eq!(&bytes[5..7], &[0x00, 0x8a]); // key info
        assert_eq!(&bytes[7..9], &[0, 16]); // key length
        assert_eq!(&bytes[9..17], &[1, 2, 3, 4, 5, 6, 7, 8]); // replay counter
        assert_eq!(&bytes[97..99], &[0, 4]); // key data length
    }

    #[test]
    fn mic_is_set_and_zeroed() {
        let mut bytes = build(&sample());
        set_mic(&mut bytes, &[0x11; 16]);
        assert_eq!(parse(&bytes).unwrap().mic, [0x11; 16]);
        let z = zero_mic(&bytes);
        assert_eq!(parse(&z).unwrap().mic, [0; 16]);
        assert_eq!(z.len(), bytes.len());
    }

    #[test]
    fn ethernet_padding_is_ignored() {
        let mut bytes = build(&sample());
        bytes.extend_from_slice(&[0xee; 20]);
        let f = parse(&bytes).unwrap();
        assert_eq!(f.data, &[0x30, 2, 1, 0]);
        assert_eq!(f.pdu_len, KEY_FRAME_HEADER + 4);
    }

    #[test]
    fn rejects_malformed_frames() {
        let good = build(&sample());
        assert_eq!(parse(&good[..50]).unwrap_err(), EapolError::TooShort);
        let mut not_key = good.clone();
        not_key[1] = 0; // EAP packet
        assert_eq!(parse(&not_key).unwrap_err(), EapolError::NotKeyFrame);
        let mut wpa1 = good.clone();
        wpa1[4] = 254;
        assert_eq!(parse(&wpa1).unwrap_err(), EapolError::NotRsnDescriptor);
        let mut long_data = good.clone();
        long_data[98] = 200; // key data runs past the frame
        assert_eq!(parse(&long_data).unwrap_err(), EapolError::BadLength);
        let mut long_body = good.clone();
        long_body[3] = 250; // EAPOL body longer than what arrived
        assert_eq!(parse(&long_body).unwrap_err(), EapolError::BadLength);
        let mut short_body = good;
        short_body[3] = 90; // body too short for a key descriptor
        assert_eq!(parse(&short_body).unwrap_err(), EapolError::BadLength);
    }

    #[test]
    fn ethernet_framing_round_trips() {
        let (dst, src) = ([1u8; 6], [2u8; 6]);
        let frame = ethernet(&dst, &src, b"pdu");
        assert_eq!(&frame[12..14], &[0x88, 0x8e]);
        assert_eq!(from_ethernet(&frame), Some((src, &b"pdu"[..])));
        let mut ip = frame.clone();
        ip[12] = 0x08;
        ip[13] = 0x00;
        assert_eq!(from_ethernet(&ip), None);
        assert_eq!(from_ethernet(&frame[..13]), None);
    }

    #[test]
    fn finds_gtk_after_rsn_ie_and_before_padding() {
        let mut data = vec![0x30, 2, 1, 0]; // RSN IE first, as in message 3
        data.extend_from_slice(&[0xdd, 22, 0x00, 0x0f, 0xac, 1, 0x02, 0]);
        data.extend_from_slice(&[0x77; 16]);
        data.extend_from_slice(&[0xdd, 0, 0, 0]); // padding
        let gtk = find_gtk(&data).unwrap();
        assert_eq!(gtk.index, 2);
        assert_eq!(gtk.key, vec![0x77; 16]);
    }

    #[test]
    fn gtk_kde_must_fit_and_match_the_oui() {
        assert_eq!(find_gtk(&[0xdd, 22, 0x00, 0x0f, 0xac, 1, 1, 0, 9, 9]), None); // truncated
        let mut other_oui = vec![0xdd, 22, 0x00, 0x50, 0xf2, 1, 1, 0];
        other_oui.extend_from_slice(&[0x77; 16]);
        assert_eq!(find_gtk(&other_oui), None);
        assert_eq!(find_gtk(&[0xdd, 5, 0x00, 0x0f, 0xac, 1, 1]), None); // no room for a key
        assert_eq!(find_gtk(&[]), None);
    }

    #[test]
    fn finds_rsn_ie_among_ies() {
        let ies = [0, 3, b'a', b'b', b'c', 48, 4, 1, 0, 0xaa, 0xbb, 221, 1, 0];
        assert_eq!(find_rsn_ie(&ies), Some(&[48, 4, 1, 0, 0xaa, 0xbb][..]));
        assert_eq!(find_rsn_ie(&[0, 3, b'a', b'b', b'c']), None);
        assert_eq!(find_rsn_ie(&[48, 10, 1, 0]), None); // truncated
    }
}
