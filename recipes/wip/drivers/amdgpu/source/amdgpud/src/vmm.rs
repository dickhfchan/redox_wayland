//! Per-client GPU virtual memory (M5b2): a VMID, a page directory and
//! page tables in CPU-visible VRAM written by the CPU through BAR0 (Linux's
//! CPU page-table update path: write, then flush the HDP), and the
//! mappings, each holding its BO. The TLB is flushed by the VM flush at
//! the head of every job; PTEs a job may use are only changed with the
//! ring idle.
use std::sync::Arc;
use std::time::Duration;

use amdgpu_logic::gmc::hw_init::HDP_MEM_COHERENCY_FLUSH_CNTL;
use amdgpu_logic::gmc::setup::VramBo;
use amdgpu_logic::uapi::va::{
    check_gem_va, decode_gem_va, fits_bo, VaError, VaLimits, VaOp, VaRange,
};
use amdgpu_logic::vm::pte::{bo_pte_flags, mapping_pte_flags};
use amdgpu_logic::vm::space::{Entry, SpaceError, VaSpace};
use amdgpu_logic::vm::{Backing, Mapping, PageTables, TableWrite, VmLayout};
use driver_graphics::{Buffer, DriverClient};
use syscall::{Error, EBUSY, EINVAL};

use crate::adapter::AmdgpuAdapter;
use crate::gem::GemBo;
use crate::info::{Device, Gpu};
use crate::mmio::Mmio;
use crate::vram::{self, wc_flush};

/// How long a VM change waits for the jobs that may use the old PTEs.
pub const IDLE_WAIT: Duration = Duration::from_secs(10);

/// A client's GPU address space.
pub struct ClientVm {
    /// Its VMID.
    pub vmid: u32,
    /// The page directory.
    pub pd: VramBo,
    pts: Vec<VramBo>,
    tables: PageTables,
    space: VaSpace<Arc<GemBo>>,
}

impl ClientVm {
    /// MC address of the page directory (the VMID's base register).
    pub fn pd_addr(&self) -> u64 {
        self.pd.mc_addr
    }
}

fn err(e: VaError) -> Error {
    Error::new(e.errno())
}

/// Write `writes` into the tables through BAR0, then flush WC and HDP.
fn write_tables(mmio: &mut Mmio, g: &mut Gpu, writes: &[TableWrite]) -> Result<(), String> {
    let vram_start = g.m2.setup.layout.vram_start;
    for w in writes {
        let base = w.table.checked_sub(vram_start).ok_or("table below VRAM")?;
        for (i, v) in w.entries() {
            let off = base + i * 8;
            let lo = g.m2.bar0.write32(off, v as u32);
            let hi = g.m2.bar0.write32(off + 4, (v >> 32) as u32);
            if lo.is_none() || hi.is_none() {
                return Err(format!("table entry at VRAM {off:#x} outside BAR0"));
            }
        }
    }
    wc_flush();
    // si_flush_hdp: the GPU must see the CPU's writes through the HDP.
    mmio.wreg(HDP_MEM_COHERENCY_FLUSH_CNTL, 1);
    mmio.rreg(HDP_MEM_COHERENCY_FLUSH_CNTL);
    Ok(())
}

/// Zeroed, CPU-visible VRAM for a PD or PT.
fn table_mem(g: &mut Gpu, bytes: u64) -> Result<VramBo, VaError> {
    let bo =
        g.m2.setup
            .alloc_visible(bytes)
            .map_err(|_| VaError::NoSpace)?;
    if let Err(e) = vram::clear(&mut g.m2.bar0, bo.offset, bo.bytes) {
        log::warn!("amdgpud: clearing a page table: {e}");
        let _ = g.m2.setup.vram.free(bo.id);
        return Err(VaError::NoSpace);
    }
    Ok(bo)
}

