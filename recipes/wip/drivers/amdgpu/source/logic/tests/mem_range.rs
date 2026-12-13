//! VRAM/GTT range allocator (M2): page granularity, alignment, contiguous
//! vs scattered requests, reservations, free + merge, accounting.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::mem::{AllocError, AllocRequest, Extent, RangeAllocator, PAGE_SIZE};

const MIB: u64 = 1 << 20;

fn pages(n: u64) -> AllocRequest {
    AllocRequest::pages(n)
}

fn contiguous(n: u64, align: u64) -> AllocRequest {
    AllocRequest {
        align_pages: align,
        contiguous: true,
        ..AllocRequest::pages(n)
    }
}

#[test]
fn rejects_empty_or_inconsistent_managers() {
    assert_eq!(RangeAllocator::new(0, 0).err(), Some(AllocError::ZeroSize));
    let a = RangeAllocator::new(16, 64).unwrap();
    assert_eq!(a.usage().visible_pages, 16, "visible is clamped to total");
}

#[test]
fn byte_requests_round_up_to_pages_and_validate() {
    let r = AllocRequest::from_bytes(1, 0).unwrap();
    assert_eq!((r.pages, r.align_pages), (1, 1));
    let r = AllocRequest::from_bytes(PAGE_SIZE + 1, 64 * 1024).unwrap();
    assert_eq!((r.pages, r.align_pages), (2, 16));
    let r = AllocRequest::from_bytes(PAGE_SIZE, 1).unwrap();
    assert_eq!(r.align_pages, 1, "sub-page alignment becomes one page");
    assert_eq!(
        AllocRequest::from_bytes(0, 0).err(),
        Some(AllocError::ZeroSize)
    );
    assert_eq!(
        AllocRequest::from_bytes(u64::MAX, 0).err(),
        Some(AllocError::Overflow)
    );
    assert_eq!(
        AllocRequest::from_bytes(PAGE_SIZE, 3 * PAGE_SIZE).err(),
        Some(AllocError::BadAlignment)
    );
}

#[test]
fn requests_are_validated() {
    let mut a = RangeAllocator::new(1024, 1024).unwrap();
    assert_eq!(a.alloc(&pages(0)).err(), Some(AllocError::ZeroSize));
    assert_eq!(
        a.alloc(&contiguous(1, 0)).err(),
        Some(AllocError::BadAlignment)
    );
    assert_eq!(
        a.alloc(&contiguous(1, 6)).err(),
        Some(AllocError::BadAlignment)
    );
    assert_eq!(a.alloc(&pages(1025)).err(), Some(AllocError::NoSpace));
    assert_eq!(a.alloc(&pages(u64::MAX)).err(), Some(AllocError::NoSpace));
    assert_eq!(a.usage().used_pages, 0, "failed requests leave no trace");
}

#[test]
fn contiguous_allocation_is_aligned_and_first_fit() {
    let mut a = RangeAllocator::new(1024, 1024).unwrap();
    let x = a.alloc(&contiguous(3, 1)).unwrap();
    assert_eq!(a.extents(x).unwrap(), &[Extent { start: 0, pages: 3 }]);
    let y = a.alloc(&contiguous(4, 16)).unwrap();
    assert_eq!(
        a.extents(y).unwrap(),
        &[Extent {
            start: 16,
            pages: 4
        }]
    );
    // The hole 3..16 is still usable.
    let z = a.alloc(&contiguous(13, 1)).unwrap();
    assert_eq!(
        a.extents(z).unwrap(),
        &[Extent {
            start: 3,
            pages: 13
        }]
    );
    assert_eq!(a.usage().used_pages, 20);
}

#[test]
fn top_down_allocations_come_from_the_end() {
    let mut a = RangeAllocator::new(1000, 1000).unwrap();
    let req = AllocRequest {
        top_down: true,
        ..contiguous(10, 8)
    };
    let x = a.alloc(&req).unwrap();
    assert_eq!(
        a.extents(x).unwrap(),
        &[Extent {
            start: 984,
            pages: 10
        }]
    );
}

#[test]
fn limit_keeps_allocations_in_the_visible_window() {
    let mut a = RangeAllocator::new(1024, 256).unwrap();
    a.reserve(0, 250).unwrap();
    let req = AllocRequest {
        limit_pages: Some(256),
        ..contiguous(8, 1)
    };
    assert_eq!(a.alloc(&req).err(), Some(AllocError::NoSpace));
    let req = AllocRequest {
        limit_pages: Some(256),
        ..contiguous(6, 1)
    };
    let x = a.alloc(&req).unwrap();
    assert_eq!(
        a.extents(x).unwrap(),
        &[Extent {
            start: 250,
            pages: 6
        }]
    );
    let bad = AllocRequest {
        limit_pages: Some(2048),
        ..contiguous(1, 1)
    };
    assert_eq!(a.alloc(&bad).err(), Some(AllocError::OutOfRange));
}

