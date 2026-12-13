//! GPU memory management (M2): the page-range allocator used for VRAM and
//! the GTT aperture, and the VRAM reservations made before it is used.
mod range;
mod request;
pub mod vram;
pub mod vram_test;

pub use range::{AllocId, RangeAllocator};
pub use request::{AllocError, AllocRequest, Extent, Usage, PAGE_SHIFT, PAGE_SIZE};