impl Device {
    /// The VM geometry M2 programmed into contexts 1..15.
    fn vm_layout(&self) -> Option<VmLayout> {
        let g = self.gpu.as_ref()?;
        VmLayout::from_config(&g.m2.setup.vm).ok()
    }

    /// Make sure `client` has a VM.
    pub(crate) fn ensure_vm(&mut self, client: u64) -> Result<(), VaError> {
        if self
            .users
            .clients
            .get(&client)
            .is_some_and(|c| c.vm.is_some())
        {
            return Ok(());
        }
        let layout = self.vm_layout().ok_or(VaError::NoSpace)?;
        let vmid = self.users.take_vmid(client).ok_or(VaError::NoSpace)?;
        let made = self.gpu.as_mut().ok_or(VaError::NoSpace).and_then(|g| {
            let pd = table_mem(g, layout.pd_bytes())?;
            match PageTables::new(layout, pd.mc_addr) {
                Ok(tables) => Ok((pd, tables)),
                Err(e) => {
                    log::warn!("amdgpud: page directory at {:#x}: {e:?}", pd.mc_addr);
                    let _ = g.m2.setup.vram.free(pd.id);
                    Err(VaError::NoSpace)
                }
            }
        });
        let (pd, tables) = match made {
            Ok(v) => v,
            Err(e) => {
                self.users.release_vmid(vmid);
                return Err(e);
            }
        };
        log::info!(
            "amdgpud: client {client}: VM on VMID {vmid}, page directory at MC {:#x} ({} KiB)",
            pd.mc_addr,
            pd.bytes / 1024
        );
        self.users.clients.entry(client).or_default().vm = Some(ClientVm {
            vmid,
            pd,
            pts: Vec::new(),
            tables,
            space: VaSpace::new(),
        });
        Ok(())
    }

    /// Map `r` of `bo` into `client`'s VM.
    fn map_range(&mut self, client: u64, r: &VaRange, bo: &Arc<GemBo>) -> Result<(), VaError> {
        let (domain, base) = bo.gpu_target().ok_or(VaError::Invalid)?;
        fits_bo(r, bo.size() as u64)?;
        self.ensure_vm(client)?;
        let Device {
            mmio, gpu, users, ..
        } = self;
        let g = gpu.as_mut().ok_or(VaError::NoSpace)?;
        let vm = users
            .clients
            .get_mut(&client)
            .and_then(|c| c.vm.as_mut())
            .ok_or(VaError::NoSpace)?;
        let entry = Entry {
            start: r.va,
            end: r.va + r.size,
            offset: r.offset,
            flags: r.flags,
            bo: Arc::clone(bo),
        };
        vm.space.map(entry).map_err(|_| VaError::Invalid)?;
        let flags = mapping_pte_flags(bo_pte_flags(domain, false), r.flags);
        let planned = add_pts(mmio, g, vm, r.va, r.size).and_then(|()| {
            let first = (r.offset / 4096) as usize;
            let backing = match bo.gpu_pages() {
                Some(pages) => Backing::Pages(
                    pages
                        .get(first..first + (r.size / 4096) as usize)
                        .filter(|_| r.offset % 4096 == 0)
                        .ok_or(VaError::Invalid)?,
                ),
                None => Backing::Contiguous(base + r.offset),
            };
            let m = Mapping {
                va: r.va,
                size: r.size,
                backing,
                flags,
            };
            vm.tables.map(&m).map_err(|e| {
                log::warn!("amdgpud: client {client}: mapping {:#x}: {e:?}", r.va);
                VaError::Invalid
            })
        });
        let writes = match planned {
            Ok(w) => w,
            Err(e) => {
                // No PTE of the range was written: drop the entry.
                let _ = vm.space.unmap(r.va, |b| Arc::ptr_eq(b, bo));
                return Err(e);
            }
        };
        // Some PTEs may be written even when this fails: the entry (and
        // the BO) stays, so nothing the GPU can reach is freed.
        write_tables(mmio, g, &writes).map_err(|e| {
            log::error!("amdgpud: client {client}: writing PTEs: {e}");
            VaError::NoSpace
        })
    }

