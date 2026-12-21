//! Contexts, submission and waits on the gfx ring (M5b2): CTX, CS,
//! WAIT_CS, and the servicing every ioctl and wait does first: drain the
//! IH ring, record VM faults, retire signaled jobs.
//!
//! The client waits (WAIT_CS, GEM_WAIT_IDLE) are deferred (see
//! [`crate::waits`]): they run up to the client's deadline and at most
//! [`JOB_TIMEOUT`] (Linux's gfx job timeout) from the job's submit, after
//! which the job is reported as a hang. The daemon's own waits (VM
//! changes, a closing client) poll the fence writeback, draining the IH
//! meanwhile, and are bounded.
use std::thread;
use std::time::{Duration, Instant};

use amdgpu_logic::gfx::job::{job_frame, Job, JobIb};
use amdgpu_logic::gmc::fault::{clear_value, decode_fault};
use amdgpu_logic::gmc::regs as gmc_regs;
use amdgpu_logic::ih::{classify, IrqSource};
use amdgpu_logic::uapi::cs::{check_ring, decode_cs, encode_cs_out, IB_FLAG_CE};
use amdgpu_logic::uapi::ctx::{ctx_ioctl, decode_ctx, encode_ctx_out, CtxError};
use amdgpu_logic::uapi::wait_cs::{decode_wait_cs, encode_wait_cs_out};
use amdgpu_logic::uapi::GpuvmFault;
use driver_graphics::DriverClient;
use syscall::{Error, EBUSY, EINVAL, ENOENT};

use crate::adapter::AmdgpuAdapter;
use crate::client::Inflight;
use crate::info::Device;
use crate::m3;
use crate::m4c::ring::{cp_state, submit_waiting, WB_GFX_FENCE};
use crate::ufence::user_fence_addr;

/// Linux's default gfx job timeout (amdgpu.lockup_timeout).
pub const JOB_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a submission waits for room on the ring.
const RING_ROOM_WAIT: Duration = Duration::from_secs(1);
/// Poll interval of waits.
const POLL: Duration = Duration::from_micros(20);

fn errno(e: i32) -> Error {
    Error::new(e)
}

/// CLOCK_MONOTONIC in ns (what WAIT_CS deadlines are in).
pub(crate) fn now_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid timespec to write.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    (ts.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec as u64)
}

impl Device {
    /// The last fence value the gfx ring wrote.
    fn fence_value(&self) -> Option<u32> {
        Some(self.gpu.as_ref()?.m3.mem.wb_read(WB_GFX_FENCE))
    }

    /// Whether the gfx fence has reached `seq` (32-bit wrap-safe).
    pub(crate) fn signaled(&self, seq: u32) -> bool {
        self.fence_value()
            .is_some_and(|v| v.wrapping_sub(seq) as i32 >= 0)
    }

    /// Drain the IH, record VM faults, ack interrupts, retire jobs.
    pub(crate) fn service(&mut self) {
        let Some(g) = self.gpu.as_mut() else { return };
        match m3::drain(&mut self.mmio, &mut g.m3.ring, &g.m3.mem) {
            Ok((_, entries)) => {
                for e in &entries {
                    match classify(e) {
                        IrqSource::VmFault { src_id, data } => {
                            log::warn!("amdgpud: VM fault IV (src {src_id}, data {data:#x})");
                        }
                        IrqSource::Hotplug { hpd } => {
                            crate::hotplug::ack(&mut self.mmio, hpd);
                            self.hpd_events |= 1u8.checked_shl(hpd.into()).unwrap_or(0);
                        }
                        _ => {}
                    }
                }
            }
            Err(e) => log::warn!("amdgpud: draining the IH: {e}"),
        }
        if let Err(e) = g.m3.irq.flush() {
            log::warn!("amdgpud: acking interrupts: {e}");
        }
        self.check_fault();
        if let Some(v) = self.fence_value() {
            if v != self.progress.0 {
                self.progress = (v, now_ns());
            }
        }
        while let Some(j) = self.users.inflight.front() {
            if !self.signaled(j.seq) {
                break;
            }
            self.users.inflight.pop_front();
        }
    }

