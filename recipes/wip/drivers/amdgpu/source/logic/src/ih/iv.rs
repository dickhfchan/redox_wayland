/*
 * Copyright 2014-2015 Advanced Micro Devices, Inc.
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
//! SI interrupt vectors: decoding and the source IDs the driver handles.
//!
//! Ported from Linux amdgpu (MIT, notice above):
//! `si_ih_decode_iv` (si_ih.c) and the `amdgpu_irq_add_id` registrations and
//! handlers in gfx_v6_0.c (181 EOP, 184/185 privileged reg/instr),
//! si_dma.c (224/244 trap), gmc_v6_0.c (146/147 VM fault) and dce_v6_0.c
//! (1..6 CRTC vblank/vline, 8..18 page flip, 42 hotplug).

/// Size of one IV ring entry: four dwords.
pub const IV_ENTRY_BYTES: u32 = 16;

/// Legacy source IDs (AMDGPU_IRQ_CLIENTID_LEGACY).
pub mod src {
    /// CRTC 0 vblank/vline; CRTC n is `CRTC0 + n`.
    pub const CRTC0: u32 = 1;
    /// Page flip on CRTC 0; CRTC n is `PFLIP0 + 2n`.
    pub const PFLIP0: u32 = 8;
    /// Hot-plug detect; src_data is the HPD pin.
    pub const HPD: u32 = 42;
    /// VM protection fault.
    pub const VM_FAULT: u32 = 146;
    /// VM protection fault (second ID).
    pub const VM_FAULT_2: u32 = 147;
    /// CP end of pipe (fence written).
    pub const CP_EOP: u32 = 181;
    /// CP privileged register access.
    pub const CP_PRIV_REG: u32 = 184;
    /// CP privileged / illegal instruction (bad opcode).
    pub const CP_PRIV_INST: u32 = 185;
    /// DMA engine 0 trap.
    pub const DMA0_TRAP: u32 = 224;
    /// DMA engine 1 trap.
    pub const DMA1_TRAP: u32 = 244;
}

/// DCE6 has at most six CRTCs and six HPD pins.
const MAX_CRTCS: u32 = 6;

/// `struct amdgpu_iv_entry`, the fields SI fills in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IvEntry {
    /// Always 0 (legacy client) on SI.
    pub client_id: u8,
    /// Interrupt source, dw0 bits 7:0.
    pub src_id: u32,
    /// Source data, dw1 bits 27:0.
    pub src_data: u32,
    /// Ring, dw2 bits 7:0.
    pub ring_id: u8,
    /// VMID, dw2 bits 15:8.
    pub vmid: u8,
    /// Always 0: SI IVs have no PASID.
    pub pasid: u16,
}

/// Decode the four little-endian dwords of an IV entry.
pub fn decode_iv(dw: [u32; 4]) -> IvEntry {
    let [d0, d1, d2, _] = dw;
    IvEntry {
        client_id: 0,
        src_id: d0 & 0xFF,
        src_data: d1 & 0x0FFF_FFFF,
        ring_id: d2.to_le_bytes()[0],
        vmid: d2.to_le_bytes()[1],
        pasid: 0,
    }
}

/// Which CP ring an end-of-pipe IV is for (`gfx_v6_0_eop_irq`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EopRing {
    /// ring_id 0: the GFX ring.
    Gfx,
    /// ring_id 1 or 2: compute ring 0 or 1.
    Compute(u8),
    /// Anything else (Linux ignores it).
    Other(u8),
}

/// A CRTC interrupt's kind (`dce_v6_0_crtc_irq`, by src_data).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrtcEvent {
    /// src_data 0.
    Vblank,
    /// src_data 1.
    Vline,
    /// Anything else (Linux logs it as unhandled).
    Other(u32),
}

/// What an IV means to the driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrqSource {
    /// Display controller `crtc` (0-based).
    Crtc {
        /// CRTC index.
        crtc: u8,
        /// Vblank, vline or other.
        event: CrtcEvent,
    },
    /// Page flip done on `crtc` (0-based).
    PageFlip {
        /// CRTC index.
        crtc: u8,
    },
    /// Hot-plug on HPD pin `hpd` (0-based).
    Hotplug {
        /// HPD pin.
        hpd: u8,
    },
    /// VM protection fault; read VM_CONTEXT1_PROTECTION_FAULT_* for details.
    VmFault {
        /// 146 or 147.
        src_id: u32,
        /// src_data.
        data: u32,
    },
    /// A fence was written on a CP ring.
    CpEndOfPipe(EopRing),
    /// The CP hit a privileged register access.
    CpPrivilegedReg {
        /// Ring the CP was executing.
        ring_id: u8,
    },
    /// The CP hit a privileged or illegal instruction.
    CpPrivilegedInst {
        /// Ring the CP was executing.
        ring_id: u8,
    },
    /// A DMA engine trap (fence written on a DMA ring).
    DmaTrap {
        /// Engine 0 or 1.
        instance: u8,
    },
    /// No handler: Linux drops these.
    Unknown {
        /// Source ID.
        src_id: u32,
        /// Source data.
        data: u32,
    },
}

/// `n` as a u8 if below `limit`.
fn index_below(n: u32, limit: u32) -> Option<u8> {
    (n < limit).then(|| u8::try_from(n).ok()).flatten()
}

fn crtc_event(data: u32) -> CrtcEvent {
    match data {
        0 => CrtcEvent::Vblank,
        1 => CrtcEvent::Vline,
        other => CrtcEvent::Other(other),
    }
}

fn eop_ring(ring_id: u8) -> EopRing {
    match ring_id {
        0 => EopRing::Gfx,
        1 | 2 => EopRing::Compute(ring_id - 1),
        other => EopRing::Other(other),
    }
}

/// Map a decoded IV to its handler, as `amdgpu_irq_dispatch` would.
pub fn classify(e: &IvEntry) -> IrqSource {
    let unknown = IrqSource::Unknown {
        src_id: e.src_id,
        data: e.src_data,
    };
    let display = e.src_id.wrapping_sub(src::CRTC0);
    let flip = e.src_id.wrapping_sub(src::PFLIP0);
    match e.src_id {
        _ if display < MAX_CRTCS => {
            index_below(display, MAX_CRTCS).map_or(unknown, |crtc| IrqSource::Crtc {
                crtc,
                event: crtc_event(e.src_data),
            })
        }
        _ if flip < 2 * MAX_CRTCS && flip.is_multiple_of(2) => {
            index_below(flip / 2, MAX_CRTCS).map_or(unknown, |crtc| IrqSource::PageFlip { crtc })
        }
        src::HPD => {
            index_below(e.src_data, MAX_CRTCS).map_or(unknown, |hpd| IrqSource::Hotplug { hpd })
        }
        src::VM_FAULT | src::VM_FAULT_2 => IrqSource::VmFault {
            src_id: e.src_id,
            data: e.src_data,
        },
        src::CP_EOP => IrqSource::CpEndOfPipe(eop_ring(e.ring_id)),
        src::CP_PRIV_REG => IrqSource::CpPrivilegedReg { ring_id: e.ring_id },
        src::CP_PRIV_INST => IrqSource::CpPrivilegedInst { ring_id: e.ring_id },
        src::DMA0_TRAP => IrqSource::DmaTrap { instance: 0 },
        src::DMA1_TRAP => IrqSource::DmaTrap { instance: 1 },
        _ => unknown,
    }
}
