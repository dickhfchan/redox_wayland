//! Shared fixtures for the `uapi_*` tests: a Pitcairn (FirePro D300-like)
//! `DeviceFacts`, an INFO request builder and a scripted `InfoHw`.
#![allow(dead_code, clippy::indexing_slicing)]

use amdgpu_logic::gfx::config::GfxConfig;
use amdgpu_logic::pci_ids::Chip;
use amdgpu_logic::uapi::{
    DeviceFacts, FirmwareVersions, FwVersion, GpuvmFault, InfoHw, LiveState, RbConfig, RingsReady,
};

/// A Pitcairn with one CU harvested in SE1/SH1 (19 CUs), 2 GiB GDDR5.
pub fn pitcairn() -> DeviceFacts {
    let mut rb_config = [[RbConfig::default(); 2]; 4];
    for (se, row) in rb_config.iter_mut().enumerate().take(2) {
        for (sh, rb) in row.iter_mut().enumerate() {
            let tag = (se * 2 + sh) as u32;
            *rb = RbConfig {
                rb_backend_disable: 0x0001_0000 * (tag + 1),
                user_rb_backend_disable: 0x0100_0000 + tag,
                raster_config: 0x2a00_126a + tag,
            };
        }
    }
    let mut tile_mode_array = [0u32; 32];
    for (i, t) in tile_mode_array.iter_mut().enumerate() {
        *t = 0x1000 * i as u32 + 0x10;
    }
    let mut cu_bitmap = [[0u32; 4]; 4];
    cu_bitmap[0][0] = 0x1f;
    cu_bitmap[0][1] = 0x1f;
    cu_bitmap[1][0] = 0x1f;
    cu_bitmap[1][1] = 0x1e;
    DeviceFacts {
        gfx: GfxConfig::for_chip(Chip::Pitcairn).unwrap(),
        device_id: 0x6810,
        pci_rev: 0x00,
        rev_id: 0,
        accel_working: true,
        xclk: 2700,
        default_sclk: 85_000,
        default_mclk: 127_000,
        backend_enable_mask: 0xff,
        cu_bitmap,
        rb_config,
        gb_addr_config: 0x2201_1003,
        mc_arb_ramcfg: 0x0000_04ff,
        tile_mode_array,
        real_vram_size: 2 << 30,
        visible_vram_size: 256 << 20,
        gtt_size: 3 << 30,
        vram_type: 5,
        vram_width: 256,
        vm_max_pfn: 64 << 18,
        vm_fragment_size: 9,
        // ASIC GEN1..3 (bits 0..2), platform GEN1..2 (bits 16..17).
        pcie_gen_mask: 0x0003_0007,
        // CAIL_PCIE_LINK_WIDTH_SUPPORT_X1..X16.
        pcie_mlw_mask: 0x003f_0000,
        fw: FirmwareVersions {
            me: FwVersion {
                ver: 0x8c,
                feature: 0x1d,
            },
            pfp: FwVersion {
                ver: 0x81,
                feature: 0x1e,
            },
            ce: FwVersion {
                ver: 0x86,
                feature: 0x1f,
            },
            rlc: FwVersion {
                ver: 0x101,
                feature: 0x2,
            },
            mc: FwVersion {
                ver: 0x4242,
                feature: 0x99,
            },
        },
        rings_ready: RingsReady {
            gfx: 1,
            compute: 0,
            dma: 2,
        },
    }
}

/// A live state with distinct values for each counter.
pub fn live() -> LiveState {
    LiveState {
        vram_usage: 0x1111_0000,
        vis_vram_usage: 0x0222_0000,
        gtt_usage: 0x0333_0000,
        vram_pin_size: 16 << 20,
        visible_pin_size: 8 << 20,
        gart_pin_size: 4 << 20,
        num_bytes_moved: 7,
        num_evictions: 3,
        num_vram_cpu_page_faults: 5,
        vram_lost_counter: 1,
        gpuvm_fault: GpuvmFault {
            addr: 0x80_0000,
            status: 0x0300_0010,
            vmhub: 0,
        },
    }
}

/// The 32-byte `struct drm_amdgpu_info` followed by `return_size` zero
/// bytes: return_pointer (u64) at 0, return_size (u32) at 8, query (u32)
/// at 12, the 16-byte union at 16.
pub fn info_payload(query: u32, return_size: u32, union: [u32; 4]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0xdead_beef_0000_1000u64.to_le_bytes());
    p.extend_from_slice(&return_size.to_le_bytes());
    p.extend_from_slice(&query.to_le_bytes());
    for w in union {
        p.extend_from_slice(&w.to_le_bytes());
    }
    p.resize(32 + return_size as usize, 0);
    p
}

pub fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

pub fn u64_at(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(b[off..off + 8].try_into().unwrap())
}

/// Records every hardware access; register reads return `0xA000_0000 | reg`.
#[derive(Default)]
pub struct FakeHw {
    pub reads: Vec<u32>,
    pub clock_reads: u32,
}

impl InfoHw for FakeHw {
    fn read_reg(&mut self, reg: u32) -> u32 {
        self.reads.push(reg);
        0xA000_0000 | reg
    }

    fn gpu_clock_counter(&mut self) -> u64 {
        self.clock_reads += 1;
        0x0123_4567_89ab_cdef
    }
}
