//! Pure, host-testable logic for the Redox amdgpu driver.
//!
//! Everything here treats its input (VBIOS images, ACPI tables, later firmware
//! blobs and ioctl payloads) as untrusted: all reads are bounds-checked and
//! malformed data becomes a [`ParseError`], never a panic. The ATOM bytecode
//! interpreter ([`atom::interp`]) applies the same rule to VBIOS bytecode.
#![no_std]

extern crate alloc;

pub mod atom;
mod bytes;
mod error;
pub mod pci_ids;
pub mod si;
pub mod vfct;

pub use error::ParseError;
