//! Bounds-checked little-endian reads from untrusted byte slices.
use crate::ParseError;

/// `len` bytes at `offset`, or an `OutOfBounds` error naming `what`.
pub(crate) fn slice<'a>(
    data: &'a [u8],
    offset: usize,
    len: usize,
    what: &'static str,
) -> Result<&'a [u8], ParseError> {
    offset
        .checked_add(len)
        .and_then(|end| data.get(offset..end))
        .ok_or(ParseError::OutOfBounds { what, offset, len })
}

/// `N` bytes at `offset` as an array.
pub(crate) fn array<const N: usize>(
    data: &[u8],
    offset: usize,
    what: &'static str,
) -> Result<[u8; N], ParseError> {
    slice(data, offset, N, what)?
        .try_into()
        .map_err(|_| ParseError::OutOfBounds {
            what,
            offset,
            len: N,
        })
}

pub(crate) fn u8_at(data: &[u8], offset: usize, what: &'static str) -> Result<u8, ParseError> {
    Ok(array::<1>(data, offset, what)?[0])
}

pub(crate) fn u16_at(data: &[u8], offset: usize, what: &'static str) -> Result<u16, ParseError> {
    array(data, offset, what).map(u16::from_le_bytes)
}

pub(crate) fn u32_at(data: &[u8], offset: usize, what: &'static str) -> Result<u32, ParseError> {
    array(data, offset, what).map(u32::from_le_bytes)
}
