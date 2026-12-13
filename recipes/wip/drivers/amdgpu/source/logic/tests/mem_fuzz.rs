//! Range allocator under random operation sequences (M2): no panics, no
//! overlapping extents, accounting always equal to the live extents.
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::mem::{AllocId, AllocRequest, RangeAllocator};
use common::rng::{iterations, Rng};

fn random_request(rng: &mut Rng, total: u64) -> AllocRequest {
    AllocRequest {
        pages: rng.below(total / 4 + 2),
        align_pages: if rng.chance(10) {
            rng.below(40)
        } else {
            1 << rng.below(6)
        },
        contiguous: rng.chance(2),
        top_down: rng.chance(3),
        limit_pages: if rng.chance(4) {
            Some(rng.below(total + 8))
        } else {
            None
        },
    }
}

fn check_invariants(a: &RangeAllocator, live: &[AllocId], total: u64, visible: u64) {
    let mut all: Vec<(u64, u64)> = Vec::new();
    for id in live {
        for e in a.extents(*id).expect("live allocation") {
            assert!(e.pages > 0);
            assert!(e.start + e.pages <= total);
            all.push((e.start, e.start + e.pages));
        }
    }
    all.sort_unstable();
    for w in all.windows(2) {
        assert!(w[0].1 <= w[1].0, "overlap {:?} {:?}", w[0], w[1]);
    }
    let used: u64 = all.iter().map(|(s, e)| e - s).sum();
    let vis: u64 = all
        .iter()
        .map(|(s, e)| e.min(&visible).saturating_sub(*s))
        .sum();
    let u = a.usage();
    assert_eq!(u.used_pages, used);
    assert_eq!(u.visible_used_pages, vis);
    assert_eq!(u.free_pages, total - used);
    assert!(u.largest_free_pages <= u.free_pages);
}

#[test]
fn random_operations_keep_the_allocator_consistent() {
    let mut rng = Rng(0x00A1_1CA7_E50F_F00D);
    let (mut ok, mut err) = (0usize, 0usize);
    for _ in 0..iterations(300) {
        let total = 1 + rng.below(512);
        let visible = rng.below(total + 1);
        let mut a = RangeAllocator::new(total, visible).unwrap();
        let mut live: Vec<AllocId> = Vec::new();
        for _ in 0..60 {
            let r = match rng.below(5) {
                0 if !live.is_empty() => {
                    let i = rng.below(live.len() as u64) as usize;
                    a.free(live.swap_remove(i)).map(|()| None)
                }
                1 => a.reserve(rng.below(total + 4), rng.below(16)).map(Some),
                _ => a.alloc(&random_request(&mut rng, total)).map(Some),
            };
            match r {
                Ok(Some(id)) => {
                    live.push(id);
                    ok += 1;
                }
                Ok(None) => ok += 1,
                Err(_) => err += 1,
            }
            check_invariants(&a, &live, total, visible);
        }
        for id in live.drain(..) {
            a.free(id).unwrap();
        }
        assert_eq!(a.free_extent_count(), 1, "everything merges back");
    }
    println!("allocator fuzz: {ok} ok, {err} err");
    assert!(ok > 0 && err > 0);
}
