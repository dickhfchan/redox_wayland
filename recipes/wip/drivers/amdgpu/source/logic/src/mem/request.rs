//! Allocation requests, errors and accounting for [`super::RangeAllocator`].

/// The allocator's granule: one 4 KiB GPU page (`AMDGPU_GPU_PAGE_SIZE`).
pub const PAGE_SIZE: u64 = 4096;
/// log2 of [`PAGE_SIZE`].
pub const PAGE_SHIFT: u32 = 12;

/// Why an allocation, reservation or free was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocError {
    /// A size of zero pages or bytes.
    ZeroSize,
    /// Alignment is zero or not a power of two.
    BadAlignment,
    /// A size or range end does not fit in 64 bits.
    Overflow,
    /// The range or limit lies (partly) outside the managed space.
    OutOfRange,
    /// Not enough free space (of the requested shape).
    NoSpace,
    /// A reservation overlaps memory that is not free.
    Overlap,
    /// The id does not name a live allocation.
    UnknownAllocation,
}

/// What to allocate, in pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocRequest {
    /// Number of pages (non-zero).
    pub pages: u64,
    /// Alignment of every extent's start, in pages (a power of two).
    pub align_pages: u64,
    /// One extent (`AMDGPU_GEM_CREATE_VRAM_CONTIGUOUS`, page tables, rings)
    /// instead of as many as needed.
    pub contiguous: bool,
    /// Prefer the end of the space (TTM_PL_FLAG_TOPDOWN), to keep the
    /// CPU-visible window free for BOs that need it.
    pub top_down: bool,
    /// Exclusive upper bound in pages (TTM `lpfn`), e.g. the CPU-visible
    /// window for `AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED`. `None`: anywhere.
    pub limit_pages: Option<u64>,
}

impl AllocRequest {
    /// `pages` pages, page-aligned, scattered, bottom-up, anywhere.
    pub const fn pages(pages: u64) -> Self {
        Self {
            pages,
            align_pages: 1,
            contiguous: false,
            top_down: false,
            limit_pages: None,
        }
    }

    /// A request for `size` bytes aligned to `align` bytes (0: page),
    /// rounded up to whole pages as amdgpu_bo_create does.
    pub fn from_bytes(size: u64, align: u64) -> Result<Self, AllocError> {
        if size == 0 {
            return Err(AllocError::ZeroSize);
        }
        if align != 0 && !align.is_power_of_two() {
            return Err(AllocError::BadAlignment);
        }
        let pages = size.div_ceil(PAGE_SIZE);
        if pages.checked_mul(PAGE_SIZE).is_none() {
            return Err(AllocError::Overflow);
        }
        Ok(Self {
            align_pages: align.div_ceil(PAGE_SIZE).max(1),
            ..Self::pages(pages)
        })
    }
}

/// A run of pages: `start .. start + pages`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    /// First page.
    pub start: u64,
    /// Number of pages.
    pub pages: u64,
}

impl Extent {
    /// One past the last page.
    pub const fn end(&self) -> u64 {
        self.start + self.pages
    }

    /// Pages of this extent below page `limit`.
    pub fn pages_below(&self, limit: u64) -> u64 {
        self.end().min(limit).saturating_sub(self.start)
    }
}

/// Usage counters, like amdgpu_vram_mgr's `usage` / `vis_usage`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// Pages managed.
    pub total_pages: u64,
    /// Pages in the CPU-visible window (`0 .. visible_pages`).
    pub visible_pages: u64,
    /// Pages allocated or reserved.
    pub used_pages: u64,
    /// Of those, pages inside the visible window.
    pub visible_used_pages: u64,
    /// Of `used_pages`, pages held by reservations.
    pub reserved_pages: u64,
    /// Pages free.
    pub free_pages: u64,
    /// Largest free extent.
    pub largest_free_pages: u64,
}

impl Usage {
    /// [`Self::used_pages`] in bytes.
    pub const fn used_bytes(&self) -> u64 {
        self.used_pages * PAGE_SIZE
    }

    /// [`Self::visible_used_pages`] in bytes.
    pub const fn visible_used_bytes(&self) -> u64 {
        self.visible_used_pages * PAGE_SIZE
    }
}
