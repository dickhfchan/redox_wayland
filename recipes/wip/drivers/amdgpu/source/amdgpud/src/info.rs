//! The device behind the render node (M5a): the running GPU state from the
//! self-tests, the facts `DRM_AMDGPU_INFO` reports (gathered once, as Linux
//! does at init), and the amdgpu ioctl dispatch.
use std::fmt;
use std::ptr::NonNull;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use amdgpu_logic::gfx::config::{self, GfxConfig, RbRead, SpiRead, GRBM_GFX_INDEX_BROADCAST};
use amdgpu_logic::gfx::regs as gregs;
use amdgpu_logic::gfx::tiling;
use amdgpu_logic::gmc::mc_ucode::mc_firmware_name;
use amdgpu_logic::gmc::setup::VramBo;
use amdgpu_logic::pci_ids::Chip;
use amdgpu_logic::si;
use amdgpu_logic::uapi::{
    self, answer, decode_info, rev_id_from_straps, si_xclk, vram_type, vram_width, write_answer,
    DeviceFacts, FirmwareVersions, FwVersion, InfoError, InfoHw, LiveState, RbConfig, RingsReady,
};
use amdgpu_logic::ucode::{GfxFirmware, McFirmware, RlcFirmware};
use syscall::Error;

use crate::client::Users;
use crate::firmware;
use crate::gem::{self, Accounting};
use crate::m2::M2;
use crate::m3::M3;
use crate::m4::M4;
use crate::m4c::{self, M4c};
use crate::mmio::Mmio;

/// RLC_CAPTURE_GPU_CLOCK_COUNT and RLC_GPU_CLOCK_COUNT_LSB/MSB (gfx_6_0_d.h).
const RLC_CAPTURE_GPU_CLOCK_COUNT: u32 = 0x30D0;
const RLC_GPU_CLOCK_COUNT_LSB: u32 = 0x30CE;
const RLC_GPU_CLOCK_COUNT_MSB: u32 = 0x30CF;
/// AMDGPU_DEFAULT_PCIE_GEN_MASK / _MLW_MASK (amd_pcie.h): Linux's values
/// when it cannot read the link; used until the PCIe caps are parsed.
const DEFAULT_PCIE_GEN_MASK: u32 = 0x0003_0007;
const DEFAULT_PCIE_MLW_MASK: u32 = 0x002F_0000;

/// What identifies the PCI function, from pcid.
pub struct PciIdent {
    pub device_id: u16,
    pub revision: u8,
    /// DRM_IOCTL_GET_UNIQUE's answer.
    pub unique: String,
}

/// VBIOS FirmwareInfo clocks, 10 kHz units.
#[derive(Clone, Copy, Default)]
pub struct Clocks {
    pub engine: u32,
    pub memory: u32,
    pub reference: u32,
}

/// The engines the self-tests left running, and their memory.
pub(crate) struct Gpu {
    pub(crate) m2: M2,
    pub(crate) m3: M3,
    pub(crate) m4: M4,
    pub(crate) m4c: M4c,
}

/// The device: registers, running engines, INFO facts.
pub struct Device {
    pub(crate) mmio: Mmio,
    pub(crate) gpu: Option<Gpu>,
    facts: DeviceFacts,
    pub(crate) unique: String,
    acct: Arc<Accounting>,
    /// Clients' contexts and VMs, jobs in flight, VM faults (M5b2).
    pub(crate) users: Users,
    /// GART pages of user-fence BOs (M5c1).
    pub(crate) ufence: crate::ufence::UfenceGart,
    /// When a parked wait must run again at the latest (CLOCK_MONOTONIC
    /// ns); recomputed by the waits each time they run (M5c2b1).
    pub(crate) wake_at: Option<u64>,
    /// The gfx fence value last seen and when it was first seen (ns): the
    /// job timeout runs from the ring's last progress, as drm_sched's.
    pub(crate) progress: (u32, u64),
    /// The fence whose hang was last logged (once each).
    pub(crate) hang_logged: Option<u32>,
    /// The last gfx fence emitted, in 64 bits (syncobj fences, M5c2b2):
    /// the ring's `last_seq` without its wraps.
    pub(crate) emitted64: u64,
    /// The CRTC and connectors, if the probe found a monitor (M1c).
    pub(crate) display: Option<crate::kms::Display>,
    /// HPD pins (bit n: pin n) whose interrupt came since the last rescan.
    pub(crate) hpd_events: u8,
    /// System-memory BOs that had to go to VRAM (logged a few times).
    pub(crate) gtt_in_vram: u32,
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device")
            .field("unique", &self.unique)
            .field("running", &self.gpu.is_some())
            .finish_non_exhaustive()
    }
}

