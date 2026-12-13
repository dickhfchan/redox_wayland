//! Milestone M4a on hardware: DMA engine 0 runs indirect buffers, fills
//! VRAM and copies system memory <-> VRAM through the GART.
//!
//! Needs no firmware (the SI DMA engine has none), so it runs on what M3
//! left running. Each job is an IB (`si_dma_ring_emit_ib`) followed by a
//! fence + TRAP on the ring, waited for by interrupt as M3 proved. Steps
//! log `amdgpud: M4 step <name>: ok` or FAILED.
use std::time::Duration;

use amdgpu_logic::gmc::hw_init::{
    hdp_flush_steps, hdp_invalidate_steps, FAULT_ADDR_REGS, FAULT_STATUS_REGS,
};
use amdgpu_logic::gmc::setup::VramBo;
use amdgpu_logic::sdma::{
    copy_packet, count_traps, fence_trap, fill_packet, ib_packets, pad_ib, write_packet,
};
use common::dma::Dma;

use crate::m2::M2;
use crate::m3::dma::{
    dbg, drain_until_trap, engine_state, submit, wait_for, DMA_WAIT, INSTANCE, POISON,
};
use crate::m3::{live_in, log_entries, map_pages, M3, WB_DMA_TEST, WB_FENCE};
use crate::mmio::Mmio;
use crate::steps::{self, StepResult};
use crate::vram;

/// GART pages after M3's 0..=17: the IB, the copy source, the copy target.
const IB_GART_PAGE: u64 = 18;
const SRC_GART_PAGE: u64 = IB_GART_PAGE + 1;
const DST_GART_PAGE: u64 = SRC_GART_PAGE + COPY_PAGES;
/// Copy test size: four pages each way.
const COPY_PAGES: u64 = 4;
const COPY_BYTES: usize = COPY_PAGES as usize * 4096;
/// VRAM test buffer (fill, then the copy's middle stop).
const VRAM_BYTES: u64 = 64 * 1024;
/// What CONSTANT_FILL writes.
const FILL_VALUE: u32 = 0x5A5A_C3C3;
/// What `dma-ib` asks the IB to write.
const IB_VALUE: u32 = 0x1B1B_0001;

/// Memory the engine used in M4: freed only after M3's engines stop.
pub struct M4 {
    ib: Dma<[u32; 1024]>,
    src: Dma<[u32]>,
    dst: Dma<[u32]>,
    ib_mc: u64,
    src_mc: u64,
    dst_mc: u64,
    vram: VramBo,
}

fn live<T>(mmio: &mut Mmio, name: &str, result: StepResult<T>) -> T {
    live_in("M4", mmio, name, result)
}

/// Run M4a. The memory it returns must outlive `m3::finish`.
pub fn run(mmio: &mut Mmio, m2: &mut M2, m3: &mut M3) -> M4 {
    let r = map_step(mmio, m2);
    let mut m4 = live(mmio, "dma-map", r);
    let r = ib_step(mmio, m3, &mut m4);
    live(mmio, "dma-ib", r);
    let r = fill_step(mmio, m2, m3, &mut m4);
    live(mmio, "dma-fill", r);
    let r = copy_step(mmio, m2, m3, &mut m4);
    live(mmio, "dma-copy", r);
    let r = vm_check(mmio);
    live(mmio, "vm-check", r);
    m4
}

fn zeroed(dwords: usize, what: &str) -> StepResult<Dma<[u32]>> {
    let d = Dma::<[u32]>::zeroed_slice(dwords).map_err(|e| format!("{what}: {e}"))?;
    // SAFETY: the memory is zeroed, a valid u32 slice.
    Ok(unsafe { d.assume_init() })
}

/// The IB page, the copy buffers and a VRAM buffer, mapped for the engine.
fn map_step(mmio: &mut Mmio, m2: &mut M2) -> StepResult<M4> {
    let ib = Dma::new([0u32; 1024]).map_err(|e| format!("IB page: {e}"))?;
    let src = zeroed(COPY_BYTES / 4, "copy source")?;
    let dst = zeroed(COPY_BYTES / 4, "copy target")?;
    let ib_mc = map_pages(mmio, m2, IB_GART_PAGE, ib.physical(), 1)?;
    let src_mc = map_pages(mmio, m2, SRC_GART_PAGE, src.physical(), COPY_PAGES)?;
    let dst_mc = map_pages(mmio, m2, DST_GART_PAGE, dst.physical(), COPY_PAGES)?;
    let vram = m2.setup.alloc_visible(VRAM_BYTES).map_err(dbg)?;
    log::info!(
        "amdgpud: M4 dma-map: IB MC {ib_mc:#x}, copy source MC {src_mc:#x}, copy target MC {dst_mc:#x} \
         ({} KiB each), VRAM buffer {} KiB at offset {:#x} (MC {:#x})",
        COPY_BYTES >> 10,
        vram.bytes >> 10,
        vram.offset,
        vram.mc_addr
    );
    Ok(M4 {
        ib,
        src,
        dst,
        ib_mc,
        src_mc,
        dst_mc,
        vram,
    })
}

