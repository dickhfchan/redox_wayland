//! CPU-visible VRAM kept back for page directories and page tables.
//!
//! The daemon writes them through BAR0, so they must lie in the CPU-visible
//! window, which BOs fill (256 MiB on a Mac Pro 2013). A BO that finds it
//! full goes to system memory; Linux evicts BOs instead (TTM), which amdgpud
//! does not do. Without memory of their own the tables of a new client, or
//! of a new mapping, then have nowhere to go and GEM_VA fails.
use super::setup::{McSetup, VramBo};
use crate::mem::{AllocError, AllocRequest, RangeAllocator, Usage, PAGE_SHIFT, PAGE_SIZE};

/// Most the pool takes: for each of the 15 client VMIDs a 128 KiB page
/// directory and about 250 page tables of 8 KiB (4 MiB of address space
/// each). The desktop's clients were seen with up to 78.
const POOL_MAX: u64 = 32 << 20;
/// The pool's part of a small visible window: one in this many.
const POOL_SHARE: u64 = 8;

/// Bytes kept back for tables out of `visible_bytes` of CPU-visible VRAM.
pub const fn pool_bytes(visible_bytes: u64) -> u64 {
    let share = visible_bytes / POOL_SHARE / PAGE_SIZE * PAGE_SIZE;
    if share < POOL_MAX {
        share
    } else {
        POOL_MAX
    }
}

/// The reserved range and what is free in it.
#[derive(Debug)]
pub(super) struct TablePool {
    /// VRAM offset of its first page.
    offset: u64,
    pages: RangeAllocator,
}

/// A page directory or page table. Give it back with
/// [`McSetup::free_table`]: its id may belong to the pool, not to
/// [`McSetup::vram`].
#[derive(Debug, PartialEq, Eq)]
pub struct TableBo {
    bo: VramBo,
    pooled: bool,
}

impl TableBo {
    /// Where it is.
    pub const fn bo(&self) -> &VramBo {
        &self.bo
    }

    /// Whether it lies in the pool.
    pub const fn is_pooled(&self) -> bool {
        self.pooled
    }
}

impl McSetup {
    /// Keep [`pool_bytes`] back for tables, at the end of the visible
    /// window. Does nothing the second time.
    pub fn reserve_tables(&mut self) -> Result<(), AllocError> {
        if self.tables.is_some() {
            return Ok(());
        }
        let bytes = pool_bytes(self.layout.visible_vram_size);
        let pages = RangeAllocator::new(bytes >> PAGE_SHIFT, bytes >> PAGE_SHIFT)?;
        let offset = self.alloc_visible_top(bytes)?.offset;
        self.tables = Some(TablePool { offset, pages });
        Ok(())
    }

    /// `bytes` (rounded up to pages) for a page directory or page table:
    /// from the pool, or from the rest of the visible window when that is
    /// full. Not cleared.
    pub fn alloc_table(&mut self, bytes: u64) -> Result<TableBo, AllocError> {
        match self.alloc_pooled(bytes) {
            Err(AllocError::NoSpace) => {
                let bo = self.alloc_visible(bytes)?;
                Ok(TableBo { bo, pooled: false })
            }
            r => r,
        }
    }

    fn alloc_pooled(&mut self, bytes: u64) -> Result<TableBo, AllocError> {
        let vram_start = self.layout.vram_start;
        let pool = self.tables.as_mut().ok_or(AllocError::NoSpace)?;
        let mut req = AllocRequest::from_bytes(bytes, PAGE_SIZE)?;
        req.contiguous = true;
        let id = pool.pages.alloc(&req)?;
        let first = pool.pages.extents(id).and_then(|e| e.first()).copied();
        let Some(first) = first else {
            let _ = pool.pages.free(id);
            return Err(AllocError::NoSpace);
        };
        let offset = pool.offset + first.start * PAGE_SIZE;
        let bo = VramBo {
            id,
            offset,
            bytes: req.pages * PAGE_SIZE,
            mc_addr: vram_start + offset,
        };
        Ok(TableBo { bo, pooled: true })
    }

    /// Give a table back.
    pub fn free_table(&mut self, table: TableBo) -> Result<(), AllocError> {
        match &mut self.tables {
            Some(pool) if table.pooled => pool.pages.free(table.bo.id),
            _ if table.pooled => Err(AllocError::UnknownAllocation),
            _ => self.vram.free(table.bo.id),
        }
    }

    /// The pool's counters (all zero without a pool). [`McSetup::vram`]
    /// counts the whole pool as used.
    pub fn table_usage(&self) -> Usage {
        self.tables
            .as_ref()
            .map_or_else(Usage::default, |p| p.pages.usage())
    }
}