/// `drm_driver.major/minor/patchlevel` for DRM_IOCTL_VERSION.
pub fn driver_version() -> (i32, i32, i32) {
    let v = uapi::driver_version();
    let i = |x: u32| i32::try_from(x).unwrap_or(i32::MAX);
    (i(v.major), i(v.minor), i(v.patchlevel))
}

impl Device {
    /// Take over the running GPU and gather the INFO facts. The device
    /// comes back even when gathering fails, so the caller can stop it.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mut mmio: Mmio,
        chip: Chip,
        pci: PciIdent,
        clocks: Clocks,
        m2: M2,
        m3: M3,
        m4: M4,
        m4c: M4c,
    ) -> (Self, Result<(), String>) {
        let (facts, result) = match collect(&mut mmio, chip, &pci, clocks, &m2) {
            Ok(f) => (f, Ok(())),
            Err(e) => (placeholder_facts(chip), Err(e)),
        };
        let emitted64 = u64::from(m4c.last_seq());
        let dev = Self {
            mmio,
            gpu: Some(Gpu { m2, m3, m4, m4c }),
            facts,
            unique: pci.unique,
            acct: Arc::default(),
            users: Users::default(),
            ufence: Default::default(),
            wake_at: None,
            progress: (0, 0),
            hang_logged: None,
            emitted64,
            display: None,
            hpd_events: 0,
            gtt_in_vram: 0,
        };
        (dev, result)
    }

    /// The facts DEV_INFO and friends report.
    pub fn facts(&self) -> &DeviceFacts {
        &self.facts
    }

    /// Stop the CP/RLC, DMA engine 0 and the IH, then free their memory
    /// (parks if an engine will not stop).
    pub fn shutdown(&mut self) {
        if let Some(g) = self.gpu.take() {
            m4c::finish(&mut self.mmio, g.m3, g.m4c, (g.m4, g.m2));
        }
    }

    /// Shared with the BOs: their VRAM releases and GTT usage.
    pub fn accounting(&self) -> Arc<Accounting> {
        Arc::clone(&self.acct)
    }

    /// Free the VRAM of BOs dropped since the last call.
    pub fn reap(&mut self) {
        let released = self.acct.take_released();
        let Some(g) = &mut self.gpu else { return };
        for id in released {
            if let Err(e) = g.m2.setup.vram.free(id) {
                log::warn!("amdgpud: freeing VRAM of a closed BO: {e:?}");
            }
        }
    }

    /// `bytes` of cleared, CPU-visible VRAM and its BAR0 mapping.
    pub fn alloc_vram(&mut self, bytes: u64) -> Option<(VramBo, NonNull<u8>)> {
        self.alloc_vram_aligned(bytes, 4096)
    }

    /// VRAM the CPU never maps (NO_CPU_ACCESS BOs), from the part BAR0
    /// does not show when there is room. Not cleared: nothing here can
    /// write it (Linux clears with the GPU).
    pub fn alloc_vram_hidden(&mut self, bytes: u64, align: u64) -> Option<VramBo> {
        let g = self.gpu.as_mut()?;
        g.m2.setup.alloc_hidden_aligned(bytes, align).ok()
    }

    /// [`Self::alloc_vram`] at a multiple of `align` bytes.
    pub fn alloc_vram_aligned(&mut self, bytes: u64, align: u64) -> Option<(VramBo, NonNull<u8>)> {
        let g = self.gpu.as_mut()?;
        let bo = g.m2.setup.alloc_visible_aligned(bytes, align).ok()?;
        let Some(ptr) = g.m2.bar0.range_ptr(bo.offset, bo.bytes) else {
            let _ = g.m2.setup.vram.free(bo.id);
            return None;
        };
        gem::clear_vram(ptr, usize::try_from(bo.bytes).ok()?);
        Some((bo, ptr))
    }

    /// (all VRAM, CPU-visible VRAM, GTT) bytes in use, for a refused
    /// allocation's log line
    pub fn memory_in_use(&self) -> (u64, u64, u64) {
        let live = self.live();
        (live.vram_usage, live.vis_vram_usage, live.gtt_usage)
    }

    fn live(&self) -> LiveState {
        let mut live = LiveState::default();
        if let Some(g) = &self.gpu {
            // VRAM pages are 4 KiB (the GPU page).
            let u = g.m2.setup.vram.usage();
            live.vram_usage = u.used_pages * 4096;
            live.vis_vram_usage = u.visible_used_pages * 4096;
            // The page-table pool is never a BO's: like pinned memory it is
            // no part of what userspace may plan with.
            let pool = g.m2.setup.table_usage().total_pages * 4096;
            live.vram_pin_size = pool;
            live.visible_pin_size = pool;
        }
        live.gtt_usage = self.acct.gtt_bytes.load(Ordering::Relaxed);
        live
    }

    pub(crate) fn info(&mut self, client: u64, payload: &mut [u8]) -> syscall::Result<usize> {
        let req = decode_info(payload).map_err(|e| Error::new(e.errno()))?;
        self.service();
        let mut live = self.live();
        live.gpuvm_fault = self.users.fault_of(client);
        let bytes =
            answer(&req, &self.facts, &live, &mut MmioInfo(&mut self.mmio)).map_err(|e| {
                if let InfoError::Unsupported(id) = e {
                    log::warn!("amdgpud: INFO query {id:#x} not supported");
                }
                Error::new(e.errno())
            })?;
        write_answer(payload, &bytes).map_err(|e| Error::new(e.errno()))?;
        Ok(0)
    }
}

