//! pcid reads and writes config space in aligned dwords; Linux drivers use
//! byte, word and dword accesses at any naturally aligned offset.

/// Config space size pcid exposes (PCI Express extended space)
pub const CFG_SPACE: u16 = 4096;

/// Splits an access into (dword offset, bit shift, mask); None if the
/// access is not naturally aligned or leaves config space
pub fn split(off: i32, size: i32) -> Option<(u16, u32, u32)> {
    let mask = match size {
        1 => 0xff,
        2 => 0xffff,
        4 => 0xffff_ffff,
        _ => return None,
    };
    if off < 0 || off % size != 0 || off + size > i32::from(CFG_SPACE) {
        return None;
    }
    let shift = (off as u32 % 4) * 8;
    Some(((off & !3) as u16, shift, mask))
}

/// Value read from the dword containing the access
pub fn extract(dword: u32, shift: u32, mask: u32) -> u32 {
    (dword >> shift) & mask
}

/// Dword to write back for a sub-dword write (read-modify-write)
pub fn merge(dword: u32, shift: u32, mask: u32, val: u32) -> u32 {
    (dword & !(mask << shift)) | ((val & mask) << shift)
}

/// Bits that a read-modify-write of `dword_off` must write as 0: the PCI
/// Status register (upper half of dword 0x04) clears its error bits when
/// they are written as 1, so writing back what was read would clear them
pub fn rmw_preserve_mask(dword_off: u16, shift: u32) -> u32 {
    const COMMAND_STATUS: u16 = 0x04;
    match (dword_off, shift) {
        (COMMAND_STATUS, 16..) => 0xffff_0000, // a Status write: Command kept
        (COMMAND_STATUS, _) => 0x0000_ffff,    // a Command write: Status written 0
        _ => 0xffff_ffff,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dword_access_is_whole() {
        assert_eq!(split(0x10, 4), Some((0x10, 0, 0xffff_ffff)));
        assert_eq!(extract(0x43a0_14e4, 0, 0xffff_ffff), 0x43a0_14e4);
        assert_eq!(merge(0x1111_1111, 0, 0xffff_ffff, 0x2222_2222), 0x2222_2222);
    }

    #[test]
    fn sub_dword_access_shifts_and_masks() {
        let (off, shift, mask) = split(0x2, 2).unwrap();
        assert_eq!((off, shift, mask), (0x0, 16, 0xffff));
        assert_eq!(extract(0x43a0_14e4, shift, mask), 0x43a0);
        let (off, shift, mask) = split(0x41, 1).unwrap();
        assert_eq!((off, shift, mask), (0x40, 8, 0xff));
        assert_eq!(merge(0xaabb_ccdd, shift, mask, 0x7f), 0xaabb_7fdd);
        assert_eq!(merge(0xaabb_ccdd, shift, mask, 0x1ff), 0xaabb_ffdd, "value is masked");
    }

    #[test]
    fn command_write_does_not_clear_status_bits() {
        // Writing the Command register (0x04, 16 bits) keeps Status at 0
        assert_eq!(rmw_preserve_mask(0x04, 0), 0x0000_ffff);
        // Writing Status itself (0x06) is a deliberate clear: keep Command
        assert_eq!(rmw_preserve_mask(0x04, 16), 0xffff_0000);
        assert_eq!(rmw_preserve_mask(0x04, 8), 0x0000_ffff);
        assert_eq!(rmw_preserve_mask(0x40, 8), 0xffff_ffff);
    }

    #[test]
    fn misaligned_or_out_of_range_is_rejected() {
        assert_eq!(split(0x3, 2), None);
        assert_eq!(split(0x2, 4), None);
        assert_eq!(split(0, 3), None);
        assert_eq!(split(-4, 4), None);
        assert_eq!(split(4096, 1), None);
        assert_eq!(split(4092, 4), Some((4092, 0, 0xffff_ffff)));
    }
}
