//! IH ring robustness (M3): arbitrary ring contents, write pointers (with and
//! without the overflow bit) and ring memory sizes never panic, never read out
//! of bounds and never return more entries than the ring holds.
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::ih::{classify, IhRing};
use common::rng::{iterations, Rng};

#[test]
fn random_rings_and_pointers_never_panic() {
    let mut rng = Rng(0x001E_17DE_C0DE);
    let (mut entries, mut errors) = (0usize, 0usize);
    for _ in 0..iterations(2000) {
        let size = 1u32 << (6 + rng.below(9));
        let mut ring = IhRing::new(size).unwrap();
        let mem_len = if rng.chance(8) {
            rng.below(u64::from(size) * 2) as usize
        } else {
            size as usize
        };
        let mem: Vec<u8> = (0..mem_len).map(|_| rng.next() as u8).collect();
        for _ in 0..8 {
            let raw = match rng.below(3) {
                0 => rng.u32(),
                1 => rng.u32() | 1,
                _ => rng.below(u64::from(size)) as u32,
            };
            let w = ring.read_wptr(raw);
            assert!(w.wptr < size && w.wptr.is_multiple_of(16));
            assert!(ring.rptr() < size && ring.rptr().is_multiple_of(16));
            let pending = ring.pending_entries(w.wptr);
            assert!(pending < size / 16);
            let max = rng.below(80) as usize;
            match ring.drain(&mem, w.wptr, max) {
                Ok(got) => {
                    assert!(got.len() <= max && got.len() as u32 <= pending);
                    for e in &got {
                        assert!(e.src_id <= 0xFF && e.src_data <= 0x0FFF_FFFF);
                        let _ = classify(e);
                    }
                    entries += got.len();
                }
                Err(_) => errors += 1,
            }
        }
    }
    println!("ih fuzz: {entries} entries decoded, {errors} rejected buffers");
    assert!(entries > 0 && errors > 0);
}
