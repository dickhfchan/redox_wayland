//! As much HTTP/3 (RFC 9114) and QPACK (RFC 9204) as one CONNECT request takes.
//!
//! WARP's MASQUE is close to RFC 9484 (IP over HTTP): the protocol is called `cf-connect-ip`,
//! and it sends no capsules with addresses or routes. Each IP packet is one datagram, after the
//! request stream's number divided by 4 and a context (both 0, one byte each).

const FRAME_HEADERS: u64 = 1;
const FRAME_SETTINGS: u64 = 4;
const STREAM_CONTROL: u8 = 0;
/// H3_DATAGRAM, also by its number in an old draft, as the official client sends it
const SETTINGS: [(u64, u64); 3] = [(0x33, 1), (0x276, 1), (0x08, 1)];
/// More than this before the answer is no answer
const MAX_HEAD: usize = 65_536;

/// What is before the IP packet in each datagram
pub const DATAGRAM_PREFIX: [u8; 2] = [0, 0];

pub fn put_varint(out: &mut Vec<u8>, value: u64) {
    match value {
        0..=0x3f => out.push(value as u8),
        0x40..=0x3fff => out.extend((value as u16 | 0x4000).to_be_bytes()),
        0x4000..=0x3fff_ffff => out.extend((value as u32 | 0x8000_0000).to_be_bytes()),
        _ => out.extend((value | 0xc000_0000_0000_0000).to_be_bytes()),
    }
}

/// Takes a number off the front, if it is there whole
pub fn take_varint(data: &mut &[u8]) -> Option<u64> {
    let len = 1 << (data.first()? >> 6);
    let (number, rest) = data.split_at_checked(len)?;
    let first = u64::from(number[0] & 0x3f);
    *data = rest;
    Some(number[1..].iter().fold(first, |n, &byte| n << 8 | u64::from(byte)))
}

fn frame(kind: u64, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    put_varint(&mut out, kind);
    put_varint(&mut out, body.len() as u64);
    out.extend_from_slice(body);
    out
}

/// What the control stream starts with
pub fn control_stream() -> Vec<u8> {
    control_stream_with(&SETTINGS)
}

/// The same without settings. A Hysteria2 server that is told of H3_DATAGRAM lets its HTTP/3 part
/// read datagrams too: that takes every other one of ours, and throws it away.
pub fn plain_control_stream() -> Vec<u8> {
    control_stream_with(&[])
}

fn control_stream_with(list: &[(u64, u64)]) -> Vec<u8> {
    let mut settings = Vec::new();
    for &(id, value) in list {
        put_varint(&mut settings, id);
        put_varint(&mut settings, value);
    }
    let mut out = vec![STREAM_CONTROL];
    out.extend(frame(FRAME_SETTINGS, &settings));
    out
}

/// Whether this is the start of a control stream, with the settings whole
pub fn has_settings(mut data: &[u8]) -> bool {
    take_varint(&mut data) == Some(STREAM_CONTROL.into())
        && take_varint(&mut data) == Some(FRAME_SETTINGS)
        && take_varint(&mut data).is_some_and(|len| data.len() as u64 >= len)
}

/// An integer of QPACK's, in the low `bits` of a byte and then as many as it takes
fn put_int(out: &mut Vec<u8>, flags: u8, bits: u32, value: usize) {
    let max = (1 << bits) - 1;
    if value < max {
        out.push(flags | value as u8);
        return;
    }
    out.push(flags | max as u8);
    let mut rest = value - max;
    while rest >= 128 {
        out.push(rest as u8 | 128);
        rest >>= 7;
    }
    out.push(rest as u8);
}

