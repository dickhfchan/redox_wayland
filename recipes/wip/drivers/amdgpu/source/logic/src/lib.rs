//! Pure, host-testable logic for the Redox amdgpu driver.
//!
//! Everything here treats its input (VBIOS images, ACPI tables, ring and
//! writeback contents, ioctl arguments) as untrusted: all reads are
//! bounds-checked and malformed data becomes an error, never a panic. The
//! ATOM bytecode interpreter ([`atom::interp`]) applies the same rule to
//! VBIOS bytecode.
#![no_std]

extern crate alloc;

pub mod atom;
mod bytes;
pub mod display;
mod error;
pub mod fence;
pub mod gem;
pub mod gfx;
pub mod gmc;
pub mod ih;
pub mod marshal;
pub mod mem;
pub mod pci_ids;
mod reg;
pub mod rom_bar;
pub mod sdma;
pub mod sgpages;
pub mod si;
pub mod step;
pub mod uapi;
pub mod ucode;
pub mod vfct;
pub mod vm;

pub use error::ParseError;
pub use reg::{RegWrite, ADDR_BITS};