/// Register reads INFO does at query time.
struct MmioInfo<'a>(&'a mut Mmio);

impl InfoHw for MmioInfo<'_> {
    fn read_reg(&mut self, reg: u32) -> u32 {
        self.0.rreg(reg)
    }

    fn gpu_clock_counter(&mut self) -> u64 {
        self.0.wreg(RLC_CAPTURE_GPU_CLOCK_COUNT, 1);
        let lo = u64::from(self.0.rreg(RLC_GPU_CLOCK_COUNT_LSB));
        let hi = u64::from(self.0.rreg(RLC_GPU_CLOCK_COUNT_MSB));
        lo | hi << 32
    }
}

/// Read `name` and take its ucode and feature versions.
fn fw_version(name: &str, parse: impl Fn(&[u8]) -> Option<FwVersion>) -> FwVersion {
    match firmware::read(name).map(|d| parse(&d)) {
        Ok(Some(v)) => v,
        _ => {
            log::warn!("amdgpud: M5a {name}: no version for INFO");
            FwVersion::default()
        }
    }
}

fn gfx_fw(name: &str) -> FwVersion {
    fw_version(name, |d| {
        let f = GfxFirmware::parse(d).ok()?;
        Some(FwVersion {
            ver: f.header().ucode_version,
            feature: f.feature_version(),
        })
    })
}

