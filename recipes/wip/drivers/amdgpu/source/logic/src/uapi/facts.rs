//! What the INFO answers are computed from.
//!
//! [`DeviceFacts`] holds what Linux reads from the hardware, VBIOS or
//! firmware files at init (each field says where); [`LiveState`] holds the
//! counters of the daemon's memory managers at query time. Constants Linux
//! hardcodes for SI live in the answer code, not here.
use crate::gfx::config::GfxConfig;

/// One shader array's render-backend registers, cached at init by
/// `gfx_v6_0_setup_rb` (`adev->gfx.config.rb_config[se][sh]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RbConfig {
    /// CC_RB_BACKEND_DISABLE (0x263D) with that SE/SH selected.
    pub rb_backend_disable: u32,
    /// GC_USER_RB_BACKEND_DISABLE (0x26DF).
    pub user_rb_backend_disable: u32,
    /// PA_SC_RASTER_CONFIG (0xA0D4), after the harvested-config writes.
    pub raster_config: u32,
}

/// A firmware version and feature version.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FwVersion {
    /// `header.ucode_version` of the firmware file.
    pub ver: u32,
    /// `ucode_feature_version` (0 where the header has none).
    pub feature: u32,
}

/// Firmware the driver loaded (from the `ucode` headers).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FirmwareVersions {
    /// pitcairn_me.bin: `GfxFirmware` version / feature.
    pub me: FwVersion,
    /// pitcairn_pfp.bin.
    pub pfp: FwVersion,
    /// pitcairn_ce.bin.
    pub ce: FwVersion,
    /// pitcairn_rlc.bin: `RlcFirmware`.
    pub rlc: FwVersion,
    /// pitcairn_mc.bin: `McFirmware` version (Linux reports feature 0).
    pub mc: FwVersion,
}

/// Rings whose scheduler is ready (`ring.sched.ready`), per IP.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RingsReady {
    /// GFX rings (SI has one).
    pub gfx: u32,
    /// Compute rings (SI has two; 0 until the driver brings them up).
    pub compute: u32,
    /// DMA rings (one per SI DMA engine, two).
    pub dma: u32,
}

/// Per-device values Linux gathers at init.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceFacts {
    /// Per-chip GFX limits (`GfxConfig::for_chip`), constants in Linux.
    pub gfx: GfxConfig,
    /// PCI device id (config space 0x02).
    pub device_id: u16,
    /// PCI revision id (config space 0x08).
    pub pci_rev: u8,
    /// `adev->rev_id`: [`super::rev_id_from_straps`] of CC_DRM_ID_STRAPS.
    pub rev_id: u32,
    /// `adev->accel_working`: the IP blocks initialised.
    pub accel_working: bool,
    /// [`super::si_xclk`] (10 kHz units): CG_CLKPIN_CNTL(_2) and the VBIOS
    /// FirmwareInfo reference clock.
    pub xclk: u32,
    /// VBIOS FirmwareInfo `default_engine_clock` (10 kHz units).
    pub default_sclk: u32,
    /// VBIOS FirmwareInfo `default_memory_clock` (10 kHz units).
    pub default_mclk: u32,
    /// Active render backends (`gfx::config::active_rbs`).
    pub backend_enable_mask: u32,
    /// Active CUs per `[se][sh]` (`gfx::config::cu_enabled` with that
    /// SE/SH selected); entries past the chip's SE/SH count are 0.
    pub cu_bitmap: [[u32; 4]; 4],
    /// RB registers per `[se][sh]`, Linux's 4 x 2 array; unused rows 0.
    pub rb_config: [[RbConfig; 2]; 4],
    /// GB_ADDR_CONFIG as programmed (`gfx::config::gb_addr_config`).
    pub gb_addr_config: u32,
    /// MC_ARB_RAMCFG (0x9D8) read during `gfx_v6_0_constants_init`.
    pub mc_arb_ramcfg: u32,
    /// GB_TILE_MODE0..31 as programmed (`gfx::tiling`).
    pub tile_mode_array: [u32; 32],
    /// VRAM bytes (CONFIG_MEMSIZE MiB; `McLayout::real_vram_size`).
    pub real_vram_size: u64,
    /// CPU-visible VRAM bytes (BAR0 size; `McLayout::visible_vram_size`).
    pub visible_vram_size: u64,
    /// Size of the GTT (system memory) manager in bytes.
    pub gtt_size: u64,
    /// AMDGPU_VRAM_TYPE_*: [`super::vram_type`] of MC_SEQ_MISC0.
    pub vram_type: u32,
    /// Bus width in bits: [`super::vram_width`] of MC_ARB_RAMCFG and
    /// MC_SHARED_CHMAP.
    pub vram_width: u32,
    /// GPU pages per VM (`gmc::VmConfig::max_pfn`).
    pub vm_max_pfn: u64,
    /// log2 PTE fragment in pages (`gmc::VmConfig::fragment_size`).
    pub vm_fragment_size: u32,
    /// `adev->pm.pcie_gen_mask` (CAIL_* bits: ASIC speeds in 15:0,
    /// platform speeds in 31:16), from the PCIe capabilities of the GPU
    /// and its upstream port.
    pub pcie_gen_mask: u32,
    /// `adev->pm.pcie_mlw_mask` (CAIL_PCIE_LINK_WIDTH_SUPPORT_* bits).
    pub pcie_mlw_mask: u32,
    /// Loaded firmware versions.
    pub fw: FirmwareVersions,
    /// Ready rings.
    pub rings_ready: RingsReady,
}

/// Memory-manager counters at query time (Linux's TTM managers and atomics).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveState {
    /// Bytes allocated in VRAM.
    pub vram_usage: u64,
    /// Bytes allocated in CPU-visible VRAM.
    pub vis_vram_usage: u64,
    /// Bytes allocated in GTT.
    pub gtt_usage: u64,
    /// `adev->vram_pin_size`: pinned VRAM bytes.
    pub vram_pin_size: u64,
    /// `adev->visible_pin_size`: pinned CPU-visible VRAM bytes.
    pub visible_pin_size: u64,
    /// `adev->gart_pin_size`: pinned GTT bytes.
    pub gart_pin_size: u64,
    /// `adev->num_bytes_moved`.
    pub num_bytes_moved: u64,
    /// `adev->num_evictions`.
    pub num_evictions: u64,
    /// `adev->num_vram_cpu_page_faults`.
    pub num_vram_cpu_page_faults: u64,
    /// `adev->vram_lost_counter`.
    pub vram_lost_counter: u32,
    /// The asking client's last VM fault (`vm->fault_info`).
    pub gpuvm_fault: GpuvmFault,
}

/// `struct drm_amdgpu_info_gpuvm_fault`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GpuvmFault {
    /// The faulting address.
    pub addr: u64,
    /// VM_CONTEXT1_PROTECTION_FAULT_STATUS.
    pub status: u32,
    /// AMDGPU_GFXHUB(0) on SI: 0.
    pub vmhub: u32,
}
