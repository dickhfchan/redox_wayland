//! ATOM BIOS (AtomBIOS) image parsing.
//!
//! Corresponds to Linux drivers/gpu/drm/amd/amdgpu/amdgpu_bios.c
//! (`check_atom_bios`) and atom.c (`amdgpu_atom_parse`, table lookups), with
//! layouts from drivers/gpu/drm/amd/include/atombios.h. All three are MIT.
//! This is a re-implementation from the structure definitions, not a copy,
//! except [`interp`], a port of atom.c that keeps AMD's MIT notice.

mod firmware_info;
pub mod interp;
mod rom;
mod strings;
mod tables;

pub use firmware_info::{
    AsicInitParams, FirmwareInfo, FirmwareVramUsage, DEFAULT_SCRATCH_BYTES, MAX_SCRATCH_BYTES,
};
pub use interp::{AtomHost, ExecError, Interpreter};
pub use rom::{AtomRomHeader, AtomSignature, TableHeader, VbiosImage};
pub use tables::{CommandTable, DataTable, MasterTable};

/// Indices into the master command table (ATOM_MASTER_LIST_OF_COMMAND_TABLES).
pub mod command {
    /// ASIC_Init: posts the GPU (memory controller, clocks).
    pub const ASIC_INIT: usize = 0;
    /// SetEngineClock.
    pub const SET_ENGINE_CLOCK: usize = 10;
    /// SetMemoryClock.
    pub const SET_MEMORY_CLOCK: usize = 11;
}

/// Indices into the master data table (ATOM_MASTER_LIST_OF_DATA_TABLES).
pub mod data {
    /// FirmwareInfo: reference/default clocks.
    pub const FIRMWARE_INFO: usize = 4;
    /// GPIO_I2C_Info: DDC/I2C lines for connectors.
    pub const GPIO_I2C_INFO: usize = 10;
    /// VRAM_UsageByFirmware: VRAM reserved by the VBIOS.
    pub const VRAM_USAGE_BY_FIRMWARE: usize = 11;
    /// GFX_Info: shader engine / CU configuration.
    pub const GFX_INFO: usize = 14;
    /// PowerPlayInfo: DPM states for SI DPM.
    pub const POWERPLAY_INFO: usize = 15;
    /// Object_Header: connector/encoder/router objects for display.
    pub const OBJECT_HEADER: usize = 22;
    /// IndirectIOAccess: the IIO methods the interpreter runs (atom.h ATOM_DATA_IIO_PTR).
    pub const INDIRECT_IO_ACCESS: usize = 23;
    /// VRAM_Info: memory type and MC settings.
    pub const VRAM_INFO: usize = 28;
    /// VoltageObjectInfo: voltage regulators.
    pub const VOLTAGE_OBJECT_INFO: usize = 32;
}
