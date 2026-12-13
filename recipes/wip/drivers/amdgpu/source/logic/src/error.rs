//! Errors for parsing untrusted device/firmware data.
use core::fmt;

/// Why a VBIOS image, ACPI table or similar blob was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    /// The buffer is shorter than the smallest valid structure.
    TooShort {
        /// Bytes needed.
        need: usize,
        /// Bytes available.
        have: usize,
    },
    /// A structure (named by `what`) would extend past the end of the data.
    OutOfBounds {
        /// Which structure.
        what: &'static str,
        /// Where it starts.
        offset: usize,
        /// How long it claims to be.
        len: usize,
    },
    /// The image does not start with the option-ROM signature 0x55 0xAA.
    BadRomSignature,
    /// The pointer at 0x48 to the ATOM ROM header is zero.
    NoAtomHeader,
    /// The ROM header signature is neither "ATOM" nor "MOTA".
    BadAtomSignature,
    /// The ROM header has no master command/data table.
    MissingMasterTable,
    /// A table's declared size is smaller than its own header.
    BadTableSize {
        /// Where the table starts.
        offset: usize,
        /// The size it declares.
        size: u16,
    },
    /// An ACPI table does not carry the expected signature.
    BadAcpiSignature,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort { need, have } => write!(f, "data too short: need {need}, have {have}"),
            Self::OutOfBounds { what, offset, len } => {
                write!(f, "{what} at {offset:#x} (+{len:#x}) runs past the end")
            }
            Self::BadRomSignature => f.write_str("no 0x55AA option ROM signature"),
            Self::NoAtomHeader => f.write_str("no ATOM ROM header pointer"),
            Self::BadAtomSignature => f.write_str("ROM header is not ATOM"),
            Self::MissingMasterTable => f.write_str("no ATOM master table"),
            Self::BadTableSize { offset, size } => {
                write!(f, "table at {offset:#x} declares impossible size {size}")
            }
            Self::BadAcpiSignature => f.write_str("wrong ACPI table signature"),
        }
    }
}
