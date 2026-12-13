//! Pure, host-testable logic for the Redox amdgpu driver.
//!
//! Everything here treats its input (VBIOS images, ACPI tables, later firmware
//! blobs and ioctl payloads) as untrusted: all reads are bounds-checked and
//! malformed data becomes a [`ParseError`], never a panic.
#![no_std]

pub mod atom;
mod bytes;
mod error;
pub mod pci_ids;
pub mod vfct;

pub use error::ParseError;
