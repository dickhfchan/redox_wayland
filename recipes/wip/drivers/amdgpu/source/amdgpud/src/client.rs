//! What amdgpud keeps per client (M5b2): its contexts and VM, plus the
//! device-wide VMID pool, jobs in flight and last VM fault per VMID.
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use amdgpu_logic::uapi::ctx::CtxTable;
use amdgpu_logic::uapi::GpuvmFault;

use crate::gem::GemBo;
use crate::vmm::ClientVm;

/// VMIDs 1..=15 are for clients; 0 is the kernel's (GART).
pub const CLIENT_VMIDS: std::ops::RangeInclusive<u32> = 1..=15;

/// One open DRM file.
#[derive(Default)]
pub struct Client {
    /// DRM_AMDGPU_CTX contexts and their job handles.
    pub ctxs: CtxTable,
    /// The VM, created on the first GEM_VA or CS.
    pub vm: Option<ClientVm>,
    /// The fence of its last job.
    pub last_seq: Option<u32>,
}

/// A job on the gfx ring: its fence and the BOs it must keep alive.
pub struct Inflight {
    /// Its fence value.
    pub seq: u32,
    /// When it was submitted (CLOCK_MONOTONIC ns): its timeout runs from
    /// here.
    pub at: u64,
    /// BO_HANDLES, kept until the fence signals.
    pub _bos: Vec<Arc<GemBo>>,
}

/// Every client's state.
#[derive(Default)]
pub struct Users {
    /// By driver-graphics client id.
    pub clients: HashMap<u64, Client>,
    /// Which client holds each VMID.
    pub vmids: [Option<u64>; 16],
    /// Jobs not yet seen signaled, oldest first.
    pub inflight: VecDeque<Inflight>,
    /// (client, ctx) of the last job: a different one is a context switch.
    pub last_ctx: Option<(u64, u32)>,
    /// Last VM fault per VMID (INFO GPUVM_FAULT).
    pub faults: [GpuvmFault; 16],
    /// VMs of clients that closed while their job hung: their tables,
    /// VMID and BOs stay taken, since the GPU may still use them.
    pub zombies: Vec<ClientVm>,
    /// BOs whose PTEs could not be cleared.
    pub leaked: Vec<Arc<GemBo>>,
}

impl Users {
    /// A free client VMID, now held by `client`.
    pub fn take_vmid(&mut self, client: u64) -> Option<u32> {
        let vmid = CLIENT_VMIDS
            .clone()
            .find(|&v| self.vmids[v as usize].is_none())?;
        self.vmids[vmid as usize] = Some(client);
        self.faults[vmid as usize] = GpuvmFault::default();
        Some(vmid)
    }

    /// Give `vmid` back.
    pub fn release_vmid(&mut self, vmid: u32) {
        if let Some(slot) = self.vmids.get_mut(vmid as usize) {
            *slot = None;
        }
    }

    /// The client holding `vmid`.
    pub fn client_of(&self, vmid: u32) -> Option<u64> {
        self.vmids.get(vmid as usize).copied().flatten()
    }

    /// `client`'s last VM fault (zeros if none, or no VM).
    pub fn fault_of(&self, client: u64) -> GpuvmFault {
        self.clients
            .get(&client)
            .and_then(|c| c.vm.as_ref())
            .and_then(|vm| self.faults.get(vm.vmid as usize).copied())
            .unwrap_or_default()
    }
}
