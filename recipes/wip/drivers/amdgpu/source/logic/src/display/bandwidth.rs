/*
 * Copyright 2015 Advanced Micro Devices, Inc.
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
//! Line buffer split and display watermarks for one CRTC.
//!
//! Ported from Linux dce_v6_0.c (MIT, notice above):
//! `dce_v6_0_line_buffer_adjust`, `si_get_number_of_dram_channels` and
//! `dce_v6_0_program_watermarks` with its bandwidth helpers. Simplified:
//! no scaling (vsc = hsc = 1, vtaps = 1, i.e. RMX_OFF), 4 bytes per pixel
//! (Linux hard-codes that too), `disp_priority` 0. Linux's 20.12 overflow
//! (e.g. `dfixed_const(yclk)` wraps above 1048 MHz) is reproduced on
//! purpose so register values can be compared with a Linux dump.
//! `dce_v6_0_line_buffer_adjust` polls DMIF_BUFFERS_ALLOCATION_COMPLETED
//! after its writes; the daemon does that poll.
use alloc::vec;
use alloc::vec::Vec;

use super::fixed::{div, fx, mul, trunc};
use super::regs::{self, crtc as f, CRTC_OFFSETS};
use crate::RegWrite;

/// `dce_v6_0_line_buffer_adjust`: the two writes and the line buffer size
/// in pixels. `other_active` is whether the paired CRTC (0/1, 2/3, 4/5)
/// has a mode; Linux passes the pair's mode pointer, which is never NULL,
/// so it always picks the half split.
pub fn line_buffer_writes(
    crtc: usize,
    enabled: bool,
    other_active: bool,
) -> Option<(Vec<RegWrite>, u32)> {
    let off = *CRTC_OFFSETS.get(crtc)?;
    let (config, alloc, size) = match (enabled, other_active) {
        (true, true) => (0, 1, 4096 * 2),
        (true, false) => (2, 2, 8192 * 2),
        (false, _) => (0, 0, 0),
    };
    let pipe = regs::PIPE0_DMIF_BUFFER_CONTROL + 8 * u32::try_from(crtc).ok()?;
    let writes = vec![
        RegWrite::new(
            regs::DC_LB_MEMORY_SPLIT + off,
            config << f::LB_MEMORY_CONFIG_SHIFT,
        ),
        RegWrite::new(pipe, alloc),
    ];
    Some((writes, size))
}

/// `si_get_number_of_dram_channels` from an MC_SHARED_CHMAP value.
pub fn dram_channels(mc_shared_chmap: u32) -> u32 {
    match (mc_shared_chmap & regs::NOOFCHAN_MASK) >> regs::NOOFCHAN_SHIFT {
        1 => 2,
        2 => 4,
        3 => 8,
        4 => 3,
        5 => 6,
        6 => 10,
        7 => 12,
        8 => 16,
        _ => 1,
    }
}

/// Inputs to [`compute_watermarks`]; memory/engine clocks in 10 kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatermarkParams {
    /// Mode pixel clock (kHz).
    pub clock_khz: u32,
    /// crtc_hdisplay.
    pub hdisplay: u32,
    /// crtc_htotal.
    pub htotal: u32,
    /// Interlaced mode (no effect without vertical scaling).
    pub interlaced: bool,
    /// From [`line_buffer_writes`].
    pub lb_size: u32,
    /// Number of enabled CRTCs.
    pub num_heads: u32,
    /// From [`dram_channels`].
    pub dram_channels: u32,
    /// High (DPM performance) mclk.
    pub high_mclk: u32,
    /// High sclk.
    pub high_sclk: u32,
    /// Low (DPM power-saving) mclk.
    pub low_mclk: u32,
    /// Low sclk.
    pub low_sclk: u32,
}

/// What `dce_v6_0_program_watermarks` programs and remembers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watermarks {
    /// Urgency low watermark A (ns, high clocks).
    pub latency_a: u32,
    /// Urgency low watermark B (ns, low clocks).
    pub latency_b: u32,
    /// Line time (ns), also the urgency high watermark.
    pub line_time: u32,
    /// PRIORITY_A_CNT.
    pub priority_a_cnt: u32,
    /// PRIORITY_B_CNT.
    pub priority_b_cnt: u32,
    /// Lines the line buffer leads scanout by.
    pub lb_vblank_lead_lines: u32,
}

impl Watermarks {
    /// The values for a disabled CRTC.
    pub const fn disabled() -> Self {
        Self {
            latency_a: 0,
            latency_b: 0,
            line_time: 0,
            priority_a_cnt: f::PRIORITY_OFF,
            priority_b_cnt: f::PRIORITY_OFF,
            lb_vblank_lead_lines: 0,
        }
    }
}

/// Why watermarks could not be computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatermarkError {
    /// A clock, size or head count is zero (Linux would divide by zero).
    ZeroInput,
}

/// `struct dce6_wm_params` for one clock level.
struct Wm {
    yclk: u32,
    sclk: u32,
    disp_clk: u32,
    src_width: u32,
    active_time: u32,
    blank_time: u32,
    num_heads: u32,
    lb_size: u32,
    dram_channels: u32,
}

const BYTES_PER_PIXEL: u32 = 4;

fn dram_bandwidth(w: &Wm, efficiency_tenths: u32) -> u32 {
    let yclk = div(fx(w.yclk), fx(1000));
    let channels = fx(w.dram_channels.wrapping_mul(4));
    let eff = div(fx(efficiency_tenths), fx(10));
    trunc(mul(mul(channels, yclk), eff))
}

fn data_return_bandwidth(w: &Wm) -> u32 {
    let sclk = div(fx(w.sclk), fx(1000));
    let eff = div(fx(8), fx(10));
    trunc(mul(mul(fx(32), sclk), eff))
}

fn dmif_request_bandwidth(w: &Wm) -> u32 {
    let disp = div(fx(w.disp_clk), fx(1000));
    let eff = div(fx(8), fx(10));
    trunc(mul(mul(fx(32), disp), eff))
}

fn available_bandwidth(w: &Wm) -> u32 {
    dram_bandwidth(w, 7)
        .min(data_return_bandwidth(w))
        .min(dmif_request_bandwidth(w))
}

fn average_bandwidth(w: &Wm) -> u32 {
    let line_time = div(fx(w.active_time.wrapping_add(w.blank_time)), fx(1000));
    let bw = mul(mul(fx(w.src_width), fx(BYTES_PER_PIXEL)), fx(1));
    trunc(div(bw, line_time))
}

/// `dce_v6_0_latency_watermark` (ns).
fn latency_watermark(w: &Wm) -> u32 {
    let mc_latency = 2000u32;
    let available = available_bandwidth(w).max(1);
    let worst_chunk = 512 * 8 * 1000 / available;
    let cursor_pair = 128 * 4 * 1000 / available;
    let dc_latency = 40_000_000 / w.disp_clk;
    let others = (w.num_heads.wrapping_add(1))
        .wrapping_mul(worst_chunk)
        .wrapping_add(w.num_heads.wrapping_mul(cursor_pair));
    let latency = mc_latency.wrapping_add(others).wrapping_add(dc_latency);
    // vsc = 1, vtaps = 1: two source lines per destination line.
    let max_src_lines = 2;
    let per_head = trunc(div(fx(available), fx(w.num_heads)));
    let dmif = (12288u64 * u64::from(w.disp_clk) / u64::from(mc_latency + 512)) as u32;
    let lb_fill_bw = per_head
        .min(dmif)
        .min(w.disp_clk.wrapping_mul(BYTES_PER_PIXEL) / 1000);
    let a = fx(w.src_width.wrapping_mul(max_src_lines * BYTES_PER_PIXEL));
    let b = div(fx(lb_fill_bw), fx(1000));
    let line_fill_time = trunc(div(a, b));
    latency.wrapping_add(line_fill_time.saturating_sub(w.active_time))
}

/// The three checks that force display priority high.
fn fits(w: &Wm) -> bool {
    let avg = average_bandwidth(w);
    let parts = w.lb_size / w.src_width;
    let tolerant = if parts <= 2 { 1 } else { 2 };
    let line = w.active_time.wrapping_add(w.blank_time);
    let hiding = line.wrapping_mul(tolerant).wrapping_add(w.blank_time);
    avg <= dram_bandwidth(w, 3) / w.num_heads
        && avg <= available_bandwidth(w) / w.num_heads
        && latency_watermark(w) <= hiding
}

fn priority_mark(clock_khz: u32, latency: u32) -> u32 {
    let b = div(fx(clock_khz), fx(1000));
    let c = mul(mul(fx(latency), b), fx(1));
    trunc(div(div(c, fx(1000)), fx(16)))
}

fn level(p: &WatermarkParams, mclk: u32, sclk: u32, active: u32, line: u32) -> Wm {
    Wm {
        yclk: mclk.wrapping_mul(10),
        sclk: sclk.wrapping_mul(10),
        disp_clk: p.clock_khz,
        src_width: p.hdisplay,
        active_time: active,
        blank_time: line.saturating_sub(active),
        num_heads: p.num_heads,
        lb_size: p.lb_size,
        dram_channels: p.dram_channels,
    }
}

/// `dce_v6_0_program_watermarks`' computation for an enabled CRTC.
pub fn compute_watermarks(p: &WatermarkParams) -> Result<Watermarks, WatermarkError> {
    let inputs = [
        p.clock_khz,
        p.hdisplay,
        p.num_heads,
        p.high_mclk,
        p.high_sclk,
        p.low_mclk,
        p.low_sclk,
    ];
    if inputs.contains(&0) {
        return Err(WatermarkError::ZeroInput);
    }
    let clock = u64::from(p.clock_khz);
    let active = (u64::from(p.hdisplay) * 1_000_000 / clock).min(u64::from(u32::MAX)) as u32;
    let line = (u64::from(p.htotal) * 1_000_000 / clock).min(65535) as u32;
    let high = level(p, p.high_mclk, p.high_sclk, active, line);
    let low = level(p, p.low_mclk, p.low_sclk, active, line);
    let latency_a = latency_watermark(&high).min(65535);
    let latency_b = latency_watermark(&low).min(65535);
    let force = if fits(&high) && fits(&low) {
        0
    } else {
        f::PRIORITY_ALWAYS_ON
    };
    Ok(Watermarks {
        latency_a,
        latency_b,
        line_time: line,
        priority_a_cnt: force | (priority_mark(p.clock_khz, latency_a) & f::PRIORITY_MARK_MASK),
        priority_b_cnt: force | (priority_mark(p.clock_khz, latency_b) & f::PRIORITY_MARK_MASK),
        lb_vblank_lead_lines: p.lb_size.div_ceil(p.hdisplay),
    })
}

/// The register writes of `dce_v6_0_program_watermarks`, given the
/// DPG_PIPE_ARBITRATION_CONTROL3 value read first.
pub fn watermark_writes(crtc: usize, wm: &Watermarks, arb_control3: u32) -> Option<Vec<RegWrite>> {
    let off = *CRTC_OFFSETS.get(crtc)?;
    let arb = regs::DPG_PIPE_ARBITRATION_CONTROL3 + off;
    let urgency = regs::DPG_PIPE_URGENCY_CONTROL + off;
    let select = |n: u32| {
        (arb_control3 & !(3 << f::URGENCY_WATERMARK_MASK_SHIFT))
            | (n << f::URGENCY_WATERMARK_MASK_SHIFT)
    };
    let high = wm.line_time << f::URGENCY_HIGH_WATERMARK_SHIFT;
    Some(vec![
        RegWrite::new(arb, select(1)),
        RegWrite::new(urgency, wm.latency_a | high),
        RegWrite::new(arb, select(2)),
        RegWrite::new(urgency, wm.latency_b | high),
        RegWrite::new(arb, arb_control3),
        RegWrite::new(regs::PRIORITY_A_CNT + off, wm.priority_a_cnt),
        RegWrite::new(regs::PRIORITY_B_CNT + off, wm.priority_b_cnt),
    ])
}
