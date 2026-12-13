//! FirmwareInfo data table and the ASIC_Init parameters derived from it.
//!
//! Layouts from ATOM_FIRMWARE_INFO (v1.x) and ATOM_FIRMWARE_INFO_V2_x in
//! Linux drivers/gpu/drm/amd/include/atombios.h (MIT); the fields used and
//! their meaning follow `amdgpu_atom_asic_init` (atom.c) and
//! `amdgpu_atombios_get_clock_info` (amdgpu_atombios.c), both MIT.
use super::data;
use super::rom::VbiosImage;
use super::tables::DataTable;
use crate::bytes::{u16_at, u32_at};
use crate::ParseError;

/// Every FirmwareInfo revision (1.0 .. 2.2) is at least this long: the
/// fields below up to usReferenceClock sit at the same offsets in all of them.
const MIN_LEN: usize = 84;

/// The FirmwareInfo fields the driver needs at M0. Clocks are in 10 kHz units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareInfo {
    /// ucTableFormatRevision.
    pub format_revision: u8,
    /// ucTableContentRevision.
    pub content_revision: u8,
    /// ulFirmwareRevision.
    pub firmware_revision: u32,
    /// ulDefaultEngineClock (boot sclk).
    pub default_engine_clock: u32,
    /// ulDefaultMemoryClock (boot mclk).
    pub default_memory_clock: u32,
    /// ulMaxPixelClockPLL_Output.
    pub max_pixel_clock_pll_output: u32,
    /// usMinPixelClockPLL_Input.
    pub min_pixel_clock_pll_input: u16,
    /// usMaxPixelClockPLL_Input.
    pub max_pixel_clock_pll_input: u16,
    /// usFirmwareCapability (bit field).
    pub firmware_capability: u16,
    /// usReferenceClock (v1.x) / usCoreReferenceClock (v2.x): the crystal.
    pub reference_clock: u16,
}

impl FirmwareInfo {
    /// Decode a FirmwareInfo data table.
    pub fn parse(table: &DataTable<'_>) -> Result<Self, ParseError> {
        let b = table.bytes;
        if b.len() < MIN_LEN {
            return Err(ParseError::TooShort {
                need: MIN_LEN,
                have: b.len(),
            });
        }
        Ok(Self {
            format_revision: table.header.format_revision,
            content_revision: table.header.content_revision,
            firmware_revision: u32_at(b, 4, "FirmwareInfo")?,
            default_engine_clock: u32_at(b, 8, "FirmwareInfo")?,
            default_memory_clock: u32_at(b, 12, "FirmwareInfo")?,
            max_pixel_clock_pll_output: u32_at(b, 32, "FirmwareInfo")?,
            min_pixel_clock_pll_input: u16_at(b, 74, "FirmwareInfo")?,
            max_pixel_clock_pll_input: u16_at(b, 76, "FirmwareInfo")?,
            firmware_capability: u16_at(b, 80, "FirmwareInfo")?,
            reference_clock: u16_at(b, 82, "FirmwareInfo")?,
        })
    }
}

/// ASIC_INIT_PARAMETERS: the boot clocks ASIC_Init programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsicInitParams {
    /// ulDefaultEngineClock, 10 kHz units.
    pub engine_clock: u32,
    /// ulDefaultMemoryClock, 10 kHz units.
    pub memory_clock: u32,
}

impl AsicInitParams {
    /// Dwords of parameter space `amdgpu_atom_asic_init` hands to the table.
    pub const PS_DWORDS: usize = 16;

    /// The parameters from FirmwareInfo; `None` if either clock is zero
    /// (Linux then refuses to run ASIC_Init).
    pub fn from_firmware_info(info: &FirmwareInfo) -> Option<Self> {
        if info.default_engine_clock == 0 || info.default_memory_clock == 0 {
            return None;
        }
        Some(Self {
            engine_clock: info.default_engine_clock,
            memory_clock: info.default_memory_clock,
        })
    }

    /// The parameter space: sclk in dword 0, mclk in dword 1, rest zero.
    pub fn parameter_space(&self) -> [u32; Self::PS_DWORDS] {
        let mut ps = [0; Self::PS_DWORDS];
        ps[0] = self.engine_clock;
        ps[1] = self.memory_clock;
        ps
    }
}

/// ATOM_FIRMWARE_VRAM_RESERVE_INFO[0] of the VRAM_UsageByFirmware table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareVramUsage {
    /// ulStartAddrUsedByFirmware (top two bits are operation flags).
    pub start_address: u32,
    /// usFirmwareUseInKb.
    pub size_kb: u16,
}

/// ATOM_VRAM_OPERATION_FLAGS_MASK / _SHIFT and the SR-IOV reservation value.
const VRAM_FLAGS_MASK: u32 = 0xC000_0000;
const VRAM_FLAGS_SHIFT: u32 = 30;
const VRAM_SRIOV_MSG_SHARE: u32 = 2;
/// Scratch size when the VBIOS does not ask for one (amdgpu: 20 KiB).
pub const DEFAULT_SCRATCH_BYTES: usize = 20 * 1024;
/// Upper bound on the scratch the driver allocates for a VBIOS request.
pub const MAX_SCRATCH_BYTES: usize = 1024 * 1024;

impl FirmwareVramUsage {
    /// Bytes of interpreter scratch ("FB" operand space) to allocate, as
    /// `amdgpu_atombios_allocate_fb_scratch` does, capped at [`MAX_SCRATCH_BYTES`].
    pub fn scratch_bytes(usage: Option<Self>) -> usize {
        let requested = match usage {
            Some(u)
                if (u.start_address & VRAM_FLAGS_MASK) >> VRAM_FLAGS_SHIFT
                    != VRAM_SRIOV_MSG_SHARE =>
            {
                usize::from(u.size_kb) * 1024
            }
            _ => 0,
        };
        match requested {
            0 => DEFAULT_SCRATCH_BYTES,
            n => n.min(MAX_SCRATCH_BYTES),
        }
    }
}

impl VbiosImage<'_> {
    /// The FirmwareInfo table, `None` if the VBIOS has none.
    pub fn firmware_info(&self) -> Result<Option<FirmwareInfo>, ParseError> {
        match self.data_table(data::FIRMWARE_INFO)? {
            Some(t) => FirmwareInfo::parse(&t).map(Some),
            None => Ok(None),
        }
    }

    /// The first VRAM_UsageByFirmware entry, `None` if absent.
    pub fn firmware_vram_usage(&self) -> Result<Option<FirmwareVramUsage>, ParseError> {
        let Some(t) = self.data_table(data::VRAM_USAGE_BY_FIRMWARE)? else {
            return Ok(None);
        };
        Ok(Some(FirmwareVramUsage {
            start_address: u32_at(t.bytes, 4, "VRAM_UsageByFirmware")?,
            size_kb: u16_at(t.bytes, 8, "VRAM_UsageByFirmware")?,
        }))
    }
}