fn take_int(data: &mut &[u8], bits: u32) -> Option<usize> {
    let max = (1usize << bits) - 1;
    let (&first, rest) = data.split_first()?;
    *data = rest;
    let mut value = usize::from(first) & max;
    if value < max {
        return Some(value);
    }
    for shift in (0..28).step_by(7) {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        value += usize::from(byte & 127) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}

fn put_named(out: &mut Vec<u8>, name: &str, value: &str) {
    put_int(out, 0x20, 3, name.len());
    out.extend(name.as_bytes());
    put_int(out, 0, 7, value.len());
    out.extend(value.as_bytes());
}

/// The HEADERS frame that asks for the tunnel
pub fn connect_request() -> Vec<u8> {
    const AUTHORITY: &str = "cloudflareaccess.com";
    let mut fields = vec![0, 0];
    fields.push(0x50); // :authority, the static table's 0, with a value of our own
    put_int(&mut fields, 0, 7, AUTHORITY.len());
    fields.extend(AUTHORITY.as_bytes());
    fields.push(0xc0 | 15); // :method CONNECT
    fields.push(0xc0 | 1); // :path /
    fields.push(0xc0 | 23); // :scheme https
    put_named(&mut fields, ":protocol", "cf-connect-ip");
    put_named(&mut fields, "capsule-protocol", "?1");
    frame(FRAME_HEADERS, &fields)
}

/// The HEADERS frame that gives Hysteria2's password, and the bytes per second to send here
pub fn hysteria_request(password: &str, speed: u64) -> Vec<u8> {
    let mut fields = vec![0, 0];
    for (index, value) in [(0, "hysteria"), (1, "/auth")] {
        fields.push(0x50 | index); // :authority and :path, with values of our own
        put_int(&mut fields, 0, 7, value.len());
        fields.extend(value.as_bytes());
    }
    fields.push(0xc0 | 20); // :method POST
    fields.push(0xc0 | 23); // :scheme https
    put_named(&mut fields, "hysteria-auth", password);
    put_named(&mut fields, "hysteria-cc-rx", &speed.to_string());
    put_named(&mut fields, "hysteria-padding", &"x".repeat(300));
    frame(FRAME_HEADERS, &fields)
}

/// The status of the answer at the start of the request stream; `None`: it is not whole yet
pub fn response_status(mut data: &[u8]) -> Option<Result<u16, String>> {
    let too_long = data.len() > MAX_HEAD;
    let missing = || too_long.then(|| Err("the answer to the request is too long".to_string()));
    loop {
        let (Some(kind), Some(len)) = (take_varint(&mut data), take_varint(&mut data)) else {
            return missing();
        };
        let Some((body, rest)) = data.split_at_checked(len as usize) else {
            return missing();
        };
        if kind == FRAME_HEADERS {
            return Some(status(body).ok_or("the answer has no status".into()));
        }
        data = rest;
    }
}

/// `:status` is always the first field
fn status(mut fields: &[u8]) -> Option<u16> {
    take_int(&mut fields, 8)?;
    take_int(&mut fields, 7)?;
    let first = *fields.first()?;
    if first & 0xc0 == 0xc0 {
        let known = match take_int(&mut fields, 6)? {
            index @ 24..=28 => [103, 200, 304, 404, 503][index - 24],
            index @ 63..=71 => [100, 204, 206, 302, 400, 403, 421, 425, 500][index - 63],
            _ => return None,
        };
        return Some(known);
    }
    if first & 0xd0 == 0x50 {
        let index = take_int(&mut fields, 4)?;
        let huffman = fields.first()? & 0x80 != 0;
        let len = take_int(&mut fields, 7)?;
        let value = fields.get(..len)?;
        if !matches!(index, 24..=28 | 63..=71) {
            return None;
        }
        return if huffman { huffman_digits(value) } else { std::str::from_utf8(value).ok()?.parse().ok() };
    }
    None
}

/// Digits in HPACK's code: 0 to 2 take five bits, 3 to 9 six
fn huffman_digits(data: &[u8]) -> Option<u16> {
    let bits: Vec<u8> = data.iter().flat_map(|b| (0..8).rev().map(move |i| b >> i & 1)).collect();
    let number = |bits: &[u8]| bits.iter().fold(0u16, |n, &bit| n << 1 | u16::from(bit));
    let (mut at, mut value) = (0, 0u16);
    for _ in 0..3 {
        let short = number(bits.get(at..at + 5)?);
        let digit = if short < 3 {
            at += 5;
            short
        } else {
            let long = number(bits.get(at..at + 6)?);
            at += 6;
            long.checked_sub(0x19 - 3).filter(|digit| (3..=9).contains(digit))?
        };
        value = value * 10 + digit;
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_come_back() {
        for value in [0, 63, 64, 16_383, 16_384, 1 << 30, (1 << 62) - 1] {
            let mut out = Vec::new();
            put_varint(&mut out, value);
            assert_eq!(take_varint(&mut &out[..out.len() - 1]), None);
            assert_eq!(take_varint(&mut &out[..]), Some(value));
        }
    }

    #[test]
    fn settings_are_recognised_when_whole() {
        assert_eq!(plain_control_stream(), [0, 4, 0]);
        let stream = control_stream();
        assert!(has_settings(&stream));
        assert!(!has_settings(&stream[..stream.len() - 1]));
        assert!(!has_settings(&[2, 4, 0]), "a stream of QPACK's");
    }

    #[test]
    fn status_in_all_its_forms() {
        let answer = |fields: &[u8]| response_status(&frame(FRAME_HEADERS, &[&[0, 0], fields].concat()));
        assert_eq!(answer(&[0xc0 | 25]), Some(Ok(200)));
        assert_eq!(answer(&[0xff, 5]), Some(Ok(403)));
        assert_eq!(answer(&[0x5f, 9, 3, b'4', b'0', b'1']), Some(Ok(401)));
        // "401" in HPACK's code: 011010 00000 00001
        assert_eq!(answer(&[0x5f, 9, 0x82, 0b0110_1000, 0b0000_0001]), Some(Ok(401)));
        // "302", as RFC 7541's appendix C.4 has it
        assert_eq!(answer(&[0x5f, 9, 0x82, 0x64, 0x02]), Some(Ok(302)));
        // Hysteria2's "233": 00010 011001 011001
        assert_eq!(answer(&[0x5f, 9, 0x83, 0b0001_0011, 0b0010_1100, 0b1111_1111]), Some(Ok(233)));
        assert!(answer(&[0x23, b'a', b'b', b'c', 0]).unwrap().is_err());
    }

    #[test]
    fn other_frames_and_parts_are_passed_over() {
        let mut data = frame(0x21, b"grease");
        assert_eq!(response_status(&data), None);
        data.extend(frame(FRAME_HEADERS, &[0, 0, 0xd9]));
        assert_eq!(response_status(&data[..data.len() - 1]), None);
        assert_eq!(response_status(&data), Some(Ok(200)));
    }
}
