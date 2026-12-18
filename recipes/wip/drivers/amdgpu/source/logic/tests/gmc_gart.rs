//! GART mapping of DMA memory (amdgpu_gart_map with one contiguous run).
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::gmc::gart::{map_contiguous, pte_dwords, system_flags, GartError, GartWindow};
use amdgpu_logic::vm::pte::{decode, READABLE, SNOOPED, SYSTEM, VALID, WRITEABLE};

const WINDOW: GartWindow = GartWindow {
    gart_start: 0,
    table_bytes: 2 << 20, // 1 GiB of GART: 262144 entries
};

#[test]
fn maps_a_run_page_by_page() {
    let run = map_contiguous(WINDOW, 3, 0x1234_5000, 4, system_flags()).unwrap();
    assert_eq!(run.mc_addr, 3 << 12);
    assert_eq!(run.entries.len(), 4);
    for (i, e) in run.entries.iter().enumerate() {
        assert_eq!(e.table_offset, (3 + i as u64) * 8);
        let d = decode(e.pte);
        assert_eq!(d.addr, 0x1234_5000 + ((i as u64) << 12));
        assert!(d.valid && d.system && d.snooped && d.readable && d.writable);
    }
}

#[test]
fn mc_address_follows_the_gart_start() {
    let w = GartWindow {
        gart_start: 0xF5_0000_0000,
        ..WINDOW
    };
    let run = map_contiguous(w, 16, 0x8000_0000, 1, system_flags()).unwrap();
    assert_eq!(run.mc_addr, 0xF5_0001_0000);
}

#[test]
fn system_flags_are_snooped_read_write() {
    assert_eq!(
        system_flags(),
        VALID | SYSTEM | SNOOPED | READABLE | WRITEABLE
    );
}

#[test]
fn pte_dwords_are_low_then_high() {
    assert_eq!(pte_dwords(0x0000_00AB_CDEF_1067), [0xCDEF_1067, 0xAB]);
}

#[test]
fn rejects_bad_runs() {
    let f = system_flags();
    assert_eq!(
        map_contiguous(WINDOW, 0, 0x1000, 0, f),
        Err(GartError::Empty)
    );
    assert_eq!(
        map_contiguous(WINDOW, 0, 0x1800, 1, f),
        Err(GartError::Misaligned)
    );
    assert_eq!(
        map_contiguous(WINDOW, 0, 1 << 40, 1, f),
        Err(GartError::AddressTooHigh)
    );
    // The last page of the run would end past 40 bits
    assert_eq!(
        map_contiguous(WINDOW, 0, (1 << 40) - 0x1000, 2, f),
        Err(GartError::AddressTooHigh)
    );
    assert_eq!(
        map_contiguous(WINDOW, 0, 0x1000, 1, 1 << 3),
        Err(GartError::BadFlags)
    );
}

#[test]
fn rejects_runs_outside_the_table() {
    let f = system_flags();
    let entries = WINDOW.table_bytes / 8;
    assert!(map_contiguous(WINDOW, entries - 1, 0x1000, 1, f).is_ok());
    assert_eq!(
        map_contiguous(WINDOW, entries - 1, 0x1000, 2, f),
        Err(GartError::OutOfRange)
    );
    assert_eq!(
        map_contiguous(WINDOW, u64::MAX, 0x1000, 2, f),
        Err(GartError::OutOfRange)
    );
}
