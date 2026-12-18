//! Milestone M3 on hardware: the SI interrupt handler (IH) ring, MSI and
//! fences.
//!
//! The IH ring, a writeback page and DMA engine 0's ring live in DMA
//! memory mapped through the GART that M2 enabled, as Linux puts them in
//! GTT. The test interrupt is a DMA fence + TRAP (`m3::dma`): the SI DMA
//! engine needs no firmware, and the fence it writes is checked too. An
//! HPD pin is probed afterwards but may stay silent (`m3::hpd`). The IH
//! and the engine stay running for M4 until [`finish`]. Steps log
//! `amdgpud: M3 step <name>: ok` or FAILED, as in M2.
use std::thread;
use std::time::{Duration, Instant};

use amdgpu_logic::fence::FenceRing;
use amdgpu_logic::gmc::gart::{map_contiguous, pte_dwords, system_flags, GartRun, GartWindow};
use amdgpu_logic::gmc::hw_init::hdp_flush_steps;
use amdgpu_logic::gmc::program::flush_tlb_write;
use amdgpu_logic::ih::{
    classify, disable_writes, irq_init_writes, regs, IhInit, IhRing, IvEntry, MAX_IVS_PER_PASS,
};
use amdgpu_logic::sdma::SdmaRing;
use amdgpu_logic::step::RegStep;
use amdgpu_logic::RegWrite;
use common::dma::Dma;
use pcid_interface::PciFunctionHandle;

use crate::irq::Irq;
use crate::m2::M2;
use crate::mmio::Mmio;
use crate::steps::{self, StepResult};
use crate::vram::{wc_flush, Vram};

mod diag;
pub(crate) mod dma;
mod hpd;

/// IH ring size: Linux `si_ih_sw_init` uses 64 KiB.
const IH_RING_BYTES: usize = 64 * 1024;
/// DMA ring size: one page is plenty for the test.
const DMA_RING_BYTES: usize = 4096;
/// GART pages: the IH ring, the writeback page, the DMA ring.
const IH_PAGES: u64 = (IH_RING_BYTES / 4096) as u64;
const WB_GART_PAGE: u64 = IH_PAGES;
const DMA_GART_PAGE: u64 = WB_GART_PAGE + 1;
/// Dwords of the writeback page: IH wptr, DMA rptr, DMA test write, fence.
const WB_IH_WPTR: usize = 0;
pub(crate) const WB_DMA_RPTR: usize = 64;
pub(crate) const WB_DMA_TEST: usize = 128;
pub(crate) const WB_FENCE: usize = 192;
/// How long to listen before anything is triggered.
const QUIET: Duration = Duration::from_millis(100);
/// How long to watch for a storm after an ack.
pub(crate) const STORM_WAIT: Duration = Duration::from_millis(200);
/// How long the IH gets to report itself stopped.
const DISABLE_WAIT: Duration = Duration::from_millis(100);
/// IH_RB_CNTL.RB_ENABLE and IH_CNTL.ENABLE_INTR.
const ENABLE_BIT: u32 = 1;

fn step<T>(name: &str, f: impl FnOnce() -> StepResult<T>) -> T {
    steps::step("M3", name, f)
}

/// The GPU-visible memory of M3, and where the GPU sees it.
pub(crate) struct GpuMem {
    ih_ring: Dma<[u32]>,
    wb: Dma<[u32; 1024]>,
    dma_ring: Dma<[u32; DMA_RING_BYTES / 4]>,
    ih_ring_mc: u64,
    wb_mc: u64,
    dma_ring_mc: u64,
}

impl GpuMem {
    /// A writeback dword, read volatile (the GPU writes it at any time).
    pub(crate) fn wb_read(&self, i: usize) -> u32 {
        assert!(i < 1024);
        // SAFETY: `i` is inside the live writeback page.
        unsafe { self.wb.virt().cast::<u32>().add(i).read_volatile() }
    }

    pub(crate) fn wb_write(&mut self, i: usize, v: u32) {
        assert!(i < 1024);
        // SAFETY: as `wb_read`.
        unsafe { self.wb.virt().cast::<u32>().add(i).write_volatile(v) }
    }

    /// MC address of a writeback dword.
    pub(crate) fn wb_mc_at(&self, i: usize) -> u64 {
        self.wb_mc + 4 * i as u64
    }

    /// The wptr the IH wrote back (bit 0: ring overflow).
    pub(crate) fn wptr(&self) -> u32 {
        self.wb_read(WB_IH_WPTR)
    }

    /// A copy of the IH ring as bytes, read volatile (the GPU writes it).
    fn snapshot(&self) -> Vec<u8> {
        let base = self.ih_ring.virt().cast::<u32>();
        (0..self.ih_ring.len())
            // SAFETY: `i < len` dwords of the live DMA ring.
            .flat_map(|i| unsafe { base.add(i).read_volatile() }.to_le_bytes())
            .collect()
    }
}

