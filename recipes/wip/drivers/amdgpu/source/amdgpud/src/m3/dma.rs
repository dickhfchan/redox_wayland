//! M3 test interrupt: DMA engine 0 writes a fence, then TRAPs (src 224).
//!
//! `dma-write` first proves the engine fetches its ring through the GART
//! (`si_dma_ring_test_ring`), so a missing trap is not blamed on the
//! ring. `dma-trap` is one fence + TRAP; `dma-fences` three in one
//! submission, checked with `FenceRing` as `amdgpu_fence_process` would.
use std::sync::atomic::{fence, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use amdgpu_logic::fence::FenceRing;
use amdgpu_logic::ih::{regs as ih_regs, IhRing, IvEntry};
use amdgpu_logic::sdma::{
    count_traps, fence_trap, regs, stop_writes, write_packet, SdmaInit, SdmaRing,
};

use super::{
    drain, log_entries, write_all, GpuMem, DMA_RING_BYTES, STORM_WAIT, WB_DMA_RPTR, WB_DMA_TEST,
    WB_FENCE,
};
use crate::irq::{Irq, Token};
use crate::mmio::Mmio;
use crate::steps::StepResult;

/// Engine 0: its trap is IV src 224.
pub(crate) const INSTANCE: usize = 0;
/// What a slot holds before the engine writes it.
pub(crate) const POISON: u32 = 0xCAFE_DEAD;
/// What `dma-write` asks the engine to write.
const TEST_VALUE: u32 = 0xDEAD_BEEF;
/// First fence sequence number: distinct from zeroed memory.
const FENCE_START: u32 = 0xA3D0_0000;
/// How long the engine gets for a write, a fence or a trap.
pub(crate) const DMA_WAIT: Duration = Duration::from_millis(500);
/// How long a trap IV may trail its fence write.
const TRAP_IV_WAIT: Duration = Duration::from_millis(20);
/// How long the engine gets to report itself stopped.
const STOP_WAIT: Duration = Duration::from_millis(100);

pub(crate) fn dbg<E: std::fmt::Debug>(e: E) -> String {
    format!("{e:?}")
}

/// `si_dma_start` with the trap enabled.
pub(super) fn start_step(mmio: &mut Mmio, mem: &GpuMem) -> StepResult<SdmaRing> {
    let mut sdma = SdmaRing::new(INSTANCE, DMA_RING_BYTES as u32).map_err(dbg)?;
    let status_before = mmio.rreg(regs::DMA_STATUS_REG);
    let init = SdmaInit {
        instance: INSTANCE,
        ring_addr: mem.dma_ring_mc,
        rptr_addr: mem.wb_mc_at(WB_DMA_RPTR),
        dma_cntl: mmio.rreg(regs::DMA_CNTL),
    };
    let writes = sdma.start_writes(&init).map_err(dbg)?;
    write_all(mmio, &writes);
    let rb_cntl = mmio.rreg(regs::DMA_RB_CNTL);
    let rb_base = mmio.rreg(regs::DMA_RB_BASE);
    let dma_cntl = mmio.rreg(regs::DMA_CNTL);
    log::info!(
        "amdgpud: M3 dma-start: DMA_RB_CNTL {rb_cntl:#010x}, DMA_RB_BASE {rb_base:#010x}, \
         DMA_CNTL {dma_cntl:#010x} (was {:#010x}), DMA_IB_CNTL {:#010x}, RPTR {:#x}, WPTR {:#x}, \
         DMA_STATUS {:#010x} (was {status_before:#010x})",
        init.dma_cntl,
        mmio.rreg(regs::DMA_IB_CNTL),
        mmio.rreg(regs::DMA_RB_RPTR),
        mmio.rreg(regs::DMA_RB_WPTR),
        mmio.rreg(regs::DMA_STATUS_REG)
    );
    if rb_cntl & regs::RB_ENABLE == 0 {
        return Err("DMA ring reads back disabled".into());
    }
    if dma_cntl & regs::TRAP_ENABLE == 0 {
        return Err("DMA_CNTL.TRAP_ENABLE reads back clear".into());
    }
    if u64::from(rb_base) != mem.dma_ring_mc >> 8 {
        return Err(format!(
            "DMA_RB_BASE reads {rb_base:#x}, wrote {:#x}",
            mem.dma_ring_mc >> 8
        ));
    }
    Ok(sdma)
}

/// Copy a submission into the ring, then hand it over with DMA_RB_WPTR.
pub(crate) fn submit(
    mmio: &mut Mmio,
    sdma: &mut SdmaRing,
    mem: &mut GpuMem,
    dwords: &[u32],
) -> StepResult<()> {
    let s = sdma
        .submit(dwords, mmio.rreg(regs::DMA_RB_RPTR))
        .map_err(dbg)?;
    let base = mem.dma_ring.virt().cast::<u32>();
    for &(i, v) in &s.entries {
        let i = i as usize;
        assert!(i < DMA_RING_BYTES / 4);
        // SAFETY: `i` is inside the live DMA ring; the engine reads it.
        unsafe { base.add(i).write_volatile(v) };
    }
    // The ring writes must be visible before the engine is told of them.
    fence(Ordering::SeqCst);
    mmio.wreg(s.wptr.reg, s.wptr.value);
    Ok(())
}

/// How long until writeback dword `slot` holds `want`, if it does in time.
pub(crate) fn wait_for(
    mem: &GpuMem,
    slot: usize,
    want: u32,
    timeout: Duration,
) -> Option<Duration> {
    let start = Instant::now();
    loop {
        if mem.wb_read(slot) == want {
            return Some(start.elapsed());
        }
        if start.elapsed() > timeout {
            return None;
        }
        thread::sleep(Duration::from_micros(50));
    }
}

/// Where the engine is: for the logs of a failure.
pub(crate) fn engine_state(mmio: &mut Mmio, mem: &GpuMem, sdma: &SdmaRing) -> String {
    format!(
        "DMA_RB_RPTR {:#x}, rptr writeback {:#x}, wptr {:#x}, DMA_STATUS {:#010x}",
        mmio.rreg(regs::DMA_RB_RPTR),
        mem.wb_read(WB_DMA_RPTR),
        sdma.wptr_bytes(),
        mmio.rreg(regs::DMA_STATUS_REG)
    )
}

/// `si_dma_ring_test_ring`: one WRITE packet to the writeback page.
pub(super) fn write_step(
    mmio: &mut Mmio,
    sdma: &mut SdmaRing,
    mem: &mut GpuMem,
    ring: &mut IhRing,
) -> StepResult<()> {
    mem.wb_write(WB_DMA_TEST, POISON);
    let packet = write_packet(mem.wb_mc_at(WB_DMA_TEST), TEST_VALUE).map_err(dbg)?;
    submit(mmio, sdma, mem, &packet)?;
    let took = wait_for(mem, WB_DMA_TEST, TEST_VALUE, DMA_WAIT);
    let state = engine_state(mmio, mem, sdma);
    let (raw, entries) = drain(mmio, ring, mem)?;
    log_entries("dma-write", &entries);
    let Some(took) = took else {
        return Err(format!(
            "the engine did not write {TEST_VALUE:#x} (slot holds {:#x}); {state}",
            mem.wb_read(WB_DMA_TEST)
        ));
    };
    log::info!(
        "amdgpud: M3 dma-write: {TEST_VALUE:#x} written after {} us; {state}; {} IVs (wptr {raw:#x})",
        took.as_micros(),
        entries.len()
    );
    Ok(())
}

/// One fence + TRAP: the fence value, the IV and the MSI must all arrive.
pub(super) fn trap_step(
    mmio: &mut Mmio,
    irq: &Irq,
    sdma: &mut SdmaRing,
    mem: &mut GpuMem,
    ring: &mut IhRing,
) -> StepResult<(Token, FenceRing)> {
    let mut fences = FenceRing::with_start(16, 1, FENCE_START).map_err(dbg)?;
    let stale = irq.flush()?;
    mem.wb_write(WB_FENCE, POISON);
    let seq = fences.emit().map_err(dbg)?;
    let packet = fence_trap(mem.wb_mc_at(WB_FENCE), seq).map_err(dbg)?;
    submit(mmio, sdma, mem, &packet)?;
    let got = irq.wait(DMA_WAIT);
    let written = wait_for(mem, WB_FENCE, seq, Duration::from_millis(10)).is_some();
    // The TRAP follows the FENCE: give its IV time to land before judging.
    let (raw, entries) = drain_until_trap(mmio, ring, mem)?;
    let state = engine_state(mmio, mem, sdma);
    log_entries("dma-trap", &entries);
    let traps = count_traps(&entries, INSTANCE as u8);
    let value = mem.wb_read(WB_FENCE);
    log::info!(
        "amdgpud: M3 dma-trap: interrupt {}, fence {value:#x} (want {seq:#x}), {traps} trap IV(s), \
         IH wptr {raw:#x}, {stale} stale interrupt(s) acked before the submit; {state}",
        got.map_or("none".into(), |(_, t)| format!("after {} us", t.as_micros()))
    );
    if !written {
        return Err(format!("the engine did not write the fence; {state}"));
    }
    if traps == 0 {
        return Err(format!(
            "fence written but no trap IV in the IH ring (writeback wptr {raw:#x}, IH_RB_WPTR {:#x}, \
             {} other IVs)",
            mmio.rreg(ih_regs::IH_RB_WPTR),
            entries.len()
        ));
    }
    let Some((token, _)) = got else {
        return Err("the trap IV was written but no interrupt reached the driver".into());
    };
    let signaled = fences.process(value).map_err(dbg)?;
    if !fences.is_signaled(seq) || signaled.count != 1 {
        return Err(format!("fence bookkeeping: {signaled:?}"));
    }
    Ok((token, fences))
}

/// Drain the IH ring until a trap IV of ours shows up, or `TRAP_IV_WAIT`.
pub(crate) fn drain_until_trap(
    mmio: &mut Mmio,
    ring: &mut IhRing,
    mem: &GpuMem,
) -> StepResult<(u32, Vec<IvEntry>)> {
    let deadline = Instant::now() + TRAP_IV_WAIT;
    let mut all = Vec::new();
    loop {
        let (raw, entries) = drain(mmio, ring, mem)?;
        all.extend(entries);
        if count_traps(&all, INSTANCE as u8) > 0 || Instant::now() > deadline {
            return Ok((raw, all));
        }
        thread::sleep(Duration::from_micros(100));
    }
}

/// After the EOI no further trap may arrive.
pub(super) fn ack_step(
    mmio: &mut Mmio,
    irq: &Irq,
    ring: &mut IhRing,
    mem: &GpuMem,
    token: Token,
) -> StepResult<()> {
    irq.ack(token)?;
    let interrupts = irq.count(STORM_WAIT)?;
    let (raw, entries) = drain(mmio, ring, mem)?;
    log_entries("ih-ack", &entries);
    let traps = count_traps(&entries, INSTANCE as u8);
    log::info!(
        "amdgpud: M3 ih-ack: {interrupts} interrupts and {traps} trap IVs in {} ms after the ack \
         (wptr {raw:#x})",
        STORM_WAIT.as_millis()
    );
    if traps > 0 {
        return Err(format!("{traps} more trap IVs after a single TRAP"));
    }
    Ok(())
}

/// Three fences + TRAPs in one submission: all three IVs, the last seq.
pub(super) fn fences_step(
    mmio: &mut Mmio,
    irq: &Irq,
    sdma: &mut SdmaRing,
    mem: &mut GpuMem,
    ring: &mut IhRing,
    fences: &mut FenceRing,
) -> StepResult<()> {
    let addr = mem.wb_mc_at(WB_FENCE);
    let mut dwords = Vec::new();
    let mut last = 0;
    for _ in 0..3 {
        last = fences.emit().map_err(dbg)?;
        dwords.extend(fence_trap(addr, last).map_err(dbg)?);
    }
    submit(mmio, sdma, mem, &dwords)?;
    let interrupts = irq.count(DMA_WAIT)?;
    let value = mem.wb_read(WB_FENCE);
    let state = engine_state(mmio, mem, sdma);
    let (raw, entries) = drain(mmio, ring, mem)?;
    log_entries("dma-fences", &entries);
    let traps = count_traps(&entries, INSTANCE as u8);
    log::info!(
        "amdgpud: M3 dma-fences: {interrupts} interrupts, {traps} trap IVs, fence {value:#x} \
         (want {last:#x}), IH wptr {raw:#x}; {state}"
    );
    let signaled = fences.process(value).map_err(dbg)?;
    if value != last || signaled.count != 3 || fences.outstanding() != 0 {
        return Err(format!("fence {value:#x}, want {last:#x}: {signaled:?}"));
    }
    if traps != 3 {
        return Err(format!("{traps} trap IVs for 3 TRAPs"));
    }
    if interrupts == 0 {
        return Err("3 trap IVs but no interrupt reached the driver".into());
    }
    if !sdma.is_idle(mem.wb_read(WB_DMA_RPTR)) {
        return Err(format!("the engine has not read the whole ring; {state}"));
    }
    Ok(())
}

/// `si_dma_stop` plus the trap disable; safe on a stopped engine.
pub(super) fn stop_step(mmio: &mut Mmio) -> StepResult<()> {
    let writes = stop_writes(
        INSTANCE,
        mmio.rreg(regs::DMA_RB_CNTL),
        mmio.rreg(regs::DMA_CNTL),
    )
    .ok_or("no DMA engine 0")?;
    write_all(mmio, &writes);
    // RB_ENABLE reads back clear at once; DMA_IDLE says the engine is done.
    let deadline = Instant::now() + STOP_WAIT;
    loop {
        let rb_cntl = mmio.rreg(regs::DMA_RB_CNTL);
        let status = mmio.rreg(regs::DMA_STATUS_REG);
        if rb_cntl & regs::RB_ENABLE == 0 && status & regs::DMA_IDLE != 0 {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!(
                "DMA_RB_CNTL {rb_cntl:#010x}, DMA_STATUS {status:#010x}: not stopped and idle"
            ));
        }
        thread::sleep(Duration::from_millis(1));
    }
    // Let a fetch or write already in flight land before the memory goes.
    thread::sleep(Duration::from_millis(1));
    Ok(())
}
