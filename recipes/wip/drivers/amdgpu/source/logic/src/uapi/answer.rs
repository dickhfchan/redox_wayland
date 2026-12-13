/*
 * Copyright 2008 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
 * Copyright 2009 Jerome Glisse.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */
//! Answering an INFO query.
//!
//! Ported from Linux v6.12 amdgpu (MIT, notice above): amdgpu_kms.c
//! `amdgpu_info_ioctl`, `amdgpu_hw_ip_info`, `amdgpu_firmware_info`;
//! amdgpu_ctx.c `amdgpu_ctx_num_entities`; amdgpu_ring.c
//! `amdgpu_ring_max_ibs`; amdgpu_vm.h AMDGPU_VM_RESERVED_VRAM; the IP
//! block versions of gfx_v6_0.c (6.0) and si_dma.c (1.0, two instances).
//! The device has the GFX and DMA blocks only (no UVD/VCE, no DPM, no
//! RAS), so Linux's answers for the absent blocks are the ones given.
use alloc::vec;
use alloc::vec::Vec;

use super::abi::*;
use super::dev_info::DevInfo;
use super::mmr::{encode_mmr, plan_mmr_read, MmrSource};
use super::wire::Writer;
use super::{truncated, DeviceFacts, InfoError, InfoQuery, InfoRequest, LiveState};

/// Hardware access Linux does at query time.
pub trait InfoHw {
    /// Read MMIO register `reg` (dword index); only whitelisted status
    /// registers are asked for.
    fn read_reg(&mut self, reg: u32) -> u32;
    /// `gfx_v6_0_get_gpu_clock_counter`: write 1 to
    /// RLC_CAPTURE_GPU_CLOCK_COUNT (0x30D0), then read
    /// RLC_GPU_CLOCK_COUNT_LSB (0x30CE) and _MSB (0x30CF), under a lock.
    fn gpu_clock_counter(&mut self) -> u64;
}

/// AMDGPU_VM_RESERVED_VRAM: kept back from userspace for page tables.
const VM_RESERVED_VRAM: u64 = 8 << 20;
/// `adev->sdma.num_instances` on SI.
const SI_DMA_INSTANCES: u32 = 2;
/// `amdgpu_ctx_num_entities` for GFX, COMPUTE, DMA.
const CTX_ENTITIES: [u32; 3] = [1, 4, 2];
/// `amdgpu_ring_max_ibs` per AMDGPU_HW_IP_* (ring type == IP type).
const MAX_IBS: [u32; AMDGPU_HW_IP_NUM as usize] = [192, 125, 49, 49, 49, 49, 49, 49, 16, 49];
/// TA firmware indices Linux accepts: TA_FW_TYPE_PSP_XGMI ..= _SECUREDISPLAY.
const TA_INDICES: core::ops::RangeInclusive<u32> = 2..=7;

