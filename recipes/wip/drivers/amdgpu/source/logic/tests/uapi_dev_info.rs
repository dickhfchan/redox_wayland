//! AMDGPU_INFO_DEV_INFO: `struct drm_amdgpu_info_device` (amdgpu_drm.h,
//! Linux v6.12) as `amdgpu_info_ioctl` fills it for SI, plus the CU info of
//! gfx_v6_0.c `gfx_v6_0_get_cu_info`. Offsets are computed by hand from the
//! header below; any drift in the encoder shows up as a wrong offset.
#![allow(clippy::indexing_slicing)]

mod uapi_common;

use amdgpu_logic::uapi::{answer, DevInfo, InfoQuery, InfoRequest, DEV_INFO_BYTES};
use uapi_common::{live, pitcairn, u32_at, u64_at, FakeHw};

// Field offsets of struct drm_amdgpu_info_device (natural C alignment;
// __u64 fields are 8-aligned):
//   0 device_id, 4 chip_rev, 8 external_rev, 12 pci_rev, 16 family,
//  20 num_shader_engines, 24 num_shader_arrays_per_engine,
//  28 gpu_counter_freq, 32 max_engine_clock (u64), 40 max_memory_clock
//  (u64), 48 cu_active_number, 52 cu_ao_mask, 56 cu_bitmap[4][4]
//  (16 * 4 = 64 -> ends 120), 120 enabled_rb_pipes_mask, 124 num_rb_pipes,
// 128 num_hw_gfx_contexts, 132 pcie_gen, 136 ids_flags (u64),
// 144 virtual_address_offset (u64), 152 virtual_address_max (u64),
// 160 virtual_address_alignment, 164 pte_fragment_size, 168 gart_page_size,
// 172 ce_ram_size, 176 vram_type, 180 vram_bit_width,
// 184 vce_harvest_config, 188 gc_double_offchip_lds_buf,
// 192/200/208/216 prim/pos/cntl_sb/param_buf_gpu_addr (u64),
// 224/228/232/236 prim/pos/cntl_sb/param_buf_size, 240 wave_front_size,
// 244 num_shader_visible_vgprs, 248 num_cu_per_sh, 252 num_tcc_blocks,
// 256 gs_vgt_table_depth, 260 gs_prim_buffer_depth,
// 264 max_gs_waves_per_vgt, 268 pcie_num_lanes, 272 cu_ao_bitmap[4][4]
// (ends 336), 336 high_va_offset (u64), 344 high_va_max (u64),
// 352 pa_sc_tile_steering_override, 356 4 bytes padding,
// 360 tcc_disabled_mask (u64), 368 min_engine_clock (u64),
// 376 min_memory_clock (u64), 384 tcp_cache_size, 388 num_sqc_per_wgp,
// 392 sqc_data_cache_size, 396 sqc_inst_cache_size, 400 gl1c_cache_size,
// 404 gl2c_cache_size, 408 mall_size (u64), 416 enabled_rb_pipes_mask_hi,
// 420 shadow_size, 424 shadow_alignment, 428 csa_size, 432 csa_alignment;
// 436 rounded up to the 8-byte struct alignment = 440.
const SIZEOF_DEV_INFO: usize = 440;

fn dev_info_bytes() -> Vec<u8> {
    let req = InfoRequest {
        return_size: 4096,
        query: InfoQuery::DevInfo,
    };
    answer(&req, &pitcairn(), &live(), &mut FakeHw::default()).unwrap()
}

#[test]
fn size_matches_c_sizeof() {
    assert_eq!(DEV_INFO_BYTES, SIZEOF_DEV_INFO);
    assert_eq!(
        DevInfo::from_facts(&pitcairn()).to_bytes().len(),
        SIZEOF_DEV_INFO
    );
    // return_size larger than the struct: Linux copies sizeof only.
    assert_eq!(dev_info_bytes().len(), SIZEOF_DEV_INFO);
}

#[test]
fn identity_fields() {
    let b = dev_info_bytes();
    assert_eq!(u32_at(&b, 0), 0x6810, "device_id");
    assert_eq!(u32_at(&b, 4), 0, "chip_rev = rev_id");
    // si_common_early_init: Pitcairn external_rev_id = rev_id + 20.
    assert_eq!(u32_at(&b, 8), 20, "external_rev");
    assert_eq!(u32_at(&b, 12), 0, "pci_rev");
    assert_eq!(u32_at(&b, 16), 110, "family = AMDGPU_FAMILY_SI");
    assert_eq!(u32_at(&b, 20), 2, "num_shader_engines");
    assert_eq!(u32_at(&b, 24), 2, "num_shader_arrays_per_engine");
}