fn write_slice(d: &mut Dma<[u32]>, f: impl Fn(usize) -> u32) {
    let base = d.virt().cast::<u32>();
    for i in 0..d.len() {
        // SAFETY: `i < len` dwords of the live DMA buffer.
        unsafe { base.add(i).write_volatile(f(i)) };
    }
}

fn read_slice(d: &Dma<[u32]>, i: usize) -> u32 {
    assert!(i < d.len());
    // SAFETY: `i < len` dwords of the live DMA buffer; the GPU writes it.
    unsafe { d.virt().cast::<u32>().add(i).read_volatile() }
}

/// The copy test pattern: distinct in every dword and every run.
fn pattern(i: usize) -> u32 {
    (i as u32).wrapping_mul(0x9E37_79B9) ^ 0xA5A5_0000
}

/// Run `ib` (padded to 8 dwords) on DMA engine 0, then a fence + TRAP, and
/// wait for all three: fence value, trap IV, interrupt. How long it took.
fn run_ib(mmio: &mut Mmio, m3: &mut M3, m4: &mut M4, ib: &[u32]) -> StepResult<Duration> {
    let mut ib = ib.to_vec();
    pad_ib(&mut ib);
    if ib.len() > 1024 {
        return Err(format!("IB of {} dwords does not fit its page", ib.len()));
    }
    let base = m4.ib.virt().cast::<u32>();
    for (i, &d) in ib.iter().enumerate() {
        // SAFETY: `i < 1024` dwords of the live IB page.
        unsafe { base.add(i).write_volatile(d) };
    }
    let stale = m3.irq.flush()?;
    if stale > 0 {
        log::info!("amdgpud: M4 {stale} stale interrupt(s) acked before the submit");
    }
    m3.mem.wb_write(WB_FENCE, POISON);
    let seq = m3.fences.emit().map_err(dbg)?;
    let fence_mc = m3.mem.wb_mc_at(WB_FENCE);
    let mut ring = ib_packets(m4.ib_mc, ib.len() as u32).map_err(dbg)?.to_vec();
    ring.extend(fence_trap(fence_mc, seq).map_err(dbg)?);
    submit(mmio, &mut m3.sdma, &mut m3.mem, &ring)?;
    let got = m3.irq.wait(DMA_WAIT);
    let written = wait_for(&m3.mem, WB_FENCE, seq, Duration::from_millis(10)).is_some();
    let (raw, entries) = drain_until_trap(mmio, &mut m3.ring, &m3.mem)?;
    let state = engine_state(mmio, &m3.mem, &m3.sdma);
    let traps = count_traps(&entries, INSTANCE as u8);
    if traps != 1 || entries.len() != 1 {
        log_entries("M4", &entries);
    }
    if !written {
        return Err(format!(
            "the IB's fence {seq:#x} was not written (slot {:#x}); {state}",
            m3.mem.wb_read(WB_FENCE)
        ));
    }
    if traps == 0 {
        return Err(format!("fence written but no trap IV (IH wptr {raw:#x})"));
    }
    let Some((token, took)) = got else {
        return Err("trap IV written but no interrupt reached the driver".into());
    };
    m3.irq.ack(token)?;
    let signaled = m3.fences.process(m3.mem.wb_read(WB_FENCE)).map_err(dbg)?;
    if !m3.fences.is_signaled(seq) {
        return Err(format!("fence bookkeeping: {signaled:?}"));
    }
    Ok(took)
}

/// `si_dma_ring_test_ib`: an IB with one WRITE to the writeback page.
fn ib_step(mmio: &mut Mmio, m3: &mut M3, m4: &mut M4) -> StepResult<()> {
    m3.mem.wb_write(WB_DMA_TEST, POISON);
    let ib = write_packet(m3.mem.wb_mc_at(WB_DMA_TEST), IB_VALUE).map_err(dbg)?;
    let took = run_ib(mmio, m3, m4, &ib)?;
    let got = m3.mem.wb_read(WB_DMA_TEST);
    log::info!(
        "amdgpud: M4 dma-ib: IB at MC {:#x} wrote {got:#x} (want {IB_VALUE:#x}), interrupt after {} us",
        m4.ib_mc,
        took.as_micros()
    );
    if got != IB_VALUE {
        return Err(format!("the IB's WRITE left {got:#x}"));
    }
    Ok(())
}

