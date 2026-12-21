//! CPU-visible VRAM kept back for page directories and page tables: they
//! are written through BAR0 and have nowhere else to go, while a BO that
//! finds the visible window full falls back to system memory. (VFIO run of
//! 2026-12-20: BOs filled the window and 5000 GEM_VA calls failed.)
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::gmc::setup::{mc_setup, McReadings, McSetup, SetupInputs};
use amdgpu_logic::gmc::table_pool::{pool_bytes, TableBo};
use amdgpu_logic::mem::AllocError;
use amdgpu_logic::pci_ids::Chip;

const MIB: u64 = 1 << 20;
const PD: u64 = 128 << 10;
const PT: u64 = 8 << 10;

fn setup(vram_mib: u32, aperture: u64) -> McSetup {
    mc_setup(&SetupInputs {
        readings: McReadings {
            fb_location: 0xF47F_F400,
            config_memsize: vram_mib,
            d1vga_control: 0,
            viewport_size: 0,
        },
        aperture_bytes: aperture,
        chip: Chip::Pitcairn,
        subsystem_vendor: 0x106B,
    })
    .unwrap()
}

fn with_pool() -> McSetup {
    let mut s = setup(2048, 256 * MIB);
    s.reserve_tables().unwrap();
    s
}

fn fill_visible(s: &mut McSetup) {
    for size in [MIB, 64 << 10, 4096] {
        while s.alloc_visible(size).is_ok() {}
    }
}

fn overlap(a: &TableBo, b: &TableBo) -> bool {
    a.bo().offset < b.bo().offset + b.bo().bytes && b.bo().offset < a.bo().offset + a.bo().bytes
}

#[test]
fn the_pool_is_an_eighth_of_the_visible_window_up_to_32_mib() {
    assert_eq!(pool_bytes(256 * MIB), 32 * MIB);
    assert_eq!(pool_bytes(2048 * MIB), 32 * MIB, "a resized BAR");
    assert_eq!(pool_bytes(64 * MIB), 8 * MIB);
    assert_eq!(pool_bytes(12 * 4096), 4096, "whole pages");
    assert_eq!(pool_bytes(0), 0);
}

#[test]
fn page_tables_are_still_found_when_buffers_fill_the_visible_window() {
    let mut s = with_pool();
    fill_visible(&mut s);
    assert_eq!(s.alloc_visible(4096), Err(AllocError::NoSpace));
    // All 15 client VMIDs, each with more tables than any client of that
    // run had (78).
    let mut all = Vec::new();
    for _ in 0..15 {
        all.push(s.alloc_table(PD).unwrap());
        for _ in 0..200 {
            all.push(s.alloc_table(PT).unwrap());
        }
    }
    for t in &all {
        let bo = t.bo();
        assert_eq!(bo.offset % 4096, 0);
        assert!(bo.offset + bo.bytes <= 256 * MIB, "reached through BAR0");
        assert_eq!(bo.mc_addr, 0xF4_0000_0000 + bo.offset);
    }
    all.sort_by_key(|t| t.bo().offset);
    assert!(all.windows(2).all(|w| !overlap(&w[0], &w[1])));
}

#[test]
fn buffers_never_land_in_the_pool() {
    let mut s = with_pool();
    let t = s.alloc_table(PD).unwrap();
    // Hidden BOs take all of VRAM, the visible part last.
    while let Ok(bo) = s.alloc_hidden_aligned(MIB, 4096) {
        assert!(bo.offset + bo.bytes <= t.bo().offset || t.bo().offset + PD <= bo.offset);
    }
    fill_visible(&mut s);
    assert_eq!(s.alloc_table(PD).unwrap().bo().bytes, PD);
}

#[test]
fn a_full_pool_spills_into_the_visible_window_then_fails() {
    let mut s = with_pool();
    let before = s.vram.usage().used_pages;
    let mut pooled = 0;
    let spilled = loop {
        let t = s.alloc_table(MIB).unwrap();
        if !t.is_pooled() {
            break t;
        }
        pooled += 1;
    };
    assert_eq!(pooled, 32);
    assert_eq!(s.vram.usage().used_pages, before + 256);
    assert_eq!(s.table_usage().free_pages, 0);
    fill_visible(&mut s);
    assert_eq!(s.alloc_table(4096).unwrap_err(), AllocError::NoSpace);
    // Each table goes back to where it came from.
    s.free_table(spilled).unwrap();
    assert!(!s.alloc_table(MIB).unwrap().is_pooled());
}

#[test]
fn freed_tables_are_used_again() {
    let mut s = with_pool();
    let used = s.vram.usage().used_pages;
    for _ in 0..1000 {
        let pd = s.alloc_table(PD).unwrap();
        let pt = s.alloc_table(PT).unwrap();
        assert!(pd.is_pooled() && pt.is_pooled());
        s.free_table(pd).unwrap();
        s.free_table(pt).unwrap();
    }
    assert_eq!(s.table_usage().used_pages, 0);
    assert_eq!(s.vram.usage().used_pages, used, "the pool stays reserved");
}

#[test]
fn without_a_pool_tables_come_from_the_visible_window() {
    let mut s = setup(2048, 256 * MIB);
    assert_eq!(s.table_usage().total_pages, 0);
    let t = s.alloc_table(PD).unwrap();
    assert!(!t.is_pooled());
    s.free_table(t).unwrap();
}

#[test]
fn the_pool_is_reserved_once_and_counts_as_used_visible_vram() {
    let mut s = setup(2048, 256 * MIB);
    let before = s.vram.usage().visible_used_pages;
    s.reserve_tables().unwrap();
    s.reserve_tables().unwrap();
    assert_eq!(s.vram.usage().visible_used_pages, before + 32 * 256);
    assert_eq!(s.table_usage().total_pages, 32 * 256);
}

#[test]
fn a_zero_sized_table_is_refused() {
    let mut s = with_pool();
    assert_eq!(s.alloc_table(0).unwrap_err(), AllocError::ZeroSize);
}