fn firmware_versions(mmio: &mut Mmio, chip: Chip) -> FirmwareVersions {
    let name = format!("{chip:?}").to_lowercase();
    let mc = mc_firmware_name(chip, mmio.rreg(gregs::MC_SEQ_MISC0));
    FirmwareVersions {
        me: gfx_fw(&format!("{name}_me.bin")),
        pfp: gfx_fw(&format!("{name}_pfp.bin")),
        ce: gfx_fw(&format!("{name}_ce.bin")),
        rlc: fw_version(&format!("{name}_rlc.bin"), |d| {
            let f = RlcFirmware::parse(d).ok()?;
            Some(FwVersion {
                ver: f.header().ucode_version,
                feature: f.feature_version(),
            })
        }),
        mc: fw_version(mc, |d| {
            let f = McFirmware::parse(d).ok()?;
            Some(FwVersion {
                ver: f.header().ucode_version,
                feature: 0,
            })
        }),
    }
}

/// Facts that cannot fail, for a device whose collection did.
fn placeholder_facts(chip: Chip) -> DeviceFacts {
    let gfx = GfxConfig::for_chip(chip)
        .unwrap_or_else(|_| GfxConfig::for_chip(Chip::Pitcairn).expect("Pitcairn has a GfxConfig"));
    empty_facts(gfx)
}

fn empty_facts(gfx: GfxConfig) -> DeviceFacts {
    DeviceFacts {
        gfx,
        device_id: 0,
        pci_rev: 0,
        rev_id: 0,
        accel_working: false,
        xclk: 0,
        default_sclk: 0,
        default_mclk: 0,
        backend_enable_mask: 0,
        cu_bitmap: [[0; 4]; 4],
        rb_config: [[RbConfig::default(); 2]; 4],
        gb_addr_config: 0,
        mc_arb_ramcfg: 0,
        tile_mode_array: [0; 32],
        real_vram_size: 0,
        visible_vram_size: 0,
        gtt_size: 0,
        vram_type: 0,
        vram_width: 0,
        vm_max_pfn: 0,
        vm_fragment_size: 0,
        pcie_gen_mask: DEFAULT_PCIE_GEN_MASK,
        pcie_mlw_mask: DEFAULT_PCIE_MLW_MASK,
        fw: FirmwareVersions::default(),
        rings_ready: RingsReady::default(),
    }
}

