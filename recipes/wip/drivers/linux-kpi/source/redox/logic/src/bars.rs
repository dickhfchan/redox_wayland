//! Finds the BAR that holds a bus address range (ioremap)

/// A memory BAR: index, bus start and size
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bar {
    pub index: u8,
    pub start: u64,
    pub size: u64,
}

/// (BAR index, offset into it) for [addr, addr + len), which must lie
/// entirely inside one BAR
pub fn locate(bars: &[Bar], addr: u64, len: u64) -> Option<(u8, u64)> {
    let end = addr.checked_add(len)?;
    bars.iter()
        .find(|b| addr >= b.start && end <= b.start.saturating_add(b.size))
        .map(|b| (b.index, addr - b.start))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BARS: [Bar; 2] = [
        Bar { index: 0, start: 0xf000_0000, size: 0x8000 },
        Bar { index: 2, start: 0xf100_0000, size: 0x40_0000 },
    ];

    #[test]
    fn finds_bar_and_offset() {
        assert_eq!(locate(&BARS, 0xf000_0000, 0x2000), Some((0, 0)));
        assert_eq!(locate(&BARS, 0xf100_1000, 0x1000), Some((2, 0x1000)));
        assert_eq!(locate(&BARS, 0xf000_7000, 0x1000), Some((0, 0x7000)));
    }

    #[test]
    fn rejects_ranges_outside_or_across_bars() {
        assert_eq!(locate(&BARS, 0xf000_7000, 0x1001), None);
        assert_eq!(locate(&BARS, 0xe000_0000, 0x10), None);
        assert_eq!(locate(&BARS, u64::MAX - 4, 0x10), None, "no overflow");
        assert_eq!(locate(&[], 0xf000_0000, 1), None);
    }
}
