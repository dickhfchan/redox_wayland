//! WPA2-PSK key hierarchy (IEEE 802.11-2020 12.7): the PMK from the
//! passphrase, the PTK from the PMK and both nonces, the EAPOL-Key MIC
//! (HMAC-SHA1-128, key descriptor version 2) and AES key wrap (RFC 3394)
//! for the encrypted key data.

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes128;
use hmac::{Hmac, Mac};
use sha1::Sha1;

type HmacSha1 = Hmac<Sha1>;

const PSK_ITERATIONS: u32 = 4096;
const SHA1_LEN: usize = 20;
/// RFC 3394 initial value
const WRAP_IV: [u8; 8] = [0xa6; 8];

/// Pairwise transient key for CCMP: confirmation, encryption and temporal keys
#[derive(Clone, PartialEq, Eq)]
pub struct Ptk {
    pub kck: [u8; 16],
    pub kek: [u8; 16],
    pub tk: [u8; 16],
}

impl std::fmt::Debug for Ptk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ptk { .. }") // never print key material
    }
}

fn hmac_sha1(key: &[u8]) -> HmacSha1 {
    // HMAC takes keys of any length
    <HmacSha1 as Mac>::new_from_slice(key).expect("HMAC accepts any key length")
}

/// PMK = PBKDF2-HMAC-SHA1(passphrase, SSID, 4096 iterations, 32 bytes)
pub fn pmk(passphrase: &str, ssid: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha1>(passphrase.as_bytes(), ssid, PSK_ITERATIONS, &mut out);
    out
}

/// The IEEE 802.11 PRF: HMAC-SHA1(key, label || 0 || data || i) for i = 0, 1, ..
pub fn prf_sha1(key: &[u8], label: &[u8], data: &[u8], out: &mut [u8]) {
    for (i, chunk) in out.chunks_mut(SHA1_LEN).enumerate() {
        let mut m = hmac_sha1(key);
        m.update(label);
        m.update(&[0]);
        m.update(data);
        m.update(&[i as u8]);
        let block = m.finalize().into_bytes();
        chunk.copy_from_slice(&block[..chunk.len()]);
    }
}

fn ordered<'a>(a: &'a [u8], b: &'a [u8]) -> (&'a [u8], &'a [u8]) {
    if a <= b { (a, b) } else { (b, a) }
}

/// PTK = PRF-384(PMK, "Pairwise key expansion", min/max of the addresses and nonces)
pub fn ptk(pmk: &[u8; 32], aa: &[u8; 6], spa: &[u8; 6], anonce: &[u8; 32], snonce: &[u8; 32]) -> Ptk {
    let (a_lo, a_hi) = ordered(aa, spa);
    let (n_lo, n_hi) = ordered(anonce, snonce);
    let data = [a_lo, a_hi, n_lo, n_hi].concat();
    let mut raw = [0u8; 48];
    prf_sha1(pmk, b"Pairwise key expansion", &data, &mut raw);
    let part = |r: std::ops::Range<usize>| -> [u8; 16] { raw[r].try_into().expect("16-byte slice") };
    Ptk { kck: part(0..16), kek: part(16..32), tk: part(32..48) }
}

/// HMAC-SHA1 over the EAPOL frame, truncated to 128 bits
pub fn mic(kck: &[u8; 16], eapol: &[u8]) -> [u8; 16] {
    let mut m = hmac_sha1(kck);
    m.update(eapol);
    m.finalize().into_bytes()[..16].try_into().expect("SHA-1 output is 20 bytes")
}

/// Constant-time check of a received MIC
pub fn mic_ok(kck: &[u8; 16], eapol: &[u8], received: &[u8; 16]) -> bool {
    let mut m = hmac_sha1(kck);
    m.update(eapol);
    m.verify_truncated_left(received).is_ok()
}

/// RFC 3394 AES key wrap (the authenticator side; used by tests)
pub fn aes_wrap(kek: &[u8; 16], plain: &[u8]) -> Option<Vec<u8>> {
    if plain.len() < 16 || !plain.len().is_multiple_of(8) {
        return None;
    }
    let aes = Aes128::new(GenericArray::from_slice(kek));
    let n = plain.len() / 8;
    let mut a = WRAP_IV;
    let mut r: Vec<[u8; 8]> = plain.chunks(8).map(|c| c.try_into().expect("8-byte chunk")).collect();
    for j in 0..6 {
        for (i, ri) in r.iter_mut().enumerate() {
            let mut b = GenericArray::clone_from_slice(&[a, *ri].concat());
            aes.encrypt_block(&mut b);
            let t = (n * j + i + 1) as u64;
            a = xor_counter(b[..8].try_into().expect("8 bytes"), t);
            ri.copy_from_slice(&b[8..]);
        }
    }
    Some([&a[..], &r.concat()].concat())
}

