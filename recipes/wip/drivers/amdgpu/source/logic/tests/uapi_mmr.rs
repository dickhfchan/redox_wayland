//! AMDGPU_INFO_READ_MMR_REG on SI: the instance/count checks of
//! `amdgpu_info_ioctl`, the `si_allowed_read_registers` whitelist and the
//! cached values of `si_get_register_value` (si.c, Linux v6.12). Register
//! numbers from sid.h, gfx_6_0_d.h, oss_1_0_d.h and gmc_6_0_d.h; the
//! requests libdrm 2.4.125 makes in `amdgpu_query_gpu_info_init`.
#![allow(clippy::indexing_slicing)]

mod uapi_common;

use amdgpu_logic::uapi::{
    answer, encode_mmr, errno, plan_mmr_read, InfoError, InfoQuery, InfoRequest, MmrRead,
    MmrSource, ReadMmrReg, MAX_MMR_COUNT, SI_ALLOWED_READ_REGISTERS,
};
use uapi_common::{live, pitcairn, u32_at, FakeHw};

const BROADCAST: u32 = 0xffff_ffff;

fn args(dword_offset: u32, count: u32, instance: u32) -> ReadMmrReg {
    ReadMmrReg {
        dword_offset,
        count,
        instance,
        flags: 0,
    }
}

fn read(
    dword_offset: u32,
    count: u32,
    instance: u32,
    return_size: u32,
) -> (Result<Vec<u8>, InfoError>, FakeHw) {
    let mut hw = FakeHw::default();
    let req = InfoRequest {
        return_size,
        query: InfoQuery::ReadMmrReg(args(dword_offset, count, instance)),
    };
    (answer(&req, &pitcairn(), &live(), &mut hw), hw)
}

/// libdrm's instance for SE `se`, every SH:
/// `(se << AMDGPU_INFO_MMR_SE_INDEX_SHIFT) | (0xff << SH_INDEX_SHIFT)`.
fn se_instance(se: u32) -> u32 {
    se | 0xff << 8
}

#[test]
fn whitelist_matches_si_c() {
    let mut want: Vec<(u32, bool)> = vec![
        (0x2004, false), // GRBM_STATUS
        (0x2002, false), // mmGRBM_STATUS2
        (0x2005, false), // mmGRBM_STATUS_SE0
        (0x2006, false), // mmGRBM_STATUS_SE1
        (0x0394, false), // mmSRBM_STATUS
        (0x0393, false), // mmSRBM_STATUS2
        (0x340d, false), // DMA_STATUS_REG + DMA0_REGISTER_OFFSET
        (0x360d, false), // DMA_STATUS_REG + DMA1_REGISTER_OFFSET (0x200)
        (0x21a0, false), // mmCP_STAT
        (0x219d, false), // mmCP_STALLED_STAT1
        (0x219e, false), // mmCP_STALLED_STAT2
        (0x219c, false), // mmCP_STALLED_STAT3
        (0x263e, false), // GB_ADDR_CONFIG
        (0x09d8, false), // MC_ARB_RAMCFG
    ];
    want.extend((0..32).map(|i| (0x2644 + i, false))); // GB_TILE_MODE0..31
    want.push((0x263d, true)); // CC_RB_BACKEND_DISABLE
    want.push((0x26df, true)); // GC_USER_RB_BACKEND_DISABLE
    want.push((0xa0d4, true)); // PA_SC_RASTER_CONFIG
    assert_eq!(SI_ALLOWED_READ_REGISTERS, &want[..]);
    assert_eq!(MAX_MMR_COUNT, 128);
}

#[test]
fn libdrm_rb_queries_use_cached_rb_config() {
    let f = pitcairn();
    for se in 0..2 {
        let (b, hw) = read(0x263d, 1, se_instance(se), 4);
        // SH broadcast selects rb_config[se][0].
        assert_eq!(
            b.unwrap(),
            f.rb_config[se as usize][0].rb_backend_disable.to_le_bytes()
        );
        let (b, _) = read(0xa0d4, 1, se_instance(se), 4);
        assert_eq!(
            b.unwrap(),
            f.rb_config[se as usize][0].raster_config.to_le_bytes()
        );
        assert!(hw.reads.is_empty(), "cached, no MMIO");
    }
    let (b, _) = read(0x26df, 1, 1 | 1 << 8, 4);
    assert_eq!(
        b.unwrap(),
        f.rb_config[1][1].user_rb_backend_disable.to_le_bytes()
    );
    // Full broadcast selects rb_config[0][0]; SE 2/3 exist in Linux's
    // 4x2 array and are zero on a two-SE chip.
    let (b, _) = read(0x263d, 1, BROADCAST, 4);
    assert_eq!(
        b.unwrap(),
        f.rb_config[0][0].rb_backend_disable.to_le_bytes()
    );
    let (b, _) = read(0x263d, 1, 3 | 1 << 8, 4);
    assert_eq!(b.unwrap(), [0; 4]);
}

