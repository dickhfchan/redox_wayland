//! Page-granular range allocator for VRAM and the GART/GTT aperture.
//!
//! The role of amdgpu_vram_mgr.c (drm_buddy) and amdgpu_gtt_mgr.c (drm_mm)
//! in Linux amdgpu (MIT), but an interval design: free space is a sorted map
//! of extents, allocation is first fit (or last fit for top-down), freeing
//! merges neighbours. See PLAN.md (M2) for why not a buddy allocator.
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use super::request::{AllocError, AllocRequest, Extent, Usage, PAGE_SIZE};

/// Names a live allocation or reservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AllocId(u64);

#[derive(Debug)]
struct Allocation {
    extents: Vec<Extent>,
    reserved: bool,
}

/// Manages `total` pages, the first `visible` of which the CPU can reach.
#[derive(Debug)]
pub struct RangeAllocator {
    total: u64,
    visible: u64,
    /// Free extents: start page -> length in pages. Never adjacent.
    free: BTreeMap<u64, u64>,
    allocs: BTreeMap<AllocId, Allocation>,
    next_id: u64,
    used: u64,
    visible_used: u64,
    reserved: u64,
}

fn align_up(x: u64, align: u64) -> Option<u64> {
    Some(x.checked_add(align - 1)? & !(align - 1))
}

/// Where in the free extent `[s, e)` a piece of at most `want` pages with
/// an aligned start goes: lowest place, or highest for `top_down`.
fn place(s: u64, e: u64, want: u64, align: u64, top_down: bool) -> Option<Extent> {
    let lo = align_up(s, align)?;
    if lo >= e {
        return None;
    }
    let pages = want.min(e - lo);
    let start = if top_down {
        // e - pages >= lo and lo is aligned, so this stays >= lo.
        (e - pages) & !(align - 1)
    } else {
        lo
    };
    Some(Extent { start, pages })
}

impl RangeAllocator {
    /// A manager for `total_pages` pages; `visible_pages` is clamped to it.
    pub fn new(total_pages: u64, visible_pages: u64) -> Result<Self, AllocError> {
        if total_pages == 0 {
            return Err(AllocError::ZeroSize);
        }
        if total_pages.checked_mul(PAGE_SIZE).is_none() {
            return Err(AllocError::Overflow);
        }
        let mut free = BTreeMap::new();
        free.insert(0, total_pages);
        Ok(Self {
            total: total_pages,
            visible: visible_pages.min(total_pages),
            free,
            allocs: BTreeMap::new(),
            next_id: 0,
            used: 0,
            visible_used: 0,
            reserved: 0,
        })
    }

    /// Allocate per `req`. On error nothing changes.
    pub fn alloc(&mut self, req: &AllocRequest) -> Result<AllocId, AllocError> {
        if req.pages == 0 {
            return Err(AllocError::ZeroSize);
        }
        if !req.align_pages.is_power_of_two() {
            return Err(AllocError::BadAlignment);
        }
        let limit = req.limit_pages.unwrap_or(self.total);
        if limit > self.total {
            return Err(AllocError::OutOfRange);
        }
        if req.pages > limit || req.pages > self.total - self.used {
            return Err(AllocError::NoSpace);
        }
        let plan = self.plan(req, limit).ok_or(AllocError::NoSpace)?;
        Ok(self.commit(plan, false))
    }

    /// Mark pages `start .. start + pages` as used (firmware, stolen VGA
    /// memory, ...). They must all be free.
    pub fn reserve(&mut self, start: u64, pages: u64) -> Result<AllocId, AllocError> {
        if pages == 0 {
            return Err(AllocError::ZeroSize);
        }
        let end = start.checked_add(pages).ok_or(AllocError::Overflow)?;
        if end > self.total {
            return Err(AllocError::OutOfRange);
        }
        let covered = self
            .free
            .range(..=start)
            .next_back()
            .is_some_and(|(s, l)| s + l >= end);
        if !covered {
            return Err(AllocError::Overlap);
        }
        Ok(self.commit(alloc::vec![Extent { start, pages }], true))
    }

