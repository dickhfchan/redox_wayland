//! The gfx ring on hardware: start the CP on it (`gfx_v6_0_cp_gfx_resume`
//! and `gfx_v6_0_cp_gfx_start`), then the probe tests: the scratch
//! register ring test, the IB test, and back-to-back fences, each waited
//! for by its end-of-pipe interrupt (src 181) as M3 did for the DMA trap.
use std::sync::atomic::{fence, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use amdgpu_logic::gfx::cp::{self, regs as cpregs, GfxRingInit};
use amdgpu_logic::gfx::pm4::GfxError;
use amdgpu_logic::gfx::regs::GFX_STATUS_REGS;
use amdgpu_logic::gfx::rlc::regs as rlcregs;
use amdgpu_logic::gfx::{clearstate, pm4};
use amdgpu_logic::ih::{classify, EopRing, IrqSource, IvEntry};
use amdgpu_logic::step::RegStep;

use super::{run_gfx, M4c};
use crate::m3::dma::{dbg, wait_for, DMA_WAIT, POISON};
use crate::m3::{drain, log_entries, M3};
use crate::mmio::Mmio;
use crate::steps::{self, StepResult};

/// Writeback dwords after M3's: the CP's rptr, the gfx fence.
const WB_CP_RPTR: usize = 256;
pub(crate) const WB_GFX_FENCE: usize = 320;
/// How long the CP gets to read what was submitted.
const CP_WAIT: Duration = Duration::from_millis(100);
/// How long IVs are drained, waiting for an end-of-pipe one.
const EOP_DRAIN: Duration = Duration::from_millis(20);
/// Fences in `gfx-fences`.
const FENCES: u32 = 3;
/// What the scratch tests leave in SCRATCH_REG0.
const SCRATCH_DONE: u32 = 0xDEAD_BEEF;

/// Where the CP is: for the logs of a failure.
pub(crate) fn cp_state(mmio: &mut Mmio, m3: &M3, g: &M4c) -> String {
    let mut out: Vec<String> = GFX_STATUS_REGS
        .iter()
        .map(|&(name, reg)| format!("{name} {:#010x}", mmio.rreg(reg)))
        .collect();
    out.push(format!("CP_ME_CNTL {:#x}", mmio.rreg(cpregs::CP_ME_CNTL)));
    out.push(format!("RLC_STAT {:#x}", mmio.rreg(rlcregs::RLC_STAT)));
    out.push(format!(
        "CP_RB0_RPTR {:#x} (writeback {:#x}), wptr {:#x}",
        mmio.rreg(cpregs::CP_RB0_RPTR),
        m3.mem.wb_read(WB_CP_RPTR),
        g.ring.wptr()
    ));
    out.join(", ")
}

/// Put `dwords` on the ring (padded with type-2 NOPs) and move WPTR.
fn submit(mmio: &mut Mmio, g: &mut M4c, dwords: &[u32]) -> StepResult<()> {
    let rptr = mmio.rreg(cpregs::CP_RB0_RPTR);
    let s = g.ring.submit(dwords, rptr).map_err(dbg)?;
    place(mmio, g, &s)
}

/// [`submit`] for jobs: while the ring is full, wait up to `wait` for the
/// CP to read on.
pub(crate) fn submit_waiting(
    mmio: &mut Mmio,
    g: &mut M4c,
    dwords: &[u32],
    wait: Duration,
) -> StepResult<()> {
    let start = Instant::now();
    loop {
        let rptr = mmio.rreg(cpregs::CP_RB0_RPTR);
        match g.ring.submit(dwords, rptr) {
            Ok(s) => return place(mmio, g, &s),
            Err(GfxError::RingFull) if start.elapsed() < wait => {
                thread::sleep(Duration::from_micros(50));
            }
            Err(e) => return Err(format!("gfx ring: {e:?} (rptr {rptr:#x})")),
        }
    }
}

/// Write a submission's ring entries, then WPTR.
fn place(mmio: &mut Mmio, g: &mut M4c, s: &cp::Submission) -> StepResult<()> {
    let base = g.ring_mem.virt().cast::<u32>();
    for &(i, v) in &s.entries {
        let i = i as usize;
        assert!(i < g.ring_mem.len());
        // SAFETY: `i < len` dwords of the live ring.
        unsafe { base.add(i).write_volatile(v) };
    }
    // The ring writes must be visible before the CP is told of them.
    fence(Ordering::SeqCst);
    steps::run_logged(mmio, "M4c wptr", &s.wptr)
}

/// Wait until the CP has read up to wptr; how long it took.
fn wait_idle(mmio: &mut Mmio, m3: &M3, g: &M4c) -> StepResult<Duration> {
    let start = Instant::now();
    loop {
        if g.ring.is_idle(mmio.rreg(cpregs::CP_RB0_RPTR)) {
            return Ok(start.elapsed());
        }
        if start.elapsed() > CP_WAIT {
            return Err(format!(
                "the CP did not read the ring in {} ms: {}",
                CP_WAIT.as_millis(),
                cp_state(mmio, m3, g)
            ));
        }
        thread::sleep(Duration::from_micros(50));
    }
}

/// `gfx_v6_0_cp_gfx_resume` and `gfx_v6_0_cp_gfx_start`: program ring 0,
/// ME_INITIALIZE, unhalt, then the clear-state preamble; wait for the CP
/// to read it all.
pub(super) fn start_step(mmio: &mut Mmio, m3: &mut M3, g: &mut M4c) -> StepResult<()> {
    m3.mem.wb_write(WB_CP_RPTR, POISON);
    let init = GfxRingInit {
        ring_addr: g.ring_mc,
        rptr_addr: m3.mem.wb_mc_at(WB_CP_RPTR),
    };
    let s = g.ring.resume_steps(&init).map_err(dbg)?;
    run_gfx(mmio, "M4c cp-resume", &s)?;
    let me_init = pm4::me_initialize_packets(cp::PITCAIRN_MAX_HW_CONTEXTS).map_err(dbg)?;
    submit(mmio, g, &me_init)?;
    run_gfx(mmio, "M4c cp-enable", &cp::gfx_enable(true))?;
    let preamble = clearstate::gfx_start_preamble();
    submit(mmio, g, &preamble)?;
    let took = wait_idle(mmio, m3, g)?;
    log::info!(
        "amdgpud: M4c cp-start: CP_RB0_CNTL {:#x}, ME_INITIALIZE + {} preamble dwords read \
         in {} us (rptr {:#x}, writeback {:#x}); {}",
        cp::rb_cntl(cp::GFX_RING_BYTES),
        preamble.len(),
        took.as_micros(),
        mmio.rreg(cpregs::CP_RB0_RPTR),
        m3.mem.wb_read(WB_CP_RPTR),
        cp_state(mmio, m3, g)
    );
    Ok(())
}

/// `gfx_v6_0_ring_test_ring`: SET_CONFIG_REG SCRATCH_REG0 from the ring.
pub(super) fn ring_test_step(mmio: &mut Mmio, m3: &mut M3, g: &mut M4c) -> StepResult<()> {
    let t = cp::scratch_test();
    mmio.wreg(t.init.reg, t.init.value);
    let start = Instant::now();
    submit(mmio, g, &t.packets)?;
    let r = steps::run_logged(mmio, "M4c ring-test", &[RegStep::Poll(t.poll)]);
    let took = start.elapsed();
    let got = mmio.rreg(cpregs::SCRATCH_REG0);
    log::info!(
        "amdgpud: M4c ring-test: SCRATCH_REG0 {got:#x} (want {SCRATCH_DONE:#x}) after {} us",
        took.as_micros()
    );
    r.map_err(|e| format!("{e}; {}", cp_state(mmio, m3, g)))
}

fn is_gfx_eop(e: &IvEntry) -> bool {
    matches!(classify(e), IrqSource::CpEndOfPipe(EopRing::Gfx))
}

/// Drain IVs until `want` gfx end-of-pipe ones arrived or [`EOP_DRAIN`]
/// passed (the IV can land after the fence write and the MSI).
fn drain_until_eops(mmio: &mut Mmio, m3: &mut M3, want: usize) -> StepResult<Vec<IvEntry>> {
    let start = Instant::now();
    let mut all = Vec::new();
    loop {
        let (_, entries) = drain(mmio, &mut m3.ring, &m3.mem)?;
        all.extend(entries);
        if all.iter().filter(|e| is_gfx_eop(e)).count() >= want || start.elapsed() > EOP_DRAIN {
            return Ok(all);
        }
        thread::sleep(Duration::from_micros(200));
    }
}

/// Submit `frame`, whose last fence writes `seq` with an interrupt, and
/// wait for the fence, `eops` end-of-pipe IVs and an interrupt. How long
/// the interrupt took.
fn run_frame(
    mmio: &mut Mmio,
    m3: &mut M3,
    g: &mut M4c,
    frame: &[u32],
    seq: u32,
    eops: usize,
) -> StepResult<Duration> {
    let stale = m3.irq.flush()?;
    if stale > 0 {
        log::info!("amdgpud: M4c {stale} stale interrupt(s) acked before the submit");
    }
    submit(mmio, g, frame)?;
    let got = m3.irq.wait(DMA_WAIT);
    let written = wait_for(&m3.mem, WB_GFX_FENCE, seq, Duration::from_millis(10)).is_some();
    let entries = drain_until_eops(mmio, m3, eops)?;
    let seen = entries.iter().filter(|e| is_gfx_eop(e)).count();
    if seen != eops || entries.len() != eops {
        log_entries("M4c", &entries);
    }
    if !written {
        return Err(format!(
            "fence {seq:#x} not written (slot {:#x}); {}",
            m3.mem.wb_read(WB_GFX_FENCE),
            cp_state(mmio, m3, g)
        ));
    }
    if seen != eops {
        return Err(format!(
            "fence written but {seen} of {eops} end-of-pipe IVs"
        ));
    }
    let Some((token, took)) = got else {
        return Err("end-of-pipe IV written but no interrupt reached the driver".into());
    };
    m3.irq.ack(token)?;
    Ok(took)
}

/// `gfx_v6_0_ring_test_ib`: the scratch write from an IB, then a fence.
pub(super) fn ib_test_step(mmio: &mut Mmio, m3: &mut M3, g: &mut M4c) -> StepResult<()> {
    let t = cp::scratch_test();
    mmio.wreg(t.init.reg, t.init.value);
    let base = g.ib.virt().cast::<u32>();
    for (i, d) in pm4::scratch_write_packets().into_iter().enumerate() {
        // SAFETY: `i < 3` dwords of the live IB page.
        unsafe { base.add(i).write_volatile(d) };
    }
    steps::run_logged(mmio, "M4c eop-int", &[cp::eop_interrupt(true)])?;
    m3.mem.wb_write(WB_GFX_FENCE, POISON);
    g.seq += 1;
    let seq = g.seq;
    let frame = pm4::ib_test_frame(g.ib_mc, m3.mem.wb_mc_at(WB_GFX_FENCE), seq).map_err(dbg)?;
    let took = run_frame(mmio, m3, g, &frame, seq, 1)?;
    let got = mmio.rreg(cpregs::SCRATCH_REG0);
    log::info!(
        "amdgpud: M4c ib-test: IB at MC {:#x} left SCRATCH_REG0 {got:#x} (want {SCRATCH_DONE:#x}), \
         fence {seq:#x}, interrupt after {} us",
        g.ib_mc,
        took.as_micros()
    );
    if got != SCRATCH_DONE {
        return Err(format!("the IB's SET_CONFIG_REG left {got:#x}"));
    }
    Ok(())
}

/// [`FENCES`] interrupting fences back to back: every one raises an IV.
pub(super) fn fences_step(mmio: &mut Mmio, m3: &mut M3, g: &mut M4c) -> StepResult<()> {
    let addr = m3.mem.wb_mc_at(WB_GFX_FENCE);
    let mut frame = Vec::new();
    for _ in 0..FENCES {
        g.seq += 1;
        frame.extend(pm4::fence_packets(addr, g.seq.into(), false, true).map_err(dbg)?);
    }
    let seq = g.seq;
    let took = run_frame(mmio, m3, g, &frame, seq, FENCES as usize)?;
    log::info!(
        "amdgpud: M4c gfx-fences: {FENCES} fences to {seq:#x}, {FENCES} end-of-pipe IVs, \
         interrupt after {} us",
        took.as_micros()
    );
    Ok(())
}
