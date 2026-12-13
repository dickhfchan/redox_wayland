//! SI two-level GPUVM page tables (M2): layout from amdgpu_vm_pt.c
//! (level shift, entry counts), PTE writes for a mapping with fragments as in
//! amdgpu_vm_pte_fragment, and a walk that decodes them again.
#![allow(clippy::indexing_slicing)]
mod common;

use std::collections::HashMap;

use amdgpu_logic::gmc::vm_config;
use amdgpu_logic::vm::pte::{self, decode};
use amdgpu_logic::vm::{
    walk, Backing, Mapping, PageTables, TableWrite, VmError, VmLayout, WalkError,
};
use common::rng::{iterations, Rng};

const PD: u64 = 0xF4_0000_0000;
const PAGE: u64 = 4096;
const RW: u64 = pte::VALID | pte::READABLE | pte::WRITEABLE;

/// GPU memory as the page-table walker sees it: (table, index) -> entry.
#[derive(Default)]
struct Mem(HashMap<(u64, u64), u64>);

impl Mem {
    fn apply(&mut self, writes: &[TableWrite]) {
        for w in writes {
            for (index, value) in w.entries() {
                self.0.insert((w.table, index), value);
            }
        }
    }

    fn read(&self, table: u64, index: u64) -> Option<u64> {
        Some(self.0.get(&(table, index)).copied().unwrap_or(0))
    }
}

fn mac_pro_layout() -> VmLayout {
    VmLayout::from_config(&vm_config(64 << 30)).unwrap()
}

/// Give every missing page table an address and apply the PDE writes.
fn ensure_pts(pt: &mut PageTables, mem: &mut Mem, va: u64, size: u64) {
    for idx in pt.missing_pts(va, size).unwrap() {
        let addr = 0xF4_1000_0000 + idx * 0x2000;
        let w = pt.add_pt(idx, addr).unwrap();
        mem.apply(&[w]);
    }
}

fn map(pt: &mut PageTables, mem: &mut Mem, m: &Mapping<'_>) {
    ensure_pts(pt, mem, m.va, m.size);
    let writes = pt.map(m).unwrap();
    mem.apply(&writes);
}

#[test]
fn mac_pro_vm_layout() {
    let l = mac_pro_layout();
    assert_eq!(l.pt_entries(), 1024);
    assert_eq!(l.pd_entries(), 65536);
    assert_eq!(l.pd_bytes(), 512 * 1024);
    assert_eq!(l.pt_bytes(), 8192);
    assert_eq!(l.va_limit(), 256 << 30);
    assert_eq!(l.pde_index(0x40_0000), 1);
    assert_eq!(l.pte_index(0x40_3000), 3);
}

#[test]
fn layout_rejects_unsupported_geometry() {
    assert_eq!(VmLayout::new(8, 1 << 26, 9).err(), Some(VmError::BadLayout));
    assert_eq!(
        VmLayout::new(25, 1 << 26, 9).err(),
        Some(VmError::BadLayout)
    );
    assert_eq!(VmLayout::new(10, 0, 9).err(), Some(VmError::BadLayout));
    assert_eq!(
        VmLayout::new(10, 1 << 29, 9).err(),
        Some(VmError::BadLayout)
    );
    assert_eq!(
        VmLayout::new(10, 1 << 26, 32).err(),
        Some(VmError::BadLayout)
    );
    // A non-power-of-two VM rounds the directory up, like amdgpu_vm_pt_num_entries.
    let l = VmLayout::new(10, 1025, 9).unwrap();
    assert_eq!(l.pd_entries(), 2);
}

#[test]
fn contiguous_vram_round_trips_through_the_walk() {
    let l = mac_pro_layout();
    let mut pt = PageTables::new(l, PD).unwrap();
    let mut mem = Mem::default();
    let m = Mapping {
        va: 0x3F_E000,
        size: 0x20_0000,
        backing: Backing::Contiguous(0x20_0000),
        flags: RW,
    };
    map(&mut pt, &mut mem, &m);
    for off in (0..m.size).step_by(PAGE as usize) {
        let t = walk(&l, PD, m.va + off + 0x123, &|t, i| mem.read(t, i)).unwrap();
        assert_eq!(t.addr, 0x20_0000 + off + 0x123);
        assert!(t.flags & RW == RW);
    }
    assert!(
        pt.pt_addr(0).is_some() && pt.pt_addr(1).is_some(),
        "spans two PTs"
    );
}

