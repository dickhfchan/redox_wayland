/*
 * Copyright 2000 Precision Insight, Inc., Cedar Park, Texas.
 * Copyright 2000 VA Linux Systems, Inc., Fremont, California.
 * Copyright 2002 Tungsten Graphics, Inc., Cedar Park, Texas.
 * Copyright 2014 Advanced Micro Devices, Inc.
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
//! Constants of the amdgpu userspace ABI that the INFO answers use.
//!
//! From Linux v6.12 include/uapi/drm/amdgpu_drm.h (MIT, notice above).
//! Struct sizes are the C `sizeof` on every Linux ABI (natural alignment,
//! `__u64` 8-aligned); the arithmetic is in the tests.

/// DRM_AMDGPU_GEM_CREATE ioctl number (offset from DRM_COMMAND_BASE).
pub const DRM_AMDGPU_GEM_CREATE: u32 = 0x00;
/// DRM_AMDGPU_GEM_MMAP.
pub const DRM_AMDGPU_GEM_MMAP: u32 = 0x01;
/// DRM_AMDGPU_CTX.
pub const DRM_AMDGPU_CTX: u32 = 0x02;
/// DRM_AMDGPU_BO_LIST.
pub const DRM_AMDGPU_BO_LIST: u32 = 0x03;
/// DRM_AMDGPU_CS.
pub const DRM_AMDGPU_CS: u32 = 0x04;
/// DRM_AMDGPU_INFO.
pub const DRM_AMDGPU_INFO: u32 = 0x05;
/// DRM_AMDGPU_GEM_METADATA.
pub const DRM_AMDGPU_GEM_METADATA: u32 = 0x06;
/// DRM_AMDGPU_GEM_WAIT_IDLE.
pub const DRM_AMDGPU_GEM_WAIT_IDLE: u32 = 0x07;
/// DRM_AMDGPU_GEM_VA.
pub const DRM_AMDGPU_GEM_VA: u32 = 0x08;
/// DRM_AMDGPU_WAIT_CS.
pub const DRM_AMDGPU_WAIT_CS: u32 = 0x09;
/// DRM_AMDGPU_GEM_OP.
pub const DRM_AMDGPU_GEM_OP: u32 = 0x10;
/// DRM_AMDGPU_GEM_USERPTR.
pub const DRM_AMDGPU_GEM_USERPTR: u32 = 0x11;
/// DRM_AMDGPU_WAIT_FENCES.
pub const DRM_AMDGPU_WAIT_FENCES: u32 = 0x12;
/// DRM_AMDGPU_VM.
pub const DRM_AMDGPU_VM: u32 = 0x13;
/// DRM_AMDGPU_FENCE_TO_HANDLE.
pub const DRM_AMDGPU_FENCE_TO_HANDLE: u32 = 0x14;
/// DRM_AMDGPU_SCHED.
pub const DRM_AMDGPU_SCHED: u32 = 0x15;

/// AMDGPU_HW_IP_GFX.
pub const AMDGPU_HW_IP_GFX: u32 = 0;
/// AMDGPU_HW_IP_COMPUTE.
pub const AMDGPU_HW_IP_COMPUTE: u32 = 1;
/// AMDGPU_HW_IP_DMA.
pub const AMDGPU_HW_IP_DMA: u32 = 2;
/// AMDGPU_HW_IP_UVD.
pub const AMDGPU_HW_IP_UVD: u32 = 3;
/// AMDGPU_HW_IP_VCE.
pub const AMDGPU_HW_IP_VCE: u32 = 4;
/// AMDGPU_HW_IP_UVD_ENC.
pub const AMDGPU_HW_IP_UVD_ENC: u32 = 5;
/// AMDGPU_HW_IP_VCN_DEC.
pub const AMDGPU_HW_IP_VCN_DEC: u32 = 6;
/// AMDGPU_HW_IP_VCN_ENC.
pub const AMDGPU_HW_IP_VCN_ENC: u32 = 7;
/// AMDGPU_HW_IP_VCN_JPEG.
pub const AMDGPU_HW_IP_VCN_JPEG: u32 = 8;
/// AMDGPU_HW_IP_VPE.
pub const AMDGPU_HW_IP_VPE: u32 = 9;
/// AMDGPU_HW_IP_NUM: number of HW IP types.
pub const AMDGPU_HW_IP_NUM: u32 = 10;
/// AMDGPU_HW_IP_INSTANCE_MAX_COUNT.
pub const AMDGPU_HW_IP_INSTANCE_MAX_COUNT: u32 = 1;

/// AMDGPU_IDS_FLAGS_FUSION (APU).
pub const AMDGPU_IDS_FLAGS_FUSION: u64 = 0x1;
/// AMDGPU_IDS_FLAGS_PREEMPTION (MCBP).
pub const AMDGPU_IDS_FLAGS_PREEMPTION: u64 = 0x2;
/// AMDGPU_IDS_FLAGS_TMZ.
pub const AMDGPU_IDS_FLAGS_TMZ: u64 = 0x4;

/// AMDGPU_INFO_ACCEL_WORKING.
pub const AMDGPU_INFO_ACCEL_WORKING: u32 = 0x00;
/// AMDGPU_INFO_CRTC_FROM_ID.
pub const AMDGPU_INFO_CRTC_FROM_ID: u32 = 0x01;
/// AMDGPU_INFO_HW_IP_INFO.
pub const AMDGPU_INFO_HW_IP_INFO: u32 = 0x02;
/// AMDGPU_INFO_HW_IP_COUNT.
pub const AMDGPU_INFO_HW_IP_COUNT: u32 = 0x03;
/// AMDGPU_INFO_TIMESTAMP.
pub const AMDGPU_INFO_TIMESTAMP: u32 = 0x05;
/// AMDGPU_INFO_FW_VERSION.
pub const AMDGPU_INFO_FW_VERSION: u32 = 0x0e;
/// AMDGPU_INFO_NUM_BYTES_MOVED.
pub const AMDGPU_INFO_NUM_BYTES_MOVED: u32 = 0x0f;
/// AMDGPU_INFO_VRAM_USAGE.
pub const AMDGPU_INFO_VRAM_USAGE: u32 = 0x10;
/// AMDGPU_INFO_GTT_USAGE.
pub const AMDGPU_INFO_GTT_USAGE: u32 = 0x11;
/// AMDGPU_INFO_GDS_CONFIG.
pub const AMDGPU_INFO_GDS_CONFIG: u32 = 0x13;
/// AMDGPU_INFO_VRAM_GTT.
pub const AMDGPU_INFO_VRAM_GTT: u32 = 0x14;
/// AMDGPU_INFO_READ_MMR_REG.
pub const AMDGPU_INFO_READ_MMR_REG: u32 = 0x15;
/// AMDGPU_INFO_DEV_INFO.
pub const AMDGPU_INFO_DEV_INFO: u32 = 0x16;
/// AMDGPU_INFO_VIS_VRAM_USAGE.
pub const AMDGPU_INFO_VIS_VRAM_USAGE: u32 = 0x17;
/// AMDGPU_INFO_NUM_EVICTIONS.
pub const AMDGPU_INFO_NUM_EVICTIONS: u32 = 0x18;
/// AMDGPU_INFO_MEMORY.
pub const AMDGPU_INFO_MEMORY: u32 = 0x19;
/// AMDGPU_INFO_VCE_CLOCK_TABLE.
pub const AMDGPU_INFO_VCE_CLOCK_TABLE: u32 = 0x1a;
/// AMDGPU_INFO_VBIOS.
pub const AMDGPU_INFO_VBIOS: u32 = 0x1b;
/// AMDGPU_INFO_NUM_HANDLES.
pub const AMDGPU_INFO_NUM_HANDLES: u32 = 0x1c;
/// AMDGPU_INFO_SENSOR.
pub const AMDGPU_INFO_SENSOR: u32 = 0x1d;
/// AMDGPU_INFO_NUM_VRAM_CPU_PAGE_FAULTS.
pub const AMDGPU_INFO_NUM_VRAM_CPU_PAGE_FAULTS: u32 = 0x1e;
/// AMDGPU_INFO_VRAM_LOST_COUNTER.
pub const AMDGPU_INFO_VRAM_LOST_COUNTER: u32 = 0x1f;
/// AMDGPU_INFO_RAS_ENABLED_FEATURES.
pub const AMDGPU_INFO_RAS_ENABLED_FEATURES: u32 = 0x20;
/// AMDGPU_INFO_VIDEO_CAPS.
pub const AMDGPU_INFO_VIDEO_CAPS: u32 = 0x21;
/// AMDGPU_INFO_MAX_IBS.
pub const AMDGPU_INFO_MAX_IBS: u32 = 0x22;
/// AMDGPU_INFO_GPUVM_FAULT.
pub const AMDGPU_INFO_GPUVM_FAULT: u32 = 0x23;

/// AMDGPU_INFO_FW_VCE (`query_fw.fw_type`).
pub const AMDGPU_INFO_FW_VCE: u32 = 0x01;
/// AMDGPU_INFO_FW_UVD.
pub const AMDGPU_INFO_FW_UVD: u32 = 0x02;
/// AMDGPU_INFO_FW_GMC.
pub const AMDGPU_INFO_FW_GMC: u32 = 0x03;
/// AMDGPU_INFO_FW_GFX_ME.
pub const AMDGPU_INFO_FW_GFX_ME: u32 = 0x04;
/// AMDGPU_INFO_FW_GFX_PFP.
pub const AMDGPU_INFO_FW_GFX_PFP: u32 = 0x05;
/// AMDGPU_INFO_FW_GFX_CE.
pub const AMDGPU_INFO_FW_GFX_CE: u32 = 0x06;
/// AMDGPU_INFO_FW_GFX_RLC.
pub const AMDGPU_INFO_FW_GFX_RLC: u32 = 0x07;
/// AMDGPU_INFO_FW_GFX_MEC.
pub const AMDGPU_INFO_FW_GFX_MEC: u32 = 0x08;
/// AMDGPU_INFO_FW_SMC.
pub const AMDGPU_INFO_FW_SMC: u32 = 0x0a;
/// AMDGPU_INFO_FW_SDMA.
pub const AMDGPU_INFO_FW_SDMA: u32 = 0x0b;
/// AMDGPU_INFO_FW_SOS.
pub const AMDGPU_INFO_FW_SOS: u32 = 0x0c;
/// AMDGPU_INFO_FW_ASD.
pub const AMDGPU_INFO_FW_ASD: u32 = 0x0d;
/// AMDGPU_INFO_FW_VCN.
pub const AMDGPU_INFO_FW_VCN: u32 = 0x0e;
/// AMDGPU_INFO_FW_TA.
pub const AMDGPU_INFO_FW_TA: u32 = 0x13;
/// AMDGPU_INFO_FW_VPE, the highest firmware type in v6.12.
pub const AMDGPU_INFO_FW_VPE: u32 = 0x1c;

/// AMDGPU_INFO_MMR_SE_INDEX_SHIFT (`read_mmr_reg.instance`).
pub const AMDGPU_INFO_MMR_SE_INDEX_SHIFT: u32 = 0;
/// AMDGPU_INFO_MMR_SE_INDEX_MASK; all ones means every SE.
pub const AMDGPU_INFO_MMR_SE_INDEX_MASK: u32 = 0xff;
/// AMDGPU_INFO_MMR_SH_INDEX_SHIFT.
pub const AMDGPU_INFO_MMR_SH_INDEX_SHIFT: u32 = 8;
/// AMDGPU_INFO_MMR_SH_INDEX_MASK; all ones means every SH.
pub const AMDGPU_INFO_MMR_SH_INDEX_MASK: u32 = 0xff;

/// AMDGPU_INFO_VIDEO_CAPS_DECODE.
pub const AMDGPU_INFO_VIDEO_CAPS_DECODE: u32 = 0;
/// AMDGPU_INFO_VIDEO_CAPS_ENCODE.
pub const AMDGPU_INFO_VIDEO_CAPS_ENCODE: u32 = 1;

/// AMDGPU_VRAM_TYPE_UNKNOWN.
pub const AMDGPU_VRAM_TYPE_UNKNOWN: u32 = 0;
/// AMDGPU_VRAM_TYPE_GDDR1.
pub const AMDGPU_VRAM_TYPE_GDDR1: u32 = 1;
/// AMDGPU_VRAM_TYPE_DDR2.
pub const AMDGPU_VRAM_TYPE_DDR2: u32 = 2;
/// AMDGPU_VRAM_TYPE_GDDR3.
pub const AMDGPU_VRAM_TYPE_GDDR3: u32 = 3;
/// AMDGPU_VRAM_TYPE_GDDR4.
pub const AMDGPU_VRAM_TYPE_GDDR4: u32 = 4;
/// AMDGPU_VRAM_TYPE_GDDR5.
pub const AMDGPU_VRAM_TYPE_GDDR5: u32 = 5;
/// AMDGPU_VRAM_TYPE_DDR3.
pub const AMDGPU_VRAM_TYPE_DDR3: u32 = 7;

/// AMDGPU_FAMILY_SI: Hainan, Oland, Verde, Pitcairn, Tahiti.
pub const AMDGPU_FAMILY_SI: u32 = 110;

/// sizeof(struct drm_amdgpu_info_hw_ip).
pub const HW_IP_INFO_BYTES: usize = 32;
/// sizeof(struct drm_amdgpu_info_firmware).
pub const FIRMWARE_INFO_BYTES: usize = 8;
/// sizeof(struct drm_amdgpu_info_vram_gtt).
pub const VRAM_GTT_BYTES: usize = 24;
/// sizeof(struct drm_amdgpu_memory_info): three 32-byte heap infos.
pub const MEMORY_INFO_BYTES: usize = 96;
/// sizeof(struct drm_amdgpu_info_gds).
pub const GDS_INFO_BYTES: usize = 32;
/// sizeof(struct drm_amdgpu_info_vce_clock_table): 6 * 16 + 8.
pub const VCE_CLOCK_TABLE_BYTES: usize = 104;
/// sizeof(struct drm_amdgpu_info_video_caps): 8 codecs * 24.
pub const VIDEO_CAPS_BYTES: usize = 192;