    /// Clear the PTEs of `entries` in `client`'s VM (the ring is idle). If
    /// that fails the PTEs may still point at the BOs, so they are kept
    /// for good rather than dropped.
    fn clear_ptes(&mut self, client: u64, entries: Vec<Entry<Arc<GemBo>>>) -> Result<(), VaError> {
        let r = self.clear_ptes_of(client, &entries);
        if r.is_err() {
            self.users.leaked.extend(entries.into_iter().map(|e| e.bo));
        }
        r
    }

    fn clear_ptes_of(&mut self, client: u64, entries: &[Entry<Arc<GemBo>>]) -> Result<(), VaError> {
        let Device {
            mmio, gpu, users, ..
        } = self;
        let g = gpu.as_mut().ok_or(VaError::NoSpace)?;
        let Some(vm) = users.clients.get_mut(&client).and_then(|c| c.vm.as_mut()) else {
            return Ok(());
        };
        let mut writes = Vec::new();
        for e in entries {
            writes.extend(
                vm.tables
                    .unmap(e.start, e.end - e.start)
                    .map_err(|_| VaError::Invalid)?,
            );
        }
        write_tables(mmio, g, &writes).map_err(|e| {
            log::error!("amdgpud: client {client}: clearing PTEs: {e}");
            VaError::NoSpace
        })
    }

    /// Wait for every job to finish before PTEs they may use change.
    fn idle_for_vm_change(&mut self) -> syscall::Result<()> {
        if self.wait_ring_idle(IDLE_WAIT) {
            Ok(())
        } else {
            log::error!("amdgpud: the gfx ring did not go idle for a VM change");
            Err(Error::new(EBUSY))
        }
    }

    /// GEM_CLOSE of `bo` (`amdgpu_gem_object_close`): unmap it from the
    /// client's VM once the client's own jobs are done (only they use this
    /// VM; other clients' work is not waited for).
    pub(crate) fn buffer_closed(&mut self, client: u64, bo: &Arc<GemBo>) {
        let Some(c) = self.users.clients.get(&client) else {
            return;
        };
        let mapped =
            c.vm.as_ref()
                .is_some_and(|vm| vm.space.iter().any(|e| Arc::ptr_eq(&e.bo, bo)));
        if !mapped {
            return;
        }
        if let Some(seq) = c.last_seq {
            if !self.wait_seq(seq, IDLE_WAIT) {
                // The mappings (and so the BO) stay until the VM is freed;
                // the VA stays taken.
                log::warn!(
                    "amdgpud: client {client}: GEM_CLOSE: its jobs did not finish; the BO stays mapped"
                );
                return;
            }
        }
        let gone = match self
            .users
            .clients
            .get_mut(&client)
            .and_then(|c| c.vm.as_mut())
        {
            Some(vm) => vm.space.remove_where(|b| Arc::ptr_eq(b, bo)),
            None => Vec::new(),
        };
        let n = gone.len();
        if let Err(e) = self.clear_ptes(client, gone) {
            log::warn!("amdgpud: client {client}: GEM_CLOSE unmap: {e:?}");
        } else {
            log::debug!("amdgpud: client {client}: GEM_CLOSE unmapped {n} range(s)");
        }
    }

    /// Free `client`'s VM: its tables, its VMID, its mappings' BOs. The
    /// caller made sure no job of the client runs.
    pub(crate) fn free_vm(&mut self, client: u64) {
        let Some(vm) = self
            .users
            .clients
            .get_mut(&client)
            .and_then(|c| c.vm.take())
        else {
            return;
        };
        self.users.release_vmid(vm.vmid);
        if let Some(g) = self.gpu.as_mut() {
            for t in vm.pts.iter().chain(std::iter::once(&vm.pd)) {
                if let Err(e) = g.m2.setup.vram.free(t.id) {
                    log::warn!("amdgpud: freeing a page table: {e:?}");
                }
            }
        }
        log::info!(
            "amdgpud: client {client}: VM on VMID {} freed ({} mappings, {} page tables)",
            vm.vmid,
            vm.space.len(),
            vm.pts.len()
        );
    }
}