    /// Return an allocation or reservation to the free space.
    pub fn free(&mut self, id: AllocId) -> Result<(), AllocError> {
        let a = self
            .allocs
            .remove(&id)
            .ok_or(AllocError::UnknownAllocation)?;
        for e in &a.extents {
            self.used -= e.pages;
            self.visible_used -= e.pages_below(self.visible);
            if a.reserved {
                self.reserved -= e.pages;
            }
            self.insert_free(*e);
        }
        Ok(())
    }

    /// The extents of a live allocation, in address order.
    pub fn extents(&self, id: AllocId) -> Option<&[Extent]> {
        self.allocs.get(&id).map(|a| a.extents.as_slice())
    }

    /// Current usage counters.
    pub fn usage(&self) -> Usage {
        Usage {
            total_pages: self.total,
            visible_pages: self.visible,
            used_pages: self.used,
            visible_used_pages: self.visible_used,
            reserved_pages: self.reserved,
            free_pages: self.total - self.used,
            largest_free_pages: self.free.values().copied().max().unwrap_or(0),
        }
    }

    /// The free extents, in address order.
    pub fn free_extents(&self) -> Vec<Extent> {
        self.free
            .iter()
            .map(|(&start, &pages)| Extent { start, pages })
            .collect()
    }

    /// Number of free extents (1 when nothing is allocated).
    pub fn free_extent_count(&self) -> usize {
        self.free.len()
    }

    /// Choose the extents for `req` below `limit` without changing anything.
    fn plan(&self, req: &AllocRequest, limit: u64) -> Option<Vec<Extent>> {
        let mut pieces = Vec::new();
        let mut remaining = req.pages;
        let holes = self
            .free
            .range(..limit)
            .map(|(s, l)| (*s, (s + l).min(limit)));
        let mut visit = |(s, e): (u64, u64)| {
            let want = if req.contiguous { req.pages } else { remaining };
            match place(s, e, want, req.align_pages, req.top_down) {
                Some(p) if !req.contiguous || p.pages == req.pages => {
                    remaining -= p.pages;
                    pieces.push(p);
                    remaining == 0
                }
                _ => false,
            }
        };
        let done = if req.top_down {
            holes.rev().any(&mut visit)
        } else {
            holes.into_iter().any(&mut visit)
        };
        if !done {
            return None;
        }
        pieces.sort_unstable_by_key(|p| p.start);
        Some(pieces)
    }

    fn commit(&mut self, extents: Vec<Extent>, reserved: bool) -> AllocId {
        for e in &extents {
            self.carve(*e);
            self.used += e.pages;
            self.visible_used += e.pages_below(self.visible);
            if reserved {
                self.reserved += e.pages;
            }
        }
        let id = AllocId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        self.allocs.insert(id, Allocation { extents, reserved });
        id
    }

    /// Remove `piece` (inside one free extent) from the free map.
    fn carve(&mut self, piece: Extent) {
        let Some((&s, &l)) = self.free.range(..=piece.start).next_back() else {
            return;
        };
        self.free.remove(&s);
        if piece.start > s {
            self.free.insert(s, piece.start - s);
        }
        if s + l > piece.end() {
            self.free.insert(piece.end(), s + l - piece.end());
        }
    }

    /// Add `e` back, merging with the free extents on either side.
    fn insert_free(&mut self, e: Extent) {
        let (mut start, mut pages) = (e.start, e.pages);
        if let Some((&s, &l)) = self.free.range(..start).next_back() {
            if s + l == start {
                self.free.remove(&s);
                start = s;
                pages += l;
            }
        }
        if let Some(next) = self.free.remove(&(start + pages)) {
            pages += next;
        }
        self.free.insert(start, pages);
    }
}