#[test]
fn scattered_requests_use_several_holes() {
    let mut a = RangeAllocator::new(64, 64).unwrap();
    let blockers: Vec<_> = (0..4)
        .map(|_| a.alloc(&contiguous(8, 1)).unwrap())
        .collect();
    // Free 0..8 and 16..24, leaving two 8-page holes plus 32..64.
    a.free(blockers[0]).unwrap();
    a.free(blockers[2]).unwrap();
    assert_eq!(a.alloc(&contiguous(40, 1)).err(), Some(AllocError::NoSpace));
    let s = a.alloc(&pages(40)).unwrap();
    assert_eq!(
        a.extents(s).unwrap(),
        &[
            Extent { start: 0, pages: 8 },
            Extent {
                start: 16,
                pages: 8
            },
            Extent {
                start: 32,
                pages: 24
            },
        ]
    );
    assert_eq!(a.usage().free_pages, 8);
}

#[test]
fn scattered_pieces_respect_alignment() {
    let mut a = RangeAllocator::new(64, 64).unwrap();
    a.reserve(0, 3).unwrap();
    let req = AllocRequest {
        align_pages: 4,
        ..pages(6)
    };
    let s = a.alloc(&req).unwrap();
    for e in a.extents(s).unwrap() {
        assert_eq!(e.start % 4, 0, "{e:?}");
    }
    assert_eq!(
        a.extents(s).unwrap().iter().map(|e| e.pages).sum::<u64>(),
        6
    );
}

#[test]
fn failed_scattered_request_rolls_back() {
    let mut a = RangeAllocator::new(32, 32).unwrap();
    a.reserve(8, 8).unwrap();
    let before = a.usage();
    assert_eq!(a.alloc(&pages(25)).err(), Some(AllocError::NoSpace));
    assert_eq!(a.usage(), before);
    assert_eq!(a.free_extent_count(), 2);
}

#[test]
fn reservations_must_be_free_and_in_range() {
    let mut a = RangeAllocator::new(1024, 1024).unwrap();
    let r = a.reserve(0, 2304).err();
    assert_eq!(r, Some(AllocError::OutOfRange));
    let fw = a.reserve(0, 16).unwrap();
    assert_eq!(a.reserve(8, 16).err(), Some(AllocError::Overlap));
    assert_eq!(a.reserve(1020, 8).err(), Some(AllocError::OutOfRange));
    assert_eq!(a.reserve(u64::MAX, 2).err(), Some(AllocError::Overflow));
    assert_eq!(a.reserve(5, 0).err(), Some(AllocError::ZeroSize));
    let x = a.alloc(&contiguous(1, 1)).unwrap();
    assert_eq!(
        a.extents(x).unwrap()[0].start,
        16,
        "never inside a reservation"
    );
    assert_eq!(a.usage().reserved_pages, 16);
    a.free(fw).unwrap();
    assert_eq!(a.usage().reserved_pages, 0);
}

#[test]
fn free_merges_neighbours_and_rejects_unknown_ids() {
    let mut a = RangeAllocator::new(30, 30).unwrap();
    let ids: Vec<_> = (0..3)
        .map(|_| a.alloc(&contiguous(10, 1)).unwrap())
        .collect();
    a.free(ids[0]).unwrap();
    a.free(ids[2]).unwrap();
    assert_eq!(a.free_extent_count(), 2);
    a.free(ids[1]).unwrap();
    assert_eq!(a.free_extent_count(), 1);
    assert_eq!(a.usage().largest_free_pages, 30);
    assert_eq!(a.free(ids[1]).err(), Some(AllocError::UnknownAllocation));
}

#[test]
fn visible_usage_counts_only_pages_below_the_aperture() {
    let vram = 2048 * MIB / PAGE_SIZE;
    let visible = 256 * MIB / PAGE_SIZE;
    let mut a = RangeAllocator::new(vram, visible).unwrap();
    // Straddle the end of the visible window by 10 pages each side.
    a.reserve(visible - 10, 20).unwrap();
    let u = a.usage();
    assert_eq!((u.used_pages, u.visible_used_pages), (20, 10));
    assert_eq!(u.total_pages, vram);
    assert_eq!(u.free_pages, vram - 20);
    assert_eq!(u.used_bytes(), 20 * PAGE_SIZE);
    assert_eq!(u.visible_used_bytes(), 10 * PAGE_SIZE);
}

#[test]
fn whole_space_can_be_used_and_returned() {
    let mut a = RangeAllocator::new(8, 8).unwrap();
    let x = a.alloc(&contiguous(8, 8)).unwrap();
    assert_eq!(a.alloc(&pages(1)).err(), Some(AllocError::NoSpace));
    a.free(x).unwrap();
    assert_eq!(a.usage().largest_free_pages, 8);
}

#[test]
fn managers_whose_byte_size_overflows_are_rejected() {
    let r = RangeAllocator::new(u64::MAX / PAGE_SIZE + 1, 0);
    assert_eq!(r.err(), Some(AllocError::Overflow));
    assert!(RangeAllocator::new(u64::MAX / PAGE_SIZE, 0).is_ok());
}