/// RFC 3394 AES key unwrap; None if the length is wrong or the integrity check fails
pub fn aes_unwrap(kek: &[u8; 16], wrapped: &[u8]) -> Option<Vec<u8>> {
    if wrapped.len() < 24 || !wrapped.len().is_multiple_of(8) {
        return None;
    }
    let aes = Aes128::new(GenericArray::from_slice(kek));
    let n = wrapped.len() / 8 - 1;
    let mut a: [u8; 8] = wrapped[..8].try_into().expect("8 bytes");
    let mut r: Vec<[u8; 8]> = wrapped[8..].chunks(8).map(|c| c.try_into().expect("8-byte chunk")).collect();
    for j in (0..6).rev() {
        for i in (0..n).rev() {
            let t = (n * j + i + 1) as u64;
            let mut b = GenericArray::clone_from_slice(&[xor_counter(a, t), r[i]].concat());
            aes.decrypt_block(&mut b);
            a = b[..8].try_into().expect("8 bytes");
            r[i].copy_from_slice(&b[8..]);
        }
    }
    (a == WRAP_IV).then(|| r.concat())
}

fn xor_counter(a: [u8; 8], t: u64) -> [u8; 8] {
    (u64::from_be_bytes(a) ^ t).to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    // IEEE 802.11-2020 J.4 (PSK mapping) test vectors
    #[test]
    fn pmk_matches_ieee_vectors() {
        assert_eq!(
            pmk("password", b"IEEE").to_vec(),
            hex("f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e")
        );
        assert_eq!(
            pmk("ThisIsAPassword", b"ThisIsASSID").to_vec(),
            hex("0dc0d6eb90555ed6419756b9a15ec3e3209b63df707dd508d14581f8982721af")
        );
    }

    // IEEE 802.11-2020 J.3 (PRF) test case 1
    #[test]
    fn prf_matches_ieee_vector() {
        let mut out = [0u8; 64];
        prf_sha1(&[0x0b; 20], b"prefix", b"Hi There", &mut out);
        assert_eq!(
            out.to_vec(),
            hex("bcd4c650b30b9684951829e0d75f9d54b862175ed9f00606e17d8da35402ffee\
                 75df78c3d31e0f889f012120c0862beb67753e7439ae242edb8373698356cf5a")
        );
    }

    #[test]
    fn prf_shorter_output_is_a_prefix() {
        let mut long = [0u8; 64];
        let mut short = [0u8; 48];
        prf_sha1(b"key", b"label", b"data", &mut long);
        prf_sha1(b"key", b"label", b"data", &mut short);
        assert_eq!(short[..], long[..48]);
    }

    #[test]
    fn ptk_is_symmetric_in_roles() {
        // Both sides order addresses and nonces the same way: swapping the
        // arguments must give the same key (the AP computes it this way)
        let pmk = [7u8; 32];
        let (a, s) = ([1u8; 6], [2u8; 6]);
        let (an, sn) = ([3u8; 32], [4u8; 32]);
        assert_eq!(ptk(&pmk, &a, &s, &an, &sn), ptk(&pmk, &s, &a, &sn, &an));
    }

    #[test]
    fn ptk_splits_prf_output() {
        let pmk = [9u8; 32];
        let (a, s) = ([0x10u8; 6], [0x20u8; 6]);
        let (an, sn) = ([0x30u8; 32], [0x40u8; 32]);
        let mut data = Vec::new();
        data.extend_from_slice(&a);
        data.extend_from_slice(&s);
        data.extend_from_slice(&an);
        data.extend_from_slice(&sn);
        let mut raw = [0u8; 48];
        prf_sha1(&pmk, b"Pairwise key expansion", &data, &mut raw);
        let k = ptk(&pmk, &a, &s, &an, &sn);
        assert_eq!(k.kck[..], raw[..16]);
        assert_eq!(k.kek[..], raw[16..32]);
        assert_eq!(k.tk[..], raw[32..]);
    }

    #[test]
    fn mic_detects_any_change() {
        let kck = [5u8; 16];
        let frame = b"some eapol frame bytes".to_vec();
        let m = mic(&kck, &frame);
        assert!(mic_ok(&kck, &frame, &m));
        let mut other = frame.clone();
        other[3] ^= 1;
        assert!(!mic_ok(&kck, &other, &m));
        assert!(!mic_ok(&[6u8; 16], &frame, &m));
    }

    // RFC 3394 4.1: 128-bit key data with a 128-bit KEK
    #[test]
    fn aes_wrap_matches_rfc3394() {
        let kek: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let plain = hex("00112233445566778899aabbccddeeff");
        let wrapped = hex("1fa68b0a8112b447aef34bd8fb5a7b829d3e862371d2cfe5");
        assert_eq!(aes_wrap(&kek, &plain).unwrap(), wrapped);
        assert_eq!(aes_unwrap(&kek, &wrapped).unwrap(), plain);
    }

    #[test]
    fn aes_unwrap_rejects_tampering_and_bad_lengths() {
        let kek = [1u8; 16];
        let mut wrapped = aes_wrap(&kek, &[0xaa; 32]).unwrap();
        assert_eq!(aes_unwrap(&kek, &wrapped).unwrap(), vec![0xaa; 32]);
        wrapped[10] ^= 0x80;
        assert_eq!(aes_unwrap(&kek, &wrapped), None);
        assert_eq!(aes_unwrap(&kek, &[0u8; 16]), None); // too short: one block of data minimum
        assert_eq!(aes_unwrap(&kek, &[0u8; 25]), None); // not a multiple of 8
        assert_eq!(aes_wrap(&kek, &[0u8; 12]), None);
    }
}