    /// `gmc_v6_0_process_interrupt`: read, clear and keep a VM fault.
    fn check_fault(&mut self) {
        let status = self
            .mmio
            .rreg(gmc_regs::VM_CONTEXT1_PROTECTION_FAULT_STATUS);
        let addr = self.mmio.rreg(gmc_regs::VM_CONTEXT1_PROTECTION_FAULT_ADDR);
        let Some(f) = decode_fault(status, addr) else {
            return;
        };
        let cntl2 = self.mmio.rreg(gmc_regs::VM_CONTEXT1_CNTL2);
        self.mmio
            .wreg(gmc_regs::VM_CONTEXT1_CNTL2, clear_value(cntl2));
        log::warn!(
            "amdgpud: VM fault: VMID {} (client {:?}) {} at {:#x}, client id {:#x}, \
             protections {:#x}, status {status:#010x}",
            f.vmid,
            self.users.client_of(f.vmid),
            if f.write { "write" } else { "read" },
            f.addr,
            f.client_id,
            f.protections
        );
        if let Some(slot) = self.users.faults.get_mut(f.vmid as usize) {
            *slot = GpuvmFault {
                addr: f.addr,
                status,
                vmhub: 0,
            };
        }
    }

    /// Wait up to `limit` for fence `seq`; whether it signaled.
    pub(crate) fn wait_seq(&mut self, seq: u32, limit: Duration) -> bool {
        let start = Instant::now();
        loop {
            self.service();
            if self.signaled(seq) {
                return true;
            }
            if start.elapsed() >= limit {
                return false;
            }
            thread::sleep(POLL);
        }
    }

    /// Wait up to `limit` for every job on the ring.
    pub(crate) fn wait_ring_idle(&mut self, limit: Duration) -> bool {
        match self.gpu.as_ref().map(|g| g.m4c.last_seq()) {
            Some(seq) => self.wait_seq(seq, limit),
            None => true,
        }
    }

    pub(crate) fn log_hang(&mut self, what: &str) {
        if let Some(g) = self.gpu.as_ref() {
            let state = cp_state(&mut self.mmio, &g.m3, &g.m4c);
            log::error!(
                "amdgpud: {what}: no fence after {} s (fence {:#x}, last emitted {:#x}); {state}",
                JOB_TIMEOUT.as_secs(),
                g.m3.mem.wb_read(WB_GFX_FENCE),
                g.m4c.last_seq()
            );
        }
    }

    /// `client` closed its file: wait for its jobs, free its VM.
    pub(crate) fn client_closed(&mut self, client: u64) {
        let last = self.users.clients.get(&client).and_then(|c| c.last_seq);
        if let Some(seq) = last {
            if !self.wait_seq(seq, JOB_TIMEOUT) {
                // Its tables and BOs may still be in use: keep them (and
                // the VMID) rather than hand the memory to someone else.
                self.log_hang(&format!("client {client} closing"));
                if let Some(vm) = self.users.clients.remove(&client).and_then(|c| c.vm) {
                    self.users.zombies.push(vm);
                }
                return;
            }
        }
        self.free_vm(client);
        self.users.clients.remove(&client);
        if self.users.last_ctx.is_some_and(|(c, _)| c == client) {
            self.users.last_ctx = None;
        }
    }
}

/// `amdgpu_ctx_ioctl`.
pub fn ctx(dev: &mut Device, client: u64, payload: &mut [u8]) -> syscall::Result<usize> {
    let args = decode_ctx(payload).map_err(|e| errno(e.errno()))?;
    let table = &mut dev.users.clients.entry(client).or_default().ctxs;
    let out = ctx_ioctl(table, &args).map_err(|e| errno(e.errno()))?;
    encode_ctx_out(payload, &out).map_err(|e| errno(e.errno()))?;
    Ok(0)
}