#[test]
fn libdrm_config_queries_use_cached_values() {
    let f = pitcairn();
    let (b, hw) = read(0x263e, 1, BROADCAST, 4);
    assert_eq!(b.unwrap(), f.gb_addr_config.to_le_bytes());
    let (b, _) = read(0x9d8, 1, BROADCAST, 4);
    assert_eq!(b.unwrap(), f.mc_arb_ramcfg.to_le_bytes());
    let (b, _) = read(0x2644, 32, BROADCAST, 128);
    let b = b.unwrap();
    assert_eq!(b.len(), 128);
    for i in 0..32 {
        assert_eq!(u32_at(&b, 4 * i), f.tile_mode_array[i], "GB_TILE_MODE{i}");
    }
    assert!(hw.reads.is_empty());
}

#[test]
fn status_registers_are_read_from_hardware() {
    let (b, hw) = read(0x2005, 2, BROADCAST, 8);
    let b = b.unwrap();
    assert_eq!(hw.reads, [0x2005, 0x2006]);
    assert_eq!(u32_at(&b, 0), 0xA000_2005);
    assert_eq!(u32_at(&b, 4), 0xA000_2006);
    // Non-indexed registers ignore a valid SE/SH selection.
    let (b, hw) = read(0x2004, 1, 1 | 1 << 8, 4);
    assert_eq!(b.unwrap(), 0xA000_2004u32.to_le_bytes());
    assert_eq!(hw.reads, [0x2004]);
}

#[test]
fn plan_lists_sources_in_order() {
    let f = pitcairn();
    let plan = plan_mmr_read(&args(0x263d, 2, BROADCAST), &f).unwrap();
    assert_eq!(
        plan,
        [
            MmrRead {
                reg: 0x263d,
                source: MmrSource::Cached(f.rb_config[0][0].rb_backend_disable)
            },
            MmrRead {
                reg: 0x263e,
                source: MmrSource::Cached(f.gb_addr_config)
            },
        ]
    );
    let plan = plan_mmr_read(&args(0x340d, 1, BROADCAST), &f).unwrap();
    assert_eq!(
        plan,
        [MmrRead {
            reg: 0x340d,
            source: MmrSource::Mmio
        }]
    );
}

#[test]
fn disallowed_register_is_efault_without_hardware_access() {
    for (off, count) in [
        (0x2006, 2),
        (0x0, 1),
        (0x2007, 1),
        (0x2643, 2),
        (0xffff_ffff, 2),
    ] {
        let (r, hw) = read(off, count, BROADCAST, 4 * count);
        assert_eq!(r, Err(InfoError::Fault), "{off:#x}+{count}");
        assert!(hw.reads.is_empty());
    }
    assert_eq!(InfoError::Fault.errno(), errno::EFAULT);
}

#[test]
fn instance_and_count_checks() {
    // SE index 4..0xfe and SH index 2..0xfe are EINVAL; 0xff is broadcast.
    for inst in [4, 0xfe, 2 << 8 | 0xff, 0xfe << 8] {
        let (r, _) = read(0x263e, 1, inst, 4);
        assert_eq!(r, Err(InfoError::Invalid), "instance {inst:#x}");
    }
    for inst in [3, 0xff, 1 << 8, 0xff << 8, 0xdead_00ff | 0xff << 8] {
        assert!(read(0x263e, 1, inst, 4).0.is_ok(), "instance {inst:#x}");
    }
    let (r, _) = read(0x2644, 129, BROADCAST, 516);
    assert_eq!(r, Err(InfoError::Invalid));
    // Count is checked before the whitelist.
    let (r, _) = read(0x0, 129, BROADCAST, 4);
    assert_eq!(r, Err(InfoError::Invalid));
}

#[test]
fn zero_count_answers_nothing() {
    let (r, hw) = read(0x0, 0, BROADCAST, 4);
    assert_eq!(r, Ok(vec![]));
    assert!(hw.reads.is_empty());
}

#[test]
fn copies_min_of_return_size_and_count() {
    let (r, _) = read(0x2644, 2, BROADCAST, 6);
    assert_eq!(r.unwrap(), [0x10, 0, 0, 0, 0x10, 0x10]);
    let (r, _) = read(0x2644, 1, BROADCAST, 64);
    assert_eq!(r.unwrap().len(), 4);
    assert_eq!(encode_mmr(&[1, 2], 5), [1, 0, 0, 0, 2]);
    assert_eq!(encode_mmr(&[1, 2], 100).len(), 8);
}
