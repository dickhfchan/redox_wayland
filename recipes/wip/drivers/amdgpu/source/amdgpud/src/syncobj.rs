//! Syncobjs (M5c2b2): driver-graphics keeps the tables and fds; amdgpud
//! gives them its fences and says when those signal. A fence is the gfx
//! ring's sequence number in 64 bits ([`Device::emitted64`]), so a
//! syncobj kept across 2^31 jobs still reads as signaled.
//!
//! CS: SYNCOBJ_IN needs no wait on the one in-order ring (every fence in a
//! syncobj is of a job already on it, or the stub), but each syncobj must
//! exist (ENOENT) and hold a fence (EINVAL), as `amdgpu_syncobj_lookup_and_add`
//! checks; SYNCOBJ_OUT syncobjs must exist (EINVAL, as
//! `amdgpu_cs_p2_syncobj_out`) and get the job's fence once it is on the
//! ring. FENCE_TO_HANDLE makes a syncobj of a job's fence.
use amdgpu_logic::uapi::cs::check_ring;
use amdgpu_logic::uapi::fence_handle::{
    decode_fence_to_handle, encode_fence_to_handle_out, extend_seq, what,
};
use driver_graphics::{DriverClient, SyncFence};
use syscall::{Error, EINVAL, ENOENT};

use crate::adapter::AmdgpuAdapter;
use crate::info::Device;

fn errno(e: i32) -> Error {
    Error::new(e)
}

impl Device {
    /// The 64-bit value of ring fence `seq` (one emitted already).
    pub(crate) fn seq64(&self, seq: u32) -> u64 {
        extend_seq(seq, self.emitted64)
    }

    /// Whether 64-bit fence `fence` has signaled (no GPU: nothing runs).
    /// A hung job's fence counts as signaled once its job timeout passes,
    /// as Linux's timeout handler signals it (with an error) after a reset,
    /// so syncobj waits, sync_files and dmabuf polls end as WAIT_CS does.
    /// Until then the timer is armed for that moment: a hung GPU raises no
    /// interrupts to wake the daemon.
    pub(crate) fn signaled64(&mut self, fence: u64) -> bool {
        self.service();
        let Some(g) = self.gpu.as_ref() else {
            return true;
        };
        let written = g.m3.mem.wb_read(crate::m4c::ring::WB_GFX_FENCE);
        if extend_seq(written, self.emitted64) >= fence {
            return true;
        }
        let now = crate::jobs::now_ns();
        let hang = self.hang_at(fence as u32, now);
        if now >= hang {
            if self.hang_logged != Some(fence as u32) {
                self.hang_logged = Some(fence as u32);
                self.log_hang(&format!("a syncobj or dmabuf fence {fence}"));
            }
            return true;
        }
        self.wake_at = Some(self.wake_at.map_or(hang, |w| w.min(hang)));
        false
    }
}

/// The syncobjs a job waits for: each known and with a fence.
pub(crate) fn check_in(
    client: &DriverClient<'_, AmdgpuAdapter>,
    handles: &[u32],
) -> syscall::Result<()> {
    for &h in handles {
        match client.syncobj_fence(h) {
            None => return Err(errno(ENOENT)),
            Some(None) => return Err(errno(EINVAL)),
            Some(Some(_)) => {}
        }
    }
    Ok(())
}

/// The syncobjs a job signals: each known.
pub(crate) fn check_out(
    client: &DriverClient<'_, AmdgpuAdapter>,
    handles: &[u32],
) -> syscall::Result<()> {
    if handles.iter().all(|&h| client.syncobj_fence(h).is_some()) {
        Ok(())
    } else {
        Err(errno(EINVAL))
    }
}

/// Give the job's fence to the SYNCOBJ_OUT syncobjs (checked before).
pub(crate) fn signal_out(client: &DriverClient<'_, AmdgpuAdapter>, handles: &[u32], fence: u64) {
    for &h in handles {
        client.set_syncobj_fence(h, SyncFence::Driver(fence));
    }
}

/// `amdgpu_cs_fence_to_handle_ioctl` for GET_SYNCOBJ (relibc makes the
/// fds of the other kinds from it): a new syncobj holding the job's fence,
/// or the stub for a job too old to remember.
pub fn fence_to_handle(
    a: &mut AmdgpuAdapter,
    mut client: DriverClient<'_, AmdgpuAdapter>,
    payload: &mut [u8],
) -> syscall::Result<usize> {
    let args = decode_fence_to_handle(payload).map_err(|e| errno(e.errno()))?;
    if args.what != what::GET_SYNCOBJ {
        return Err(errno(EINVAL));
    }
    check_ring(args.ip_type, args.ip_instance, args.ring).map_err(|e| errno(e.errno()))?;
    let dev = &mut a.dev;
    let seq = dev
        .users
        .clients
        .get(&client.id)
        .and_then(|c| c.ctxs.get(args.ctx_id))
        .ok_or(errno(EINVAL))?
        .lookup(args.seq_no)
        .map_err(|e| errno(e.errno()))?;
    let fence = match seq {
        Some(seq) => SyncFence::Driver(dev.seq64(seq)),
        None => SyncFence::Signaled,
    };
    let handle = client.add_syncobj(Some(fence));
    encode_fence_to_handle_out(payload, handle).map_err(|e| errno(e.errno()))?;
    Ok(0)
}