/// What Linux gathers in `gfx_v6_0_constants_init`/`setup_rb`, the GMC and
/// firmware init, read back from the GPU as M4c left it.
fn collect(
    mmio: &mut Mmio,
    chip: Chip,
    pci: &PciIdent,
    clocks: Clocks,
    m2: &M2,
) -> Result<DeviceFacts, String> {
    let cfg = GfxConfig::for_chip(chip).map_err(|e| format!("{e:?}"))?;
    let mut f = empty_facts(cfg);
    f.device_id = pci.device_id;
    f.pci_rev = pci.revision;
    f.rev_id = rev_id_from_straps(mmio.rreg(uapi::CC_DRM_ID_STRAPS));
    f.accel_working = true;
    f.xclk = si_xclk(
        mmio.rreg(uapi::CG_CLKPIN_CNTL),
        mmio.rreg(uapi::CG_CLKPIN_CNTL_2),
        clocks.reference,
    );
    f.default_sclk = clocks.engine;
    f.default_mclk = clocks.memory;

    let list = config::se_sh_list(&cfg);
    let mut rbs = Vec::with_capacity(list.len());
    for t in &list {
        mmio.wreg(gregs::GRBM_GFX_INDEX, t.gfx_index);
        let rb = RbRead {
            cc_rb_backend_disable: mmio.rreg(gregs::CC_RB_BACKEND_DISABLE),
            gc_user_rb_backend_disable: mmio.rreg(gregs::GC_USER_RB_BACKEND_DISABLE),
        };
        let spi = SpiRead {
            spi_static_thread_mgmt_3: mmio.rreg(gregs::SPI_STATIC_THREAD_MGMT_3),
            cc_gc_shader_array_config: mmio.rreg(gregs::CC_GC_SHADER_ARRAY_CONFIG),
            gc_user_shader_array_config: mmio.rreg(gregs::GC_USER_SHADER_ARRAY_CONFIG),
        };
        let (se, sh) = (usize::from(t.se), usize::from(t.sh));
        let Some(slot) = f.rb_config.get_mut(se).and_then(|r| r.get_mut(sh)) else {
            mmio.wreg(gregs::GRBM_GFX_INDEX, GRBM_GFX_INDEX_BROADCAST);
            return Err(format!("SE {se} SH {sh} outside the INFO tables"));
        };
        *slot = RbConfig {
            rb_backend_disable: rb.cc_rb_backend_disable,
            user_rb_backend_disable: rb.gc_user_rb_backend_disable,
            raster_config: mmio.rreg(gregs::PA_SC_RASTER_CONFIG),
        };
        if let Some(cu) = f.cu_bitmap.get_mut(se).and_then(|r| r.get_mut(sh)) {
            *cu = config::cu_enabled(&cfg, &spi);
        }
        rbs.push(rb);
    }
    mmio.wreg(gregs::GRBM_GFX_INDEX, GRBM_GFX_INDEX_BROADCAST);
    f.backend_enable_mask = config::active_rbs(&cfg, &rbs).map_err(|e| format!("{e:?}"))?;

    // Linux caches what constants_init programmed (gb_addr_config,
    // tile_mode_array) and answers from that, never reading them back:
    // on hardware GB_ADDR_CONFIG read back 0x10000000 after 0x12011003
    // was written. Recompute them the same way and log any difference.
    f.mc_arb_ramcfg = mmio.rreg(gregs::MC_ARB_RAMCFG);
    f.gb_addr_config =
        config::gb_addr_config(chip, f.mc_arb_ramcfg).map_err(|e| format!("{e:?}"))?;
    let row_kb = config::mem_row_size_kb(f.mc_arb_ramcfg);
    f.tile_mode_array = tiling::tile_mode_table(chip, row_kb).map_err(|e| format!("{e:?}"))?;
    let gb_read = mmio.rreg(gregs::GB_ADDR_CONFIG);
    if gb_read != f.gb_addr_config {
        log::warn!(
            "amdgpud: M5a GB_ADDR_CONFIG reads {gb_read:#010x}, programmed {:#010x} (INFO reports the latter)",
            f.gb_addr_config
        );
    }
    let differ: Vec<u32> = (0u32..)
        .zip(f.tile_mode_array)
        .filter(|&(i, v)| mmio.rreg(gregs::GB_TILE_MODE0 + i) != v)
        .map(|(i, _)| i)
        .collect();
    if !differ.is_empty() {
        log::warn!(
            "amdgpud: M5a GB_TILE_MODE{differ:?} read back differently from what was programmed"
        );
    }
    f.real_vram_size = si::vram_bytes(mmio.rreg(si::reg::CONFIG_MEMSIZE));
    f.visible_vram_size = m2.setup.layout.visible_vram_size;
    f.gtt_size = m2.setup.layout.gart_size;
    f.vram_type = vram_type(mmio.rreg(uapi::MC_SEQ_MISC0));
    f.vram_width = vram_width(f.mc_arb_ramcfg, mmio.rreg(uapi::MC_SHARED_CHMAP));
    f.vm_max_pfn = m2.setup.vm.max_pfn;
    f.vm_fragment_size = m2.setup.vm.fragment_size;
    f.fw = firmware_versions(mmio, chip);
    // The gfx ring and DMA engine 0 run (M4c, M3); compute rings do not.
    f.rings_ready = RingsReady {
        gfx: 1,
        compute: 0,
        dma: 1,
    };
    Ok(f)
}