#[test]
fn clocks_in_khz_without_dpm() {
    let b = dev_info_bytes();
    // xclk 2700 (10 kHz units) * 10.
    assert_eq!(u32_at(&b, 28), 27_000, "gpu_counter_freq");
    // !dpm_enabled: max = min = default_sclk/mclk * 10.
    assert_eq!(u64_at(&b, 32), 850_000, "max_engine_clock");
    assert_eq!(u64_at(&b, 40), 1_270_000, "max_memory_clock");
    assert_eq!(u64_at(&b, 368), 850_000, "min_engine_clock");
    assert_eq!(u64_at(&b, 376), 1_270_000, "min_memory_clock");
}

#[test]
fn cu_info() {
    let b = dev_info_bytes();
    // 5 + 5 + 5 + 4 active CUs.
    assert_eq!(u32_at(&b, 48), 19, "cu_active_number");
    // ao_bitmap << (se * 16 + sh * 8); dGPU: ao_cu_num = max_cu_per_sh.
    assert_eq!(u32_at(&b, 52), 0x1e1f_1f1f, "cu_ao_mask");
    for se in 0..4 {
        for sh in 0..4 {
            let want = match (se, sh) {
                (0, 0) | (0, 1) | (1, 0) => 0x1f,
                (1, 1) => 0x1e,
                _ => 0,
            };
            let off = 4 * (se * 4 + sh);
            assert_eq!(u32_at(&b, 56 + off), want, "cu_bitmap[{se}][{sh}]");
            assert_eq!(u32_at(&b, 272 + off), want, "cu_ao_bitmap[{se}][{sh}]");
        }
    }
}

#[test]
fn ao_bitmap_keeps_the_first_max_cu_per_sh_cus() {
    let mut f = pitcairn();
    // Bits above max_cu_per_sh (5) are never scanned by Linux's k loop.
    f.cu_bitmap[0][0] = 0xff;
    let d = DevInfo::from_facts(&f);
    assert_eq!(d.cu_bitmap[0][0], 0xff);
    assert_eq!(d.cu_ao_bitmap[0][0], 0x1f);
    assert_eq!(d.cu_active_number, 19);
    // Entries outside max_se x max_sh are never read: Linux reports 0.
    f.cu_bitmap[3][3] = 0x3;
    f.cu_bitmap[0][2] = 0x3;
    let d = DevInfo::from_facts(&f);
    assert_eq!(d.cu_bitmap[3][3], 0);
    assert_eq!(d.cu_bitmap[0][2], 0);
    assert_eq!(d.cu_ao_bitmap[3][3], 0);
    assert_eq!(d.cu_active_number, 19);
}

#[test]
fn render_backends_and_contexts() {
    let b = dev_info_bytes();
    assert_eq!(u32_at(&b, 120), 0xff, "enabled_rb_pipes_mask");
    // max_backends_per_se (4) * max_shader_engines (2).
    assert_eq!(u32_at(&b, 124), 8, "num_rb_pipes");
    assert_eq!(u32_at(&b, 128), 8, "num_hw_gfx_contexts");
    assert_eq!(u64_at(&b, 136), 0, "ids_flags: not APU, no MCBP/TMZ");
    assert_eq!(u32_at(&b, 416), 0, "enabled_rb_pipes_mask_hi");
}

#[test]
fn virtual_address_range() {
    let b = dev_info_bytes();
    assert_eq!(u64_at(&b, 144), 0x1_0000, "AMDGPU_VA_RESERVED_BOTTOM");
    // max_pfn (64 GiB / 4 KiB) * 4096 - AMDGPU_VA_RESERVED_TOP
    // (TRAP 8 KiB + SEQ64 2 MiB + CSA 2 MiB = 0x40_2000).
    assert_eq!(u64_at(&b, 152), (64u64 << 30) - 0x40_2000);
    assert_eq!(u32_at(&b, 160), 4096, "virtual_address_alignment");
    assert_eq!(u32_at(&b, 164), 2 << 20, "pte_fragment_size = 2^9 pages");
    assert_eq!(u32_at(&b, 168), 4096, "gart_page_size");
    // Below AMDGPU_GMC_HOLE_START: no high range.
    assert_eq!(u64_at(&b, 336), 0);
    assert_eq!(u64_at(&b, 344), 0);
}