/// The first VRAM dword (as a byte offset) that differs from `want(i)`,
/// read through BAR0 after an HDP invalidate; and how many differ.
fn check_vram(
    mmio: &mut Mmio,
    m2: &M2,
    bo: &VramBo,
    dwords: usize,
    want: impl Fn(usize) -> u32,
) -> StepResult<Option<(u64, u32, u32, usize)>> {
    steps::run_logged(mmio, "M4 hdp-invalidate", &hdp_invalidate_steps())?;
    let mut first = None;
    let mut bad = 0;
    for i in 0..dwords {
        let at = bo.offset + 4 * i as u64;
        let got = m2.bar0.read32(at).ok_or("VRAM buffer outside BAR0")?;
        if got != want(i) {
            bad += 1;
            first.get_or_insert((at - bo.offset, got, want(i)));
        }
    }
    Ok(first.map(|(at, got, want)| (at, got, want, bad)))
}

/// CONSTANT_FILL of the VRAM buffer, checked through BAR0.
fn fill_step(mmio: &mut Mmio, m2: &mut M2, m3: &mut M3, m4: &mut M4) -> StepResult<()> {
    let bo = m4.vram;
    vram::clear(&mut m2.bar0, bo.offset, bo.bytes)?;
    // The CPU's zeros must reach VRAM before the engine fills it.
    steps::run_logged(mmio, "M4 hdp-flush", &hdp_flush_steps())?;
    let ib = fill_packet(bo.mc_addr, FILL_VALUE, bo.bytes as u32).map_err(dbg)?;
    let took = run_ib(mmio, m3, m4, &ib)?;
    let dwords = (bo.bytes / 4) as usize;
    let bad = check_vram(mmio, m2, &bo, dwords, |_| FILL_VALUE)?;
    log::info!(
        "amdgpud: M4 dma-fill: {} KiB of VRAM at MC {:#x} filled with {FILL_VALUE:#x}, interrupt after {} us, \
         {} bad dwords",
        bo.bytes >> 10,
        bo.mc_addr,
        took.as_micros(),
        bad.map_or(0, |b| b.3)
    );
    if let Some((at, got, want, n)) = bad {
        return Err(format!(
            "{n} dwords wrong; first at +{at:#x}: {got:#x}, want {want:#x}"
        ));
    }
    Ok(())
}

/// System -> VRAM (checked through BAR0) -> system (checked in memory).
fn copy_step(mmio: &mut Mmio, m2: &mut M2, m3: &mut M3, m4: &mut M4) -> StepResult<()> {
    let bo = m4.vram;
    let dwords = COPY_BYTES / 4;
    write_slice(&mut m4.src, pattern);
    write_slice(&mut m4.dst, |_| POISON);
    let ib = copy_packet(m4.src_mc, bo.mc_addr, COPY_BYTES as u32).map_err(dbg)?;
    let up = run_ib(mmio, m3, m4, &ib)?;
    if let Some((at, got, want, n)) = check_vram(mmio, m2, &bo, dwords, pattern)? {
        return Err(format!(
            "system -> VRAM: {n} dwords wrong; first at +{at:#x}: {got:#x}, want {want:#x}"
        ));
    }
    let ib = copy_packet(bo.mc_addr, m4.dst_mc, COPY_BYTES as u32).map_err(dbg)?;
    let down = run_ib(mmio, m3, m4, &ib)?;
    let wrong: Vec<usize> = (0..dwords)
        .filter(|&i| read_slice(&m4.dst, i) != pattern(i))
        .collect();
    log::info!(
        "amdgpud: M4 dma-copy: {} KiB system MC {:#x} -> VRAM MC {:#x} ({} us) -> system MC {:#x} \
         ({} us), {} bad dwords",
        COPY_BYTES >> 10,
        m4.src_mc,
        bo.mc_addr,
        up.as_micros(),
        m4.dst_mc,
        down.as_micros(),
        wrong.len()
    );
    if let Some(&i) = wrong.first() {
        return Err(format!(
            "VRAM -> system: {} dwords wrong; first at +{:#x}: {:#x}, want {:#x}",
            wrong.len(),
            4 * i,
            read_slice(&m4.dst, i),
            pattern(i)
        ));
    }
    Ok(())
}

/// No VM protection fault from any of the engine's accesses.
pub(crate) fn vm_check(mmio: &mut Mmio) -> StepResult<()> {
    let mut problems = Vec::new();
    for (ctx, (status_reg, addr_reg)) in FAULT_STATUS_REGS.iter().zip(FAULT_ADDR_REGS).enumerate() {
        let status = mmio.rreg(*status_reg);
        let addr = mmio.rreg(addr_reg);
        log::info!(
            "amdgpud: M4 vm-check: VM_CONTEXT{ctx} fault status {status:#010x}, addr {addr:#010x}"
        );
        if status != 0 {
            problems.push(format!(
                "VM_CONTEXT{ctx} fault {status:#010x} at {addr:#010x}"
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}
