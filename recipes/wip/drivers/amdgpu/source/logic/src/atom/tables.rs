//! ATOM master tables and the command/data tables they point to.
use super::rom::{table_header, TableHeader, VbiosImage};
use crate::bytes::{slice, u16_at, u8_at};
use crate::ParseError;

/// sizeof(ATOM_COMMON_TABLE_HEADER).
const COMMON_HEADER_LEN: usize = 4;
/// Command tables add a workspace and a parameter-space byte (atom.c ATOM_CT_CODE_PTR).
const COMMAND_HEADER_LEN: usize = 6;
/// atom.c ATOM_CT_PS_MASK.
const PS_MASK: u8 = 0x7f;

/// A master table: a common header followed by u16 offsets (0 = absent).
#[derive(Debug, Clone, Copy)]
pub struct MasterTable<'a> {
    entries: &'a [u8],
}

impl MasterTable<'_> {
    /// Number of entries in the list.
    pub fn len(&self) -> usize {
        self.entries.len() / 2
    }

    /// Whether the list is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The offset of table `index`, or `None` if absent or out of range.
    pub fn entry(&self, index: usize) -> Option<u16> {
        let at = index.checked_mul(2)?;
        u16_at(self.entries, at, "master table entry")
            .ok()
            .filter(|&off| off != 0)
    }
}

/// An ATOM command table: bytecode run by the ATOM interpreter.
#[derive(Debug, Clone, Copy)]
pub struct CommandTable<'a> {
    /// Offset in the image.
    pub offset: usize,
    /// Common header.
    pub header: TableHeader,
    /// Workspace size (dwords).
    pub workspace_size: u8,
    /// Parameter space size (dwords), flag bit masked off.
    pub parameter_space: u8,
    /// The bytecode.
    pub code: &'a [u8],
}

/// An ATOM data table.
#[derive(Debug, Clone, Copy)]
pub struct DataTable<'a> {
    /// Offset in the image.
    pub offset: usize,
    /// Common header.
    pub header: TableHeader,
    /// The whole table, header included.
    pub bytes: &'a [u8],
}

impl<'a> VbiosImage<'a> {
    /// The master command table.
    pub fn master_command_table(&self) -> Result<MasterTable<'a>, ParseError> {
        self.master(self.header.master_command_table)
    }

    /// The master data table.
    pub fn master_data_table(&self) -> Result<MasterTable<'a>, ParseError> {
        self.master(self.header.master_data_table)
    }

    /// Command table `index`, `None` if the VBIOS does not have it.
    pub fn command_table(&self, index: usize) -> Result<Option<CommandTable<'a>>, ParseError> {
        let Some(offset) = self.master_command_table()?.entry(index) else {
            return Ok(None);
        };
        let (offset, header, bytes) = self.table(offset, COMMAND_HEADER_LEN)?;
        Ok(Some(CommandTable {
            offset,
            header,
            workspace_size: u8_at(bytes, 4, "command table")?,
            parameter_space: u8_at(bytes, 5, "command table")? & PS_MASK,
            code: bytes.get(COMMAND_HEADER_LEN..).unwrap_or_default(),
        }))
    }

    /// Data table `index`, `None` if the VBIOS does not have it.
    pub fn data_table(&self, index: usize) -> Result<Option<DataTable<'a>>, ParseError> {
        let Some(offset) = self.master_data_table()?.entry(index) else {
            return Ok(None);
        };
        let (offset, header, bytes) = self.table(offset, COMMON_HEADER_LEN)?;
        Ok(Some(DataTable {
            offset,
            header,
            bytes,
        }))
    }

    fn master(&self, offset: u16) -> Result<MasterTable<'a>, ParseError> {
        if offset == 0 {
            return Err(ParseError::MissingMasterTable);
        }
        let (_, _, bytes) = self.table(offset, COMMON_HEADER_LEN)?;
        let entries = bytes.get(COMMON_HEADER_LEN..).unwrap_or_default();
        Ok(MasterTable { entries })
    }

    /// A table at `offset` whose declared size is at least `min_len` and fits the image.
    fn table(
        &self,
        offset: u16,
        min_len: usize,
    ) -> Result<(usize, TableHeader, &'a [u8]), ParseError> {
        let offset = usize::from(offset);
        let header = table_header(self.data, offset)?;
        let size = header.structure_size;
        if usize::from(size) < min_len {
            return Err(ParseError::BadTableSize { offset, size });
        }
        let bytes = slice(self.data, offset, usize::from(size), "ATOM table")?;
        Ok((offset, header, bytes))
    }
}