#[test]
fn vm_above_the_hole_gets_a_high_range() {
    // Not reachable on SI (40-bit VM) but ported as Linux computes it.
    let mut f = pitcairn();
    f.vm_max_pfn = 1 << 36; // 2^48 bytes.
    let d = DevInfo::from_facts(&f);
    let vm_size = (1u64 << 48) - 0x40_2000;
    assert_eq!(d.virtual_address_max, 0x0000_8000_0000_0000);
    assert_eq!(d.high_va_offset, 0xffff_8000_0000_0000);
    assert_eq!(d.high_va_max, 0xffff_8000_0000_0000 | vm_size);
}

#[test]
fn memory_and_shader_fields() {
    let b = dev_info_bytes();
    assert_eq!(u32_at(&b, 172), 0x8000, "ce_ram_size (gfx_v6_0_sw_init)");
    assert_eq!(u32_at(&b, 176), 5, "vram_type GDDR5");
    assert_eq!(u32_at(&b, 180), 256, "vram_bit_width");
    assert_eq!(u32_at(&b, 184), 0, "vce_harvest_config");
    assert_eq!(u32_at(&b, 188), 0, "gc_double_offchip_lds_buf");
    assert_eq!(u32_at(&b, 240), 0, "wave_front_size: unset on gfx6");
    assert_eq!(u32_at(&b, 244), 256, "num_shader_visible_vgprs = max_gprs");
    assert_eq!(u32_at(&b, 248), 5, "num_cu_per_sh");
    assert_eq!(u32_at(&b, 252), 8, "num_tcc_blocks");
    assert_eq!(u32_at(&b, 256), 0, "gs_vgt_table_depth");
    assert_eq!(u32_at(&b, 260), 0, "gs_prim_buffer_depth");
    assert_eq!(u32_at(&b, 264), 32, "max_gs_waves_per_vgt = max_gs_threads");
}

#[test]
fn pcie_gen_and_lanes() {
    let b = dev_info_bytes();
    // (0x30007 & (0x30007 >> 16)) = 0x3, fls = 2.
    assert_eq!(u32_at(&b, 132), 2, "pcie_gen");
    assert_eq!(u32_at(&b, 268), 16, "pcie_num_lanes");
    let mut f = pitcairn();
    for (mlw, lanes) in [
        (0x0040_0000, 32),
        (0x0010_0000, 12),
        (0x0008_0000, 8),
        (0x0004_0000, 4),
        (0x0002_0000, 2),
        (0x0001_0000, 1),
        (0, 1),
    ] {
        f.pcie_mlw_mask = mlw;
        assert_eq!(DevInfo::from_facts(&f).pcie_num_lanes, lanes, "{mlw:#x}");
    }
    f.pcie_gen_mask = 0;
    assert_eq!(DevInfo::from_facts(&f).pcie_gen, 0);
}

#[test]
fn gfx11_and_ngg_fields_are_zero() {
    let b = dev_info_bytes();
    for off in (192..240).step_by(4) {
        assert_eq!(u32_at(&b, off), 0, "ngg @{off}");
    }
    assert_eq!(u32_at(&b, 352), 0, "pa_sc_tile_steering_override");
    assert_eq!(u32_at(&b, 356), 0, "padding");
    assert_eq!(u64_at(&b, 360), 0, "tcc_disabled_mask");
    for off in (384..440).step_by(4) {
        if off != 416 {
            assert_eq!(u32_at(&b, off), 0, "gfx11 field @{off}");
        }
    }
}

#[test]
fn truncated_to_return_size() {
    let full = dev_info_bytes();
    for size in [1u32, 4, 7, 100, 439, 440] {
        let req = InfoRequest {
            return_size: size,
            query: InfoQuery::DevInfo,
        };
        let got = answer(&req, &pitcairn(), &live(), &mut FakeHw::default()).unwrap();
        assert_eq!(&got[..], &full[..size as usize]);
    }
}