/// Allocate and hook up the page tables `va .. va + size` lacks.
fn add_pts(
    mmio: &mut Mmio,
    g: &mut Gpu,
    vm: &mut ClientVm,
    va: u64,
    size: u64,
) -> Result<(), VaError> {
    let missing = vm
        .tables
        .missing_pts(va, size)
        .map_err(|_| VaError::Invalid)?;
    let layout = VmLayout::from_config(&g.m2.setup.vm).map_err(|_| VaError::NoSpace)?;
    for idx in missing {
        let pt = table_mem(g, layout.pt_bytes())?;
        let pde = match vm.tables.add_pt(idx, pt.mc_addr) {
            Ok(w) => w,
            Err(e) => {
                log::warn!("amdgpud: page table {idx}: {e:?}");
                let _ = g.m2.setup.vram.free(pt.id);
                return Err(VaError::NoSpace);
            }
        };
        vm.pts.push(pt);
        write_tables(mmio, g, &[pde]).map_err(|_| VaError::NoSpace)?;
    }
    Ok(())
}

/// `amdgpu_gem_va_ioctl`.
pub fn gem_va(
    a: &mut AmdgpuAdapter,
    client: &DriverClient<'_, AmdgpuAdapter>,
    payload: &mut [u8],
) -> syscall::Result<usize> {
    let args = decode_gem_va(payload).map_err(|e| Error::new(e.errno()))?;
    let layout = a.dev.vm_layout().ok_or(Error::new(EINVAL))?;
    let limits = VaLimits {
        max_pfn: layout.max_pfn(),
    };
    let op = check_gem_va(&args, &limits).map_err(err)?;
    let bo = |h: u32| client.buffer(h).cloned().ok_or(err(VaError::NoEntry));
    let id = client.id;
    let dev = &mut a.dev;
    match op {
        VaOp::Map(r) => dev.map_range(id, &r, &bo(r.handle)?).map_err(err)?,
        VaOp::Unmap { handle, va } => {
            let bo = bo(handle)?;
            dev.idle_for_vm_change()?;
            let gone = dev
                .users
                .clients
                .get_mut(&id)
                .and_then(|c| c.vm.as_mut())
                .ok_or(SpaceError::NotFound)
                .and_then(|vm| vm.space.unmap(va, |b| Arc::ptr_eq(b, &bo)))
                .map_err(|_| err(VaError::NoEntry))?;
            dev.clear_ptes(id, vec![gone]).map_err(err)?;
        }
        VaOp::Clear { va, size } => {
            dev.idle_for_vm_change()?;
            let gone = match dev.users.clients.get_mut(&id).and_then(|c| c.vm.as_mut()) {
                Some(vm) => vm.space.clear(va, va + size),
                None => Vec::new(),
            };
            dev.clear_ptes(id, gone).map_err(err)?;
        }
        VaOp::Replace(r) => {
            let bo = bo(r.handle)?;
            // amdgpu_vm_bo_replace_map verifies before it clears.
            bo.gpu_target().ok_or(err(VaError::Invalid))?;
            fits_bo(&r, bo.size() as u64).map_err(err)?;
            dev.ensure_vm(id).map_err(err)?;
            dev.idle_for_vm_change()?;
            let gone = match dev.users.clients.get_mut(&id).and_then(|c| c.vm.as_mut()) {
                Some(vm) => vm.space.clear(r.va, r.va + r.size),
                None => Vec::new(),
            };
            dev.clear_ptes(id, gone).map_err(err)?;
            dev.map_range(id, &r, &bo).map_err(err)?;
        }
    }
    Ok(0)
}