/// Answer `req`: the bytes to copy back, already cut to `return_size`.
pub fn answer(
    req: &InfoRequest,
    facts: &DeviceFacts,
    live: &LiveState,
    hw: &mut dyn InfoHw,
) -> Result<Vec<u8>, InfoError> {
    use InfoQuery as Q;
    let u32_le = |v: u32| v.to_le_bytes().to_vec();
    let u64_le = |v: u64| v.to_le_bytes().to_vec();
    let bytes = match req.query {
        Q::AccelWorking => u32_le(u32::from(facts.accel_working)),
        Q::HwIpInfo {
            ip_type,
            ip_instance,
        } => hw_ip_info(facts, ip_type, ip_instance)?,
        Q::HwIpCount { ip_type } => u32_le(hw_ip_count(ip_type)?),
        Q::Timestamp => u64_le(hw.gpu_clock_counter()),
        Q::FwVersion {
            fw_type,
            ip_instance,
            index,
        } => {
            if ip_instance != 0 {
                return Err(InfoError::Invalid);
            }
            let (ver, feature) = firmware_info(facts, fw_type, index)?;
            let mut w = Writer::with_capacity(FIRMWARE_INFO_BYTES);
            w.u32(ver).u32(feature);
            w.finish()
        }
        Q::NumBytesMoved => u64_le(live.num_bytes_moved),
        Q::NumEvictions => u64_le(live.num_evictions),
        Q::NumVramCpuPageFaults => u64_le(live.num_vram_cpu_page_faults),
        Q::VramUsage => u64_le(live.vram_usage),
        Q::VisVramUsage => u64_le(live.vis_vram_usage),
        Q::GttUsage => u64_le(live.gtt_usage),
        // SI sets no GDS/GWS/OA sizes.
        Q::GdsConfig => vec![0; GDS_INFO_BYTES],
        Q::VramGtt => vram_gtt(facts, live),
        Q::Memory => memory_info(facts, live),
        Q::ReadMmrReg(args) => {
            let values: Vec<u32> = plan_mmr_read(&args, facts)?
                .iter()
                .map(|r| match r.source {
                    MmrSource::Cached(v) => v,
                    MmrSource::Mmio => hw.read_reg(r.reg),
                })
                .collect();
            return Ok(encode_mmr(&values, req.return_size));
        }
        Q::DevInfo => DevInfo::from_facts(facts).to_bytes(),
        // No DPM: amdgpu_dpm_get_vce_clock_state finds no state.
        Q::VceClockTable => vec![0; VCE_CLOCK_TABLE_BYTES],
        Q::Sensor { .. } => return Err(InfoError::NoEntry),
        Q::VramLostCounter => u32_le(live.vram_lost_counter),
        // No RAS context on SI.
        Q::RasEnabledFeatures => return Err(InfoError::Invalid),
        Q::VideoCaps { cap_type } => match cap_type {
            AMDGPU_INFO_VIDEO_CAPS_DECODE | AMDGPU_INFO_VIDEO_CAPS_ENCODE => {
                vec![0; VIDEO_CAPS_BYTES]
            }
            _ => return Err(InfoError::Invalid),
        },
        Q::MaxIbs => {
            let mut w = Writer::with_capacity(MAX_IBS.len() * 4);
            w.u32s(&MAX_IBS);
            w.finish()
        }
        Q::GpuvmFault => {
            let f = live.gpuvm_fault;
            let mut w = Writer::with_capacity(16);
            w.u64(f.addr);
            w.u32s(&[f.status, f.vmhub]);
            w.finish()
        }
        q @ (Q::CrtcFromId { .. } | Q::Vbios { .. } | Q::NumHandles { .. }) => {
            return Err(InfoError::Unsupported(q.id()))
        }
    };
    Ok(truncated(bytes, req.return_size))
}

/// `amdgpu_hw_ip_info` with the SI GFX (6.0) and DMA (1.0) blocks.
fn hw_ip_info(facts: &DeviceFacts, ip_type: u32, ip_instance: u32) -> Result<Vec<u8>, InfoError> {
    if ip_instance >= AMDGPU_HW_IP_INSTANCE_MAX_COUNT {
        return Err(InfoError::Invalid);
    }
    let r = &facts.rings_ready;
    // (version, ready rings, ib_start_alignment, ib_size_alignment)
    let ((major, minor), rings, start, size) = match ip_type {
        AMDGPU_HW_IP_GFX => ((6, 0), r.gfx, 32, 32),
        AMDGPU_HW_IP_COMPUTE => ((6, 0), r.compute, 32, 32),
        AMDGPU_HW_IP_DMA => ((1, 0), r.dma, 256, 4),
        // A known IP with no block on this device: 0 and a zeroed struct.
        t if t < AMDGPU_HW_IP_NUM => return Ok(vec![0; HW_IP_INFO_BYTES]),
        _ => return Err(InfoError::Invalid),
    };
    let entities = CTX_ENTITIES.get(ip_type as usize).copied().unwrap_or(0);
    let num_rings = rings.min(entities);
    let available_rings = 1u32.checked_shl(num_rings).map_or(u32::MAX, |b| b - 1);
    let mut w = Writer::with_capacity(HW_IP_INFO_BYTES);
    w.u32(major)
        .u32(minor)
        .u64(0) // capabilities_flags
        .u32(start)
        .u32(size)
        .u32(available_rings)
        .u32(0); // ip_discovery_version: Vega10+ only
    Ok(w.finish())
}

