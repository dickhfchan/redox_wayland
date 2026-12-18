//! `VaSpace`: a VM's mappings, as `amdgpu_vm_bo_map` (no overlap),
//! `amdgpu_vm_bo_unmap` (by BO and start address) and
//! `amdgpu_vm_bo_clear_mappings` (split at the range ends) keep them.
use amdgpu_logic::vm::space::{Entry, SpaceError, VaSpace};

fn e(start: u64, end: u64, offset: u64, bo: u32) -> Entry<u32> {
    Entry {
        start,
        end,
        offset,
        flags: 6,
        bo,
    }
}

fn all(s: &VaSpace<u32>) -> Vec<(u64, u64, u64, u32)> {
    s.iter().map(|m| (m.start, m.end, m.offset, m.bo)).collect()
}

#[test]
fn map_refuses_overlap() {
    let mut s = VaSpace::new();
    s.map(e(0x10000, 0x20000, 0, 1)).unwrap();
    assert_eq!(s.map(e(0x1F000, 0x21000, 0, 2)), Err(SpaceError::Conflict));
    assert_eq!(s.map(e(0x8000, 0x11000, 0, 2)), Err(SpaceError::Conflict));
    assert_eq!(s.map(e(0x12000, 0x13000, 0, 2)), Err(SpaceError::Conflict));
    s.map(e(0x20000, 0x21000, 0, 2)).unwrap();
    s.map(e(0xF000, 0x10000, 0, 3)).unwrap();
    assert_eq!(s.len(), 3);
}

#[test]
fn unmap_needs_bo_and_start() {
    let mut s = VaSpace::new();
    s.map(e(0x10000, 0x20000, 0, 1)).unwrap();
    assert_eq!(s.unmap(0x10000, |&b| b == 2), Err(SpaceError::NotFound));
    assert_eq!(s.unmap(0x11000, |&b| b == 1), Err(SpaceError::NotFound));
    assert_eq!(s.unmap(0x10000, |&b| b == 1), Ok(e(0x10000, 0x20000, 0, 1)));
    assert!(s.is_empty());
}

#[test]
fn clear_splits_at_the_ends() {
    let mut s = VaSpace::new();
    s.map(e(0x10000, 0x20000, 0x5000, 1)).unwrap();
    s.map(e(0x20000, 0x30000, 0, 2)).unwrap();
    s.map(e(0x40000, 0x50000, 0, 3)).unwrap();
    let removed = s.clear(0x18000, 0x24000);
    assert_eq!(
        removed
            .iter()
            .map(|m| (m.start, m.end, m.offset, m.bo))
            .collect::<Vec<_>>(),
        vec![(0x18000, 0x20000, 0xD000, 1), (0x20000, 0x24000, 0, 2)]
    );
    assert_eq!(
        all(&s),
        vec![
            (0x10000, 0x18000, 0x5000, 1),
            (0x24000, 0x30000, 0x4000, 2),
            (0x40000, 0x50000, 0, 3),
        ]
    );
}

#[test]
fn clear_inside_one_mapping_keeps_both_ends() {
    let mut s = VaSpace::new();
    s.map(e(0x10000, 0x20000, 0, 1)).unwrap();
    let removed = s.clear(0x12000, 0x13000);
    assert_eq!(removed.len(), 1);
    assert_eq!(
        all(&s),
        vec![(0x10000, 0x12000, 0, 1), (0x13000, 0x20000, 0x3000, 1)]
    );
}

#[test]
fn clear_of_nothing_is_empty() {
    let mut s: VaSpace<u32> = VaSpace::new();
    assert!(s.clear(0x1000, 0x2000).is_empty());
    s.map(e(0x10000, 0x20000, 0, 1)).unwrap();
    assert!(s.clear(0x20000, 0x30000).is_empty());
    assert!(s.clear(0x0, 0x10000).is_empty());
    assert_eq!(s.len(), 1);
}

#[test]
fn remove_where_takes_every_mapping_of_a_bo() {
    let mut s = VaSpace::new();
    s.map(e(0x10000, 0x20000, 0, 1)).unwrap();
    s.map(e(0x20000, 0x30000, 0, 2)).unwrap();
    s.map(e(0x30000, 0x40000, 0, 1)).unwrap();
    let gone = s.remove_where(|&b| b == 1);
    assert_eq!(gone.len(), 2);
    assert_eq!(all(&s), vec![(0x20000, 0x30000, 0, 2)]);
}