/// What M3 leaves running for the next milestone: the interrupt reader,
/// the IH ring, DMA engine 0 and its fences, and their memory.
pub struct M3 {
    pub(crate) irq: Irq,
    pub(crate) mem: GpuMem,
    pub(crate) ring: IhRing,
    pub(crate) sdma: SdmaRing,
    pub(crate) fences: FenceRing,
}

/// Run M3 and leave the IH and DMA engine 0 running; [`finish`] stops them.
/// From here until `finish`, a panic parks the daemon.
pub fn run(mmio: &mut Mmio, pcid: &mut PciFunctionHandle, m2: &mut M2) -> M3 {
    // A panic must not unwind and free memory the GPU may still write.
    std::panic::set_hook(Box::new(|info| {
        log::error!("amdgpud: panicked with GPU engines running: {info}");
        park("panic");
    }));
    let irq = step("irq-vector", || irq_step(pcid));
    log::info!("amdgpud: M3 irq-vector: {}", diag::pci_state(pcid));
    let mut mem = step("gart-map", || map_step(mmio, m2));
    let r = enable_step(mmio, m2, &mem, irq.msi);
    let mut ring = live(mmio, "ih-enable", r);
    let r = quiet_step(mmio, &irq, &mut ring, &mem);
    live(mmio, "ih-quiet", r);
    let r = dma::start_step(mmio, &mem);
    let mut sdma = live(mmio, "dma-start", r);
    let r = dma::write_step(mmio, &mut sdma, &mut mem, &mut ring);
    live(mmio, "dma-write", r);
    let r = dma::trap_step(mmio, &irq, &mut sdma, &mut mem, &mut ring);
    if r.is_err() {
        diag::missing_interrupt(mmio, pcid, &mem);
    }
    let (token, mut fences) = live(mmio, "dma-trap", r);
    let r = dma::ack_step(mmio, &irq, &mut ring, &mem, token);
    live(mmio, "ih-ack", r);
    let r = dma::fences_step(mmio, &irq, &mut sdma, &mut mem, &mut ring, &mut fences);
    live(mmio, "dma-fences", r);
    hpd::probe(mmio, &irq, &mut ring, &mem);
    M3 {
        irq,
        mem,
        ring,
        sdma,
        fences,
    }
}

/// Stop DMA engine 0 and the IH, then free their memory. `keep` (memory
/// of a later milestone the engine used) is freed after the stop too.
pub fn finish<K>(mmio: &mut Mmio, m3: M3, keep: K) {
    let (dma, ih) = (dma::stop_step(mmio), disable_step(mmio));
    if dma.is_err() || ih.is_err() {
        stop_failed("M3", "teardown", dma, ih);
    }
    step("dma-stop", || Ok(()));
    step("ih-disable", || Ok(()));
    drop(keep);
    drop(m3);
    let _ = std::panic::take_hook();
}

fn live<T>(mmio: &mut Mmio, name: &str, result: StepResult<T>) -> T {
    live_in("M3", mmio, name, result)
}

/// A step of `milestone` while the GPU may write to its memory: on failure,
/// stop DMA engine 0 and the IH before the exit frees that memory.
pub(crate) fn live_in<T>(milestone: &str, mmio: &mut Mmio, name: &str, result: StepResult<T>) -> T {
    if result.is_err() {
        let (dma, ih) = (dma::stop_step(mmio), disable_step(mmio));
        if dma.is_err() || ih.is_err() {
            if let Err(e) = &result {
                log::error!("amdgpud: {milestone} step {name}: FAILED: {e}");
            }
            stop_failed(milestone, name, dma, ih);
        }
    }
    steps::step(milestone, name, || result)
}

/// The DMA engine or the IH did not stop: exiting would free memory it may
/// still write through the GART, so log and park instead.
fn stop_failed(milestone: &str, name: &str, dma: StepResult<()>, ih: StepResult<()>) -> ! {
    if let Err(e) = dma {
        log::error!("amdgpud: {milestone} {name}: could not stop DMA engine 0: {e}");
    }
    if let Err(e) = ih {
        log::error!("amdgpud: {milestone} {name}: could not stop the IH: {e}");
    }
    park(milestone)
}