#[test]
fn scattered_system_pages_round_trip() {
    let l = mac_pro_layout();
    let mut pt = PageTables::new(l, PD).unwrap();
    let mut mem = Mem::default();
    let pages = [0x7_0000_3000, 0x1000, 0xFF_FFFF_F000, 0x5_5555_5000];
    let flags = RW | pte::SYSTEM | pte::SNOOPED;
    let m = Mapping {
        va: 0x3FE000,
        size: 4 * PAGE,
        backing: Backing::Pages(&pages),
        flags,
    };
    map(&mut pt, &mut mem, &m);
    for (i, p) in pages.iter().enumerate() {
        let t = walk(&l, PD, m.va + i as u64 * PAGE, &|t, i| mem.read(t, i)).unwrap();
        assert_eq!(t.addr, *p);
        assert_eq!(
            decode(t.flags).fragment,
            0,
            "system pages never use fragments"
        );
    }
}

#[test]
fn aligned_vram_gets_the_largest_fragment() {
    let l = mac_pro_layout();
    let mut pt = PageTables::new(l, PD).unwrap();
    let mut mem = Mem::default();
    let m = Mapping {
        va: 0x40_0000,
        size: 0x40_0000,
        backing: Backing::Contiguous(0x20_0000),
        flags: RW,
    };
    map(&mut pt, &mut mem, &m);
    for off in [0, 0x1000, 0x3F_F000] {
        let t = walk(&l, PD, m.va + off, &|t, i| mem.read(t, i)).unwrap();
        assert_eq!(decode(t.flags).fragment, 9, "off {off:#x}");
    }
}

#[test]
fn fragments_shrink_with_alignment() {
    let l = mac_pro_layout();
    let mut pt = PageTables::new(l, PD).unwrap();
    let mut mem = Mem::default();
    // VA pfn 4, phys pfn 4, 3 pages: [4,6) frag 1, then [6,7) frag 0.
    let m = Mapping {
        va: 4 * PAGE,
        size: 3 * PAGE,
        backing: Backing::Contiguous(4 * PAGE),
        flags: RW,
    };
    map(&mut pt, &mut mem, &m);
    let frag = |mem: &Mem, va| {
        let t = walk(&l, PD, va, &|t, i| mem.read(t, i)).unwrap();
        decode(t.flags).fragment
    };
    let got = [4, 5, 6].map(|p| frag(&mem, p * PAGE));
    assert_eq!(got, [1, 1, 0]);
    // Physical misalignment also limits the fragment (stricter than Linux).
    let m = Mapping {
        va: 0x80_0000,
        size: 0x20_0000,
        backing: Backing::Contiguous(0x1000),
        flags: RW,
    };
    map(&mut pt, &mut mem, &m);
    assert_eq!(frag(&mem, 0x80_0000), 0);
}

#[test]
fn bad_mappings_are_rejected_without_side_effects() {
    let l = mac_pro_layout();
    let mut pt = PageTables::new(l, PD).unwrap();
    let mut mem = Mem::default();
    ensure_pts(&mut pt, &mut mem, 0, 0x40_0000);
    let m = |va, size, backing| Mapping {
        va,
        size,
        backing,
        flags: RW,
    };
    let c = Backing::Contiguous(0);
    let cases = [
        (m(0x800, PAGE, c), VmError::Misaligned),
        (m(0, 0x800, c), VmError::Misaligned),
        (m(0, PAGE, Backing::Contiguous(0x10)), VmError::Misaligned),
        (m(0, 0, c), VmError::ZeroSize),
        (m(l.va_limit() - PAGE, 2 * PAGE, c), VmError::OutOfRange),
        (m(!0xFFF, PAGE, c), VmError::OutOfRange),
        (
            m(0, 2 * PAGE, Backing::Contiguous((1 << 40) - PAGE)),
            VmError::AddressTooHigh,
        ),
        (
            m(0, PAGE, Backing::Contiguous(1 << 40)),
            VmError::AddressTooHigh,
        ),
        (
            m(0, 2 * PAGE, Backing::Pages(&[0x1000])),
            VmError::BadPageList,
        ),
        (m(0, PAGE, Backing::Pages(&[0x1001])), VmError::Misaligned),
        (
            m(0, PAGE, Backing::Pages(&[1 << 40])),
            VmError::AddressTooHigh,
        ),
        (m(0x40_0000, PAGE, c), VmError::MissingPageTable(1)),
    ];
    for (mapping, err) in cases {
        assert_eq!(pt.map(&mapping).err(), Some(err), "{:?}", mapping.va);
    }
    let bad_flags = Mapping {
        flags: 1 << 12,
        ..m(0, PAGE, c)
    };
    assert_eq!(pt.map(&bad_flags).err(), Some(VmError::BadFlags));
}