/// AMDGPU_INFO_HW_IP_COUNT: EINVAL unless the IP's block exists.
fn hw_ip_count(ip_type: u32) -> Result<u32, InfoError> {
    match ip_type {
        AMDGPU_HW_IP_GFX | AMDGPU_HW_IP_COMPUTE => Ok(1),
        AMDGPU_HW_IP_DMA => Ok(SI_DMA_INSTANCES),
        _ => Err(InfoError::Invalid),
    }
}

/// `amdgpu_firmware_info`: (ver, feature).
fn firmware_info(facts: &DeviceFacts, fw_type: u32, index: u32) -> Result<(u32, u32), InfoError> {
    let fw = &facts.fw;
    let pair = |v: super::FwVersion| Ok((v.ver, v.feature));
    match fw_type {
        AMDGPU_INFO_FW_GMC => Ok((fw.mc.ver, 0)),
        AMDGPU_INFO_FW_GFX_ME => pair(fw.me),
        AMDGPU_INFO_FW_GFX_PFP => pair(fw.pfp),
        AMDGPU_INFO_FW_GFX_CE => pair(fw.ce),
        AMDGPU_INFO_FW_GFX_RLC => pair(fw.rlc),
        // SI has no MEC firmware; Linux accepts MEC and MEC2.
        AMDGPU_INFO_FW_GFX_MEC if index <= 1 => Ok((0, 0)),
        AMDGPU_INFO_FW_SDMA if index < SI_DMA_INSTANCES => Ok((0, 0)),
        AMDGPU_INFO_FW_TA if TA_INDICES.contains(&index) => Ok((0, 0)),
        AMDGPU_INFO_FW_GFX_MEC | AMDGPU_INFO_FW_SDMA | AMDGPU_INFO_FW_TA => Err(InfoError::Invalid),
        // Defined types whose firmware SI does not load: version 0. 0x09
        // is unassigned in amdgpu_drm.h.
        t if (AMDGPU_INFO_FW_VCE..=AMDGPU_INFO_FW_VPE).contains(&t) && t != 0x09 => Ok((0, 0)),
        _ => Err(InfoError::Invalid),
    }
}

/// VRAM userspace may use: real size minus pins and the VM reserve.
fn usable_vram(facts: &DeviceFacts, live: &LiveState) -> u64 {
    facts
        .real_vram_size
        .saturating_sub(live.vram_pin_size)
        .saturating_sub(VM_RESERVED_VRAM)
}

fn usable_visible(facts: &DeviceFacts, live: &LiveState) -> u64 {
    facts
        .visible_vram_size
        .saturating_sub(live.visible_pin_size)
        .min(usable_vram(facts, live))
}

fn vram_gtt(facts: &DeviceFacts, live: &LiveState) -> Vec<u8> {
    let mut w = Writer::with_capacity(VRAM_GTT_BYTES);
    w.u64(usable_vram(facts, live))
        .u64(usable_visible(facts, live))
        .u64(facts.gtt_size.saturating_sub(live.gart_pin_size));
    w.finish()
}

fn memory_info(facts: &DeviceFacts, live: &LiveState) -> Vec<u8> {
    let mut w = Writer::with_capacity(MEMORY_INFO_BYTES);
    let mut heap = |total: u64, usable: u64, usage: u64| {
        w.u64(total)
            .u64(usable)
            .u64(usage)
            .u64(usable / 4 * 3 + usable % 4 * 3 / 4);
    };
    heap(
        facts.real_vram_size,
        usable_vram(facts, live),
        live.vram_usage,
    );
    heap(
        facts.visible_vram_size,
        usable_visible(facts, live),
        live.vis_vram_usage,
    );
    heap(
        facts.gtt_size,
        facts.gtt_size.saturating_sub(live.gart_pin_size),
        live.gtt_usage,
    );
    w.finish()
}