/// Keep the process, and so its DMA memory, alive for good.
pub(crate) fn park(why: &str) -> ! {
    log::error!(
        "amdgpud: parked ({why}): the GPU may still write to its rings, so their memory stays allocated"
    );
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

/// Map `pages` of physically contiguous DMA memory at GART page `first`,
/// flush the HDP and the VMID 0 TLB; the MC address.
pub(crate) fn map_pages(
    mmio: &mut Mmio,
    m2: &mut M2,
    first: u64,
    phys: usize,
    pages: u64,
) -> StepResult<u64> {
    let window = GartWindow {
        gart_start: m2.setup.layout.gart_start,
        table_bytes: m2.gart.bytes,
    };
    let run = map_contiguous(window, first, phys as u64, pages, system_flags())
        .map_err(|e| format!("{e:?}"))?;
    write_gart(&mut m2.bar0, m2.gart.offset, &run)?;
    steps::run_logged(mmio, "gart map", &hdp_flush_steps())?;
    let flush = flush_tlb_write(0).ok_or("no TLB flush for VMID 0")?;
    mmio.wreg(flush.reg, flush.value);
    Ok(run.mc_addr)
}

fn irq_step(pcid: &mut PciFunctionHandle) -> StepResult<Irq> {
    let irq = Irq::start(pcid)?;
    log::info!(
        "amdgpud: M3 irq-vector: {} (vector {})",
        if irq.msi { "MSI" } else { "INTx" },
        irq.vector()
    );
    Ok(irq)
}

/// Allocate the rings and the writeback page and map them through the
/// GART.
fn map_step(mmio: &mut Mmio, m2: &mut M2) -> StepResult<GpuMem> {
    let ih_ring =
        Dma::<[u32]>::zeroed_slice(IH_RING_BYTES / 4).map_err(|e| format!("IH ring: {e}"))?;
    // SAFETY: the memory is zeroed, a valid u32 slice.
    let ih_ring = unsafe { ih_ring.assume_init() };
    let wb = Dma::new([0u32; 1024]).map_err(|e| format!("writeback page: {e}"))?;
    let dma_ring = Dma::new([0u32; DMA_RING_BYTES / 4]).map_err(|e| format!("DMA ring: {e}"))?;
    let window = GartWindow {
        gart_start: m2.setup.layout.gart_start,
        table_bytes: m2.gart.bytes,
    };
    let flags = system_flags();
    let map = |page, addr: usize, pages| {
        map_contiguous(window, page, addr as u64, pages, flags).map_err(|e| format!("{e:?}"))
    };
    let ih_run = map(0, ih_ring.physical(), IH_PAGES)?;
    let wb_run = map(WB_GART_PAGE, wb.physical(), 1)?;
    let dma_run = map(DMA_GART_PAGE, dma_ring.physical(), 1)?;
    for run in [&ih_run, &wb_run, &dma_run] {
        write_gart(&mut m2.bar0, m2.gart.offset, run)?;
    }
    steps::run_logged(mmio, "M3 gart-map", &hdp_flush_steps())?;
    let flush = flush_tlb_write(0).ok_or("no TLB flush for VMID 0")?;
    mmio.wreg(flush.reg, flush.value);
    log::info!(
        "amdgpud: M3 gart-map: IH ring {} KiB DMA {:#x} -> MC {:#x}, writeback DMA {:#x} -> MC {:#x}, \
         DMA ring {} KiB DMA {:#x} -> MC {:#x}",
        IH_RING_BYTES >> 10,
        ih_ring.physical(),
        ih_run.mc_addr,
        wb.physical(),
        wb_run.mc_addr,
        DMA_RING_BYTES >> 10,
        dma_ring.physical(),
        dma_run.mc_addr
    );
    Ok(GpuMem {
        ih_ring,
        wb,
        dma_ring,
        ih_ring_mc: ih_run.mc_addr,
        wb_mc: wb_run.mc_addr,
        dma_ring_mc: dma_run.mc_addr,
    })
}

/// Write a run's GART entries through BAR0 and read them back.
pub(crate) fn write_gart(bar0: &mut Vram, table: u64, run: &GartRun) -> StepResult<()> {
    for e in &run.entries {
        let [lo, hi] = pte_dwords(e.pte);
        let at = table + e.table_offset;
        bar0.write32(at, lo).ok_or("GART entry outside BAR0")?;
        bar0.write32(at + 4, hi).ok_or("GART entry outside BAR0")?;
    }
    wc_flush();
    for e in &run.entries {
        let at = table + e.table_offset;
        let got = [bar0.read32(at), bar0.read32(at + 4)];
        if got != [Some(pte_dwords(e.pte)[0]), Some(pte_dwords(e.pte)[1])] {
            return Err(format!(
                "GART entry at table offset {:#x} reads {got:x?}, wrote {:#x}",
                e.table_offset, e.pte
            ));
        }
    }
    Ok(())
}

/// `si_ih_irq_init`.
fn enable_step(mmio: &mut Mmio, m2: &M2, mem: &GpuMem, msi: bool) -> StepResult<IhRing> {
    let ring = IhRing::new(IH_RING_BYTES as u32).map_err(|e| format!("{e:?}"))?;
    let init = IhInit {
        ring_addr: mem.ih_ring_mc,
        wptr_addr: mem.wb_mc_at(WB_IH_WPTR),
        dummy_page_addr: m2.dummy.physical() as u64,
        interrupt_cntl: mmio.rreg(regs::INTERRUPT_CNTL),
        ih_rb_cntl: mmio.rreg(regs::IH_RB_CNTL),
        ih_cntl: mmio.rreg(regs::IH_CNTL),
        msi,
    };
    let writes = irq_init_writes(&ring, &init).map_err(|e| format!("{e:?}"))?;
    write_all(mmio, &writes);
    let rb_cntl = mmio.rreg(regs::IH_RB_CNTL);
    let ih_cntl = mmio.rreg(regs::IH_CNTL);
    log::info!(
        "amdgpud: M3 ih-enable: IH_RB_CNTL {rb_cntl:#010x}, IH_CNTL {ih_cntl:#010x}, IH_RB_BASE {:#010x}, \
         WPTR_ADDR {:#04x}:{:#010x}, RPTR {:#x}, WPTR {:#x}, writeback {:#x}",
        mmio.rreg(regs::IH_RB_BASE),
        mmio.rreg(regs::IH_RB_WPTR_ADDR_HI),
        mmio.rreg(regs::IH_RB_WPTR_ADDR_LO),
        mmio.rreg(regs::IH_RB_RPTR),
        mmio.rreg(regs::IH_RB_WPTR),
        mem.wptr()
    );
    if rb_cntl & ENABLE_BIT == 0 || ih_cntl & ENABLE_BIT == 0 {
        return Err("IH ring or interrupts read back disabled".into());
    }
    Ok(ring)
}

pub(crate) fn write_all(mmio: &mut Mmio, writes: &[RegWrite]) {
    for w in writes {
        mmio.wreg(w.reg, w.value);
    }
}

/// Read wptr, recover from overflow, decode every pending IV, write rptr.
pub(crate) fn drain(
    mmio: &mut Mmio,
    ring: &mut IhRing,
    mem: &GpuMem,
) -> StepResult<(u32, Vec<IvEntry>)> {
    let raw = mem.wptr();
    let read = ring.read_wptr(raw);
    if read.overflow {
        log::warn!("amdgpud: M3 IH ring overflow (wptr {raw:#x})");
        let clear = IhRing::overflow_clear_writes(mmio.rreg(regs::IH_RB_CNTL));
        write_all(mmio, &clear);
    }
    let snapshot = mem.snapshot();
    let mut entries = Vec::new();
    loop {
        let batch = ring
            .drain(&snapshot, read.wptr, MAX_IVS_PER_PASS)
            .map_err(|e| format!("{e:?}"))?;
        if batch.is_empty() {
            break;
        }
        entries.extend(batch);
    }
    let w = ring.rptr_write();
    mmio.wreg(w.reg, w.value);
    Ok((raw, entries))
}

pub(crate) fn log_entries(label: &str, entries: &[IvEntry]) {
    for e in entries {
        log::info!(
            "amdgpud: M3 {label}: IV src {} data {:#x} ring {} vmid {} -> {:?}",
            e.src_id,
            e.src_data,
            e.ring_id,
            e.vmid,
            classify(e)
        );
    }
}

/// Listen before triggering anything: what arrives here is not ours.
fn quiet_step(mmio: &mut Mmio, irq: &Irq, ring: &mut IhRing, mem: &GpuMem) -> StepResult<()> {
    let interrupts = irq.count(QUIET)?;
    let (raw, entries) = drain(mmio, ring, mem)?;
    log::info!(
        "amdgpud: M3 ih-quiet: {interrupts} interrupts, {} IVs in {} ms (wptr {raw:#x})",
        entries.len(),
        QUIET.as_millis()
    );
    log_entries("ih-quiet", &entries);
    Ok(())
}

/// `si_ih_disable_interrupts`: stop the IH before its memory is freed.
fn disable_step(mmio: &mut Mmio) -> StepResult<()> {
    let writes = disable_writes(mmio.rreg(regs::IH_RB_CNTL), mmio.rreg(regs::IH_CNTL));
    let list: Vec<RegStep> = writes.iter().map(|w| RegStep::Write(*w)).collect();
    steps::run_logged(mmio, "M3 ih-disable", &list)?;
    let deadline = Instant::now() + DISABLE_WAIT;
    loop {
        let rb_cntl = mmio.rreg(regs::IH_RB_CNTL);
        if rb_cntl & ENABLE_BIT == 0 {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("IH_RB_CNTL {rb_cntl:#010x} still enabled"));
        }
        mmio.wreg(regs::IH_RB_CNTL, rb_cntl & !ENABLE_BIT);
        thread::sleep(Duration::from_millis(1));
    }
    // Let a write already in flight land before the memory goes.
    thread::sleep(Duration::from_millis(1));
    Ok(())
}