/// `amdgpu_cs_ioctl`: put one job on the gfx ring.
pub fn cs(
    a: &mut AmdgpuAdapter,
    client: &DriverClient<'_, AmdgpuAdapter>,
    payload: &mut [u8],
) -> syscall::Result<usize> {
    let id = client.id;
    let req = decode_cs(payload).map_err(|e| {
        log::debug!("amdgpud: client {id}: CS refused: {e:?}");
        errno(e.errno())
    })?;
    let dev = &mut a.dev;
    dev.service();
    let c = dev.users.clients.entry(id).or_default();
    if c.ctxs.get(req.ctx_id).is_none() {
        return Err(errno(EINVAL));
    }
    for d in &req.deps {
        check_ring(d.ip_type, d.ip_instance, d.ring).map_err(|e| errno(e.errno()))?;
        let w = c.ctxs.get(d.ctx_id).ok_or(errno(EINVAL))?;
        // One in-order ring: an earlier job is done before this one runs.
        w.lookup(d.handle).map_err(|e: CtxError| errno(e.errno()))?;
    }
    crate::syncobj::check_in(client, &req.syncobj_in)?;
    crate::syncobj::check_out(client, &req.syncobj_out)?;
    let mut bos = req
        .bo_handles
        .iter()
        .map(|&h| client.buffer(h).cloned().ok_or(errno(ENOENT)))
        .collect::<syscall::Result<Vec<_>>>()?;
    let handle = c
        .ctxs
        .get(req.ctx_id)
        .map(|w| w.next_handle())
        .ok_or(errno(EINVAL))?;
    let user_fence = match req.user_fence {
        Some(uf) => {
            // amdgpu_cs_p1_user_fence: an unknown handle is EINVAL there.
            let bo = client.buffer(uf.handle).cloned().ok_or(errno(EINVAL))?;
            let addr = user_fence_addr(dev, &bo, uf.offset)?;
            bos.push(bo);
            Some((addr, handle))
        }
        None => None,
    };
    let mut ibs = Vec::with_capacity(req.ibs.len());
    for ib in &req.ibs {
        if ib.ib_bytes % 4 != 0 {
            return Err(errno(EINVAL));
        }
        ibs.push(JobIb {
            addr: ib.va_start,
            len_dw: ib.ib_bytes / 4,
            ce: ib.flags & IB_FLAG_CE != 0,
        });
    }
    dev.ensure_vm(id).map_err(|e| dev.va_refused(id, e))?;
    let (vmid, pd_addr) = dev
        .users
        .clients
        .get(&id)
        .and_then(|c| c.vm.as_ref())
        .map(|vm| (vm.vmid, vm.pd_addr()))
        .ok_or(errno(EINVAL))?;
    let ctx_switch = dev.users.last_ctx != Some((id, req.ctx_id));
    let Device { mmio, gpu, .. } = dev;
    let g = gpu.as_mut().ok_or(errno(EINVAL))?;
    let prev_seq = g.m4c.last_seq();
    let seq = prev_seq.wrapping_add(1);
    let frame = job_frame(&Job {
        vmid,
        pd_addr,
        ibs: &ibs,
        fence_addr: g.m3.mem.wb_mc_at(WB_GFX_FENCE),
        seq,
        prev_seq,
        ctx_switch,
        user_fence,
    })
    .map_err(|e| {
        log::debug!("amdgpud: client {id}: job refused: {e:?}");
        errno(EINVAL)
    })?;
    if let Err(e) = submit_waiting(mmio, &mut g.m4c, &frame, RING_ROOM_WAIT) {
        log::warn!("amdgpud: client {id}: submit: {e}");
        return Err(errno(EBUSY));
    }
    g.m4c.set_seq(seq);
    dev.emitted64 += 1;
    debug_assert_eq!(dev.emitted64 as u32, seq);
    let fence64 = dev.emitted64;
    dev.users.last_ctx = Some((id, req.ctx_id));
    for bo in &bos {
        bo.last_use
            .store(fence64, std::sync::atomic::Ordering::Relaxed);
    }
    crate::syncobj::signal_out(client, &req.syncobj_out, fence64);
    dev.users.inflight.push_back(Inflight {
        seq,
        at: now_ns(),
        _bos: bos,
    });
    let c = dev.users.clients.entry(id).or_default();
    c.last_seq = Some(seq);
    let pushed = c
        .ctxs
        .get_mut(req.ctx_id)
        .map(|w| w.push(seq))
        .ok_or(errno(EINVAL))?;
    debug_assert_eq!(pushed, handle);
    encode_cs_out(payload, handle).map_err(|e| errno(e.errno()))?;
    log::debug!(
        "amdgpud: client {id}: job {handle} on VMID {vmid}: {} IB(s), fence {seq:#x}",
        ibs.len()
    );
    Ok(0)
}

/// `amdgpu_cs_wait_ioctl`.
pub fn wait_cs(dev: &mut Device, client: u64, payload: &mut [u8]) -> syscall::Result<usize> {
    let args = decode_wait_cs(payload).map_err(|e| errno(e.errno()))?;
    check_ring(args.ip_type, args.ip_instance, args.ring).map_err(|e| errno(e.errno()))?;
    let seq = dev
        .users
        .clients
        .get(&client)
        .and_then(|c| c.ctxs.get(args.ctx_id))
        .ok_or(errno(EINVAL))?
        .lookup(args.handle)
        .map_err(|e| errno(e.errno()))?;
    let done = match seq {
        None => true,
        Some(seq) => dev.fence_wait(seq, args.timeout, || {
            format!("client {client} job {}", args.handle)
        })?,
    };
    encode_wait_cs_out(payload, !done).map_err(|e| errno(e.errno()))?;
    Ok(0)
}
