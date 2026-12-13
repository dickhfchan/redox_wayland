/*
 * Copyright 2014-2016 Advanced Micro Devices, Inc.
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
//! VM protection faults (M5b2).
//!
//! Ported from Linux amdgpu gmc_v6_0.c (MIT, notice above):
//! `gmc_v6_0_process_interrupt` (read VM_CONTEXT1_PROTECTION_FAULT_ADDR
//! and _STATUS, then `WREG32_P(mmVM_CONTEXT1_CNTL2, 1, ~1)` to clear
//! them; nothing to report when both read 0) and the fields
//! `gmc_v6_0_vm_decode_fault` prints (gmc_6_0_sh_mask.h).

/// VM_CONTEXT1_PROTECTION_FAULT_STATUS fields.
const PROTECTIONS_MASK: u32 = 0xFF;
const CLIENT_ID_MASK: u32 = 0xFF << 12;
const CLIENT_RW: u32 = 1 << 24;
const VMID_MASK: u32 = 0xF << 25;

/// A decoded fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmFault {
    /// The faulting VMID.
    pub vmid: u32,
    /// MEMORY_CLIENT_ID.
    pub client_id: u32,
    /// MEMORY_CLIENT_RW: a write.
    pub write: bool,
    /// PROTECTIONS: which checks failed.
    pub protections: u32,
    /// The faulting page's address in bytes.
    pub addr: u64,
    /// The raw status register.
    pub status: u32,
}

/// The fault in `status` and the page number `addr_reg`, if any.
pub fn decode_fault(status: u32, addr_reg: u32) -> Option<VmFault> {
    if status == 0 && addr_reg == 0 {
        return None;
    }
    Some(VmFault {
        vmid: (status & VMID_MASK) >> 25,
        client_id: (status & CLIENT_ID_MASK) >> 12,
        write: status & CLIENT_RW != 0,
        protections: status & PROTECTIONS_MASK,
        addr: u64::from(addr_reg) << 12,
        status,
    })
}

/// VM_CONTEXT1_CNTL2 with CLEAR_PROTECTION_FAULT_STATUS_ADDR (bit 0) set.
pub const fn clear_value(cntl2: u32) -> u32 {
    cntl2 | 1
}