#[test]
fn page_table_registration_is_checked() {
    let l = mac_pro_layout();
    let mut pt = PageTables::new(l, PD).unwrap();
    assert_eq!(PageTables::new(l, PD + 8).err(), Some(VmError::Misaligned));
    let w = pt.add_pt(3, 0xF4_1000_0000).unwrap();
    assert_eq!(w.table, PD);
    assert_eq!(w.entries().collect::<Vec<_>>(), vec![(3, 0xF4_1000_0001)]);
    assert_eq!(
        pt.add_pt(3, 0xF4_2000_0000).err(),
        Some(VmError::PageTableExists)
    );
    assert_eq!(
        pt.add_pt(65536, 0xF4_2000_0000).err(),
        Some(VmError::OutOfRange)
    );
    assert_eq!(
        pt.add_pt(4, 0xF4_2000_0004).err(),
        Some(VmError::Misaligned)
    );
    assert_eq!(
        pt.missing_pts(0x0, 0x200_0000).unwrap(),
        vec![0, 1, 2, 4, 5, 6, 7]
    );
    assert_eq!(pt.missing_pts(0, 0).err(), Some(VmError::ZeroSize));
}

#[test]
fn unmap_clears_entries() {
    let l = mac_pro_layout();
    let mut pt = PageTables::new(l, PD).unwrap();
    let mut mem = Mem::default();
    let m = Mapping {
        va: 0x10_0000,
        size: 8 * PAGE,
        backing: Backing::Contiguous(0x30_0000),
        flags: RW,
    };
    map(&mut pt, &mut mem, &m);
    mem.apply(&pt.unmap(0x10_0000 + 2 * PAGE, 2 * PAGE).unwrap());
    let read = |t, i| mem.read(t, i);
    assert!(walk(&l, PD, 0x10_1000, &read).is_ok());
    assert_eq!(
        walk(&l, PD, 0x10_2000, &read).err(),
        Some(WalkError::PteNotValid)
    );
    assert!(walk(&l, PD, 0x10_4000, &read).is_ok());
    // Unmapping where there is no page table is a no-op, not an error.
    assert!(pt.unmap(0x1000_0000, PAGE).unwrap().is_empty());
    assert_eq!(pt.unmap(0x1001, PAGE).err(), Some(VmError::Misaligned));
}

#[test]
fn walk_reports_why_it_stopped() {
    let l = mac_pro_layout();
    let empty = |_t, _i| Some(0);
    assert_eq!(walk(&l, PD, 0, &empty).err(), Some(WalkError::PdeNotValid));
    assert_eq!(
        walk(&l, PD, l.va_limit(), &empty).err(),
        Some(WalkError::OutOfRange)
    );
    assert_eq!(
        walk(&l, PD, 0, &|_t, _i| None).err(),
        Some(WalkError::Unreadable)
    );
}

#[test]
fn random_mappings_round_trip() {
    let l = mac_pro_layout();
    let mut rng = Rng(0x0BAD_CAFE_F00D);
    for _ in 0..iterations(200) {
        let mut pt = PageTables::new(l, PD).unwrap();
        let mut mem = Mem::default();
        let pages = 1 + rng.below(3000);
        let va = rng.below(l.va_limit() / PAGE - pages) * PAGE;
        let phys = rng.below((1 << 28) - pages) * PAGE;
        let m = Mapping {
            va,
            size: pages * PAGE,
            backing: Backing::Contiguous(phys),
            flags: RW,
        };
        map(&mut pt, &mut mem, &m);
        for _ in 0..16 {
            let off = rng.below(pages * PAGE);
            let t = walk(&l, PD, va + off, &|t, i| mem.read(t, i)).unwrap();
            assert_eq!(t.addr, phys + off);
        }
    }
}

#[test]
fn consecutive_pages_coalesce_and_split_at_page_tables() {
    let l = mac_pro_layout();
    let mut pt = PageTables::new(l, PD).unwrap();
    let mut mem = Mem::default();
    // Four consecutive pages crossing the PT 0 / PT 1 boundary, then one more.
    let pages = [0x10_0000, 0x10_1000, 0x10_2000, 0x10_3000, 0x50_0000];
    let m = Mapping {
        va: 0x3F_E000,
        size: 5 * PAGE,
        backing: Backing::Pages(&pages),
        flags: RW | pte::SYSTEM,
    };
    ensure_pts(&mut pt, &mut mem, m.va, m.size);
    let writes = pt.map(&m).unwrap();
    let runs: Vec<_> = writes.iter().map(|w| (w.index, w.count)).collect();
    assert_eq!(runs, vec![(1022, 2), (0, 2), (2, 1)]);
    mem.apply(&writes);
    for (i, p) in pages.iter().enumerate() {
        let t = walk(&l, PD, m.va + i as u64 * PAGE, &|t, i| mem.read(t, i)).unwrap();
        assert_eq!(t.addr, *p);
    }
}

#[test]
fn page_directory_must_fit_in_40_bits() {
    let l = mac_pro_layout();
    let top = (1u64 << 40) - l.pd_bytes();
    let pt = PageTables::new(l, top).unwrap();
    assert_eq!((pt.pd_addr(), pt.layout().pt_entries()), (top, 1024));
    let r = PageTables::new(l, top + PAGE);
    assert_eq!(r.err(), Some(VmError::AddressTooHigh));
}
