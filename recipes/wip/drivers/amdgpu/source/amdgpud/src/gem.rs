//! GEM buffer objects (M5b1): what a client's handle points at, and the
//! GEM_CREATE / GEM_MMAP / GEM_WAIT_IDLE ioctls.
//!
//! A BO lives in host memory (dumb buffers), in physically contiguous
//! system memory (GTT; the GPU will reach it through the VM in M5b2), or
//! in CPU-visible VRAM, cleared through BAR0 when created (Linux 3.59
//! promises cleared VRAM). driver-graphics holds BOs as `Arc`s and drops
//! them on GEM_CLOSE or client exit; a VRAM BO cannot reach the allocator
//! then, so its pages go to a release queue the device drains.
use std::alloc::{self, Layout};
use std::fmt;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use amdgpu_logic::gem::{
    create, domain, validate_create, wants_release_digest, GemCreateIn, GemCreatePlan, GemLimits,
};
use amdgpu_logic::gmc::setup::VramBo;
use amdgpu_logic::mem::AllocId;
use amdgpu_logic::sgpages::{self, Chunk};
use amdgpu_logic::uapi::gem::{
    decode_gem_create, decode_gem_mmap, decode_gem_wait_idle, encode_gem_create_out,
    encode_gem_mmap_out, encode_gem_wait_idle_out,
};
use amdgpu_logic::uapi::gem_meta::BoMeta;
use amdgpu_logic::vm::pte::Domain as PteDomain;
use common::dma::Dma;
use common::sgl::Sgl;
use driver_graphics::{Buffer, DriverClient};
use syscall::{Error, ENOENT, ENOMEM, EPERM, PAGE_SIZE};

use crate::adapter::AmdgpuAdapter;
use crate::vram::wc_flush;

/// What GTT and VRAM BOs share with the device: freed VRAM and usage.
#[derive(Debug, Default)]
pub struct Accounting {
    /// VRAM allocations whose BO was dropped, to free in the allocator.
    released: Mutex<Vec<AllocId>>,
    /// Bytes of GTT BOs alive.
    pub gtt_bytes: AtomicU64,
}

impl Accounting {
    /// Take the VRAM allocations released since the last call.
    pub fn take_released(&self) -> Vec<AllocId> {
        match self.released.lock() {
            Ok(mut v) => std::mem::take(&mut *v),
            Err(p) => std::mem::take(&mut *p.into_inner()),
        }
    }
}

enum Backing {
    Host {
        ptr: NonNull<u8>,
        layout: Layout,
    },
    Gtt {
        mem: Dma<[u8]>,
    },
    /// System memory in chunks, each physically contiguous (a BO larger
    /// than the kernel gives in one piece). `pages`: the address of each
    /// 4 KiB page, for the VM's PTEs.
    Scattered {
        mem: Sgl,
        pages: Vec<u64>,
    },
    /// `ptr`: the BAR0 mapping; `None` for a BO the CPU never maps
    /// (NO_CPU_ACCESS), which may lie outside what BAR0 shows.
    Vram {
        bo: VramBo,
        ptr: Option<NonNull<u8>>,
    },
}

/// A GEM object.
pub struct GemBo {
    backing: Backing,
    size: usize,
    acct: Option<Arc<Accounting>>,
    /// GEM_CREATE's arguments, for GEM_OP(GET_GEM_CREATE_INFO).
    pub(crate) create: GemCreateIn,
    /// `preferred_domains`, which GEM_OP(SET_PLACEMENT) changes.
    pub(crate) preferred: AtomicU64,
    /// GEM_METADATA's tiling flags and blob.
    pub(crate) meta: Mutex<BoMeta>,
    /// The 64-bit fence of the last job that listed it ([`NOT_USED`] if
    /// none): what GEM_WAIT_IDLE and a poll of its dmabuf wait for (its
    /// reservation fences in Linux).
    pub(crate) last_use: AtomicU64,
}

/// [`GemBo::last_use`] of a BO no job has used.
pub(crate) const NOT_USED: u64 = u64::MAX;

impl fmt::Debug for GemBo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match &self.backing {
            Backing::Host { .. } => "host",
            Backing::Gtt { .. } => "gtt",
            Backing::Scattered { .. } => "gtt-scattered",
            Backing::Vram { .. } => "vram",
        };
        f.debug_struct("GemBo")
            .field("kind", &kind)
            .field("size", &self.size)
            .finish()
    }
}

fn create_info(size: usize, domains: u64) -> GemCreateIn {
    GemCreateIn {
        bo_size: size as u64,
        alignment: PAGE_SIZE as u64,
        domains,
        domain_flags: 0,
    }
}

impl GemBo {
    fn new(
        backing: Backing,
        size: usize,
        acct: Option<Arc<Accounting>>,
        create: GemCreateIn,
    ) -> Self {
        Self {
            backing,
            size,
            acct,
            preferred: AtomicU64::new(create.domains),
            create,
            meta: Mutex::new(BoMeta::default()),
            last_use: AtomicU64::new(NOT_USED),
        }
    }

    /// Bytes, page-rounded.
    pub(crate) fn size_bytes(&self) -> usize {
        self.size
    }

    /// Physical address of a GTT BO.
    pub(crate) fn gtt_phys(&self) -> Option<usize> {
        match &self.backing {
            Backing::Gtt { mem } => Some(mem.physical()),
            _ => None,
        }
    }

    /// Offset in VRAM of a VRAM BO.
    pub(crate) fn vram_offset(&self) -> Option<u64> {
        match &self.backing {
            Backing::Vram { bo, .. } => Some(bo.offset),
            _ => None,
        }
    }

    /// A zeroed host-memory buffer (dumb buffers). Clients choose the size:
    /// allocation failure must not reach `handle_alloc_error`, which aborts
    /// past the panic hook while the GPU runs, so it panics (and parks).
    pub fn host(size: usize) -> Self {
        let size = size.max(1).next_multiple_of(PAGE_SIZE);
        let layout = Layout::from_size_align(size, PAGE_SIZE).expect("page layout");
        // SAFETY: the layout has a non-zero size.
        let ptr = unsafe { alloc::alloc_zeroed(layout) };
        let Some(ptr) = NonNull::new(ptr) else {
            panic!("out of memory for a {size}-byte dumb buffer");
        };
        Self::new(
            Backing::Host { ptr, layout },
            size,
            None,
            create_info(size, domain::CPU),
        )
    }

    /// A cleared VRAM buffer for scanout (dumb buffers once the display
    /// is up).
    pub fn scanout(bo: VramBo, ptr: NonNull<u8>, acct: Arc<Accounting>) -> Self {
        let size = usize::try_from(bo.bytes).unwrap_or(usize::MAX);
        Self::new(
            Backing::Vram { bo, ptr: Some(ptr) },
            size,
            Some(acct),
            create_info(size, domain::VRAM),
        )
    }

    /// MC address of a VRAM BO: what a CRTC scans out from.
    pub(crate) fn vram_mc_addr(&self) -> Option<u64> {
        match &self.backing {
            Backing::Vram { bo, .. } => Some(bo.mc_addr),
            _ => None,
        }
    }

    /// Where the daemon has the BO mapped (driver-graphics shares these
    /// pages with the client's mmap).
    pub fn ptr(&self) -> *mut u8 {
        match &self.backing {
            Backing::Host { ptr, .. } => ptr.as_ptr(),
            Backing::Vram { ptr, .. } => ptr.map_or(std::ptr::null_mut(), NonNull::as_ptr),
            Backing::Gtt { mem } => mem.virt().cast::<u8>(),
            Backing::Scattered { mem, .. } => mem.as_ptr(),
        }
    }

    /// Where the GPU finds the BO through a VM: its PTE domain and the
    /// address PTEs take (VRAM: the offset in VRAM, as radeon's
    /// `si_vm_init` sets vram_base_offset 0; GTT: the bus address, which
    /// is the physical address here). Host buffers have none.
    pub fn gpu_target(&self) -> Option<(PteDomain, u64)> {
        match &self.backing {
            Backing::Host { .. } => None,
            Backing::Gtt { mem } => Some((PteDomain::Gtt { cached: true }, mem.physical() as u64)),
            // its first page; the others are in `gpu_pages`
            Backing::Scattered { pages, .. } => {
                pages.first().map(|&first| (PteDomain::Gtt { cached: true }, first))
            }
            Backing::Vram { bo, .. } => Some((PteDomain::Vram, bo.offset)),
        }
    }

    /// The address of each 4 KiB page of a BO that is not contiguous: a
    /// mapping of it takes these, not `gpu_target`'s address plus an offset.
    pub fn gpu_pages(&self) -> Option<&[u64]> {
        match &self.backing {
            Backing::Scattered { pages, .. } => Some(pages),
            _ => None,
        }
    }

    /// AMDGPU_GEM_DOMAIN_* the BO is in (host memory counts as CPU).
    pub fn domain(&self) -> u64 {
        match self.backing {
            Backing::Host { .. } => domain::CPU,
            Backing::Gtt { .. } | Backing::Scattered { .. } => domain::GTT,
            Backing::Vram { .. } => domain::VRAM,
        }
    }
}

impl Buffer for GemBo {
    fn size(&self) -> usize {
        self.size
    }
}

impl Drop for GemBo {
    fn drop(&mut self) {
        match &self.backing {
            // SAFETY: allocated in `host` with this layout.
            Backing::Host { ptr, layout } => unsafe { alloc::dealloc(ptr.as_ptr(), *layout) },
            // Dma and Sgl free themselves.
            Backing::Gtt { .. } | Backing::Scattered { .. } => {
                if let Some(a) = &self.acct {
                    a.gtt_bytes.fetch_sub(self.size as u64, Ordering::Relaxed);
                }
            }
            Backing::Vram { bo, ptr } => {
                // A digest reads the BO through uncached BAR0: only for
                // the small BOs amdgpu-info checks, not Mesa's MiB ones.
                if let Some(ptr) = ptr.filter(|_| wants_release_digest(self.size)) {
                    log::info!(
                        "amdgpud: VRAM BO at {:#x} released, contents through BAR0: {:#010x}",
                        bo.offset,
                        vram_digest(ptr, self.size)
                    );
                } else {
                    log::debug!(
                        "amdgpud: VRAM BO at {:#x} ({} bytes) released",
                        bo.offset,
                        self.size
                    );
                }
                if let Some(a) = &self.acct {
                    match a.released.lock() {
                        Ok(mut v) => v.push(bo.id),
                        Err(p) => p.into_inner().push(bo.id),
                    }
                }
            }
        }
    }
}

/// XOR of `word[i] ^ i` over the BO, read through the daemon's own BAR0
/// mapping: what reached VRAM, whatever a client's mapping caches.
/// amdgpu-info prints the value it expects (M5b1 check, by comparing logs).
fn vram_digest(ptr: NonNull<u8>, bytes: usize) -> u32 {
    let words = ptr.as_ptr().cast::<u32>();
    (0..bytes / 4).fold(0, |acc, i| {
        // SAFETY: inside the BO's BAR0 range (`alloc_vram` checked it).
        let w = unsafe { words.add(i).read_volatile() };
        acc ^ w ^ (i as u32)
    })
}

fn err(errno: i32) -> Error {
    Error::new(errno)
}

/// `amdgpu_gem_create_ioctl`: validate, place (VRAM if asked and it fits
/// CPU-visible VRAM, else GTT if allowed), clear, hand out a handle.
pub fn create(
    a: &mut AmdgpuAdapter,
    mut client: DriverClient<'_, AmdgpuAdapter>,
    payload: &mut [u8],
) -> syscall::Result<usize> {
    let args = decode_gem_create(payload).map_err(|e| err(e.errno()))?;
    let f = a.dev.facts();
    let gtt_size = f.gtt_size;
    let limits = GemLimits::si(f.real_vram_size, gtt_size);
    let plan = validate_create(&args, &limits).map_err(|e| err(e.errno()))?;
    let size = usize::try_from(plan.size).map_err(|_| err(ENOMEM))?;
    let acct = Some(a.dev.accounting());
    let mut placed = None;
    let align = plan.page_align.saturating_mul(PAGE_SIZE as u64);
    // A BO the CPU never maps (radeonsi's tiled textures) takes VRAM that
    // BAR0 does not show: 256 MiB of the card's VRAM is CPU-visible, and
    // that part is needed for everything that is mapped.
    if plan.domains & domain::VRAM != 0 && plan.flags & create::NO_CPU_ACCESS != 0 {
        let info = info_of(&plan, size);
        placed = a
            .dev
            .alloc_vram_hidden(plan.size, align)
            .map(|bo| {
                static SAID: AtomicU32 = AtomicU32::new(0);
                if SAID.fetch_add(1, Ordering::Relaxed) < 3 {
                    log::info!(
                        "amdgpud: client {}: {size} byte NO_CPU_ACCESS BO at VRAM {:#x} (not behind BAR0)",
                        client.id,
                        bo.offset
                    );
                }
                GemBo::new(Backing::Vram { bo, ptr: None }, size, acct.clone(), info)
            });
    }
    if placed.is_none() && plan.domains & domain::VRAM != 0 {
        let info = info_of(&plan, size);
        placed = a
            .dev
            .alloc_vram_aligned(plan.size, plan.page_align.saturating_mul(PAGE_SIZE as u64))
            .map(|(bo, ptr)| {
                GemBo::new(
                    Backing::Vram { bo, ptr: Some(ptr) },
                    size,
                    acct.clone(),
                    info,
                )
            });
    }
    // CPU-domain BOs are system pages in Linux too; here contiguous ones,
    // so the GPU can reach them through the VM later.
    if placed.is_none() && plan.allowed_domains & (domain::GTT | domain::CPU) != 0 {
        let used = a.dev.accounting().gtt_bytes.load(Ordering::Relaxed);
        // Linux's GTT manager: never more than gtt_size in GTT.
        if used.saturating_add(plan.size) <= gtt_size {
            placed = gtt(size, acct.clone(), info_of(&plan, size));
        }
    }
    // The kernel hands out at most 4 MiB of contiguous pages: a larger
    // system-memory BO (a window's buffer at 4K is 33 MiB) is made of chunks.
    // Not one that prefers VRAM: it may be a scanout buffer, and a CRTC
    // reads contiguous VRAM only.
    if placed.is_none()
        && plan.domains & domain::VRAM == 0
        && plan.allowed_domains & (domain::GTT | domain::CPU) != 0
        && sgpages::is_scattered(plan.size)
    {
        let used = a.dev.accounting().gtt_bytes.load(Ordering::Relaxed);
        if used.saturating_add(plan.size) <= gtt_size {
            placed = scattered(size, acct.clone(), info_of(&plan, size));
            if placed.is_none() {
                // then it takes CPU-visible VRAM, below
                static FAILED: AtomicU32 = AtomicU32::new(0);
                let n = FAILED.fetch_add(1, Ordering::Relaxed);
                if n < 4 || n % 1000 == 0 {
                    log::warn!(
                        "amdgpud: client {}: no system memory in chunks for a {size} byte BO (failure {})",
                        client.id,
                        n + 1
                    );
                }
            }
            if placed.is_some() {
                static SAID: AtomicU32 = AtomicU32::new(0);
                if SAID.fetch_add(1, Ordering::Relaxed) < 3 {
                    log::info!(
                        "amdgpud: client {}: {size} byte system-memory BO made of scattered chunks",
                        client.id
                    );
                }
            }
        }
    }
    // Failing that it goes to CPU-visible VRAM, of which there is little.
    if placed.is_none() && plan.domains & domain::VRAM == 0 {
        let info = info_of(&plan, size);
        placed = a
            .dev
            .alloc_vram_aligned(plan.size, plan.page_align.saturating_mul(PAGE_SIZE as u64))
            .map(|(bo, ptr)| {
                GemBo::new(
                    Backing::Vram { bo, ptr: Some(ptr) },
                    size,
                    acct.clone(),
                    info,
                )
            });
        if placed.is_some() {
            a.dev.gtt_in_vram = a.dev.gtt_in_vram.saturating_add(1);
            if a.dev.gtt_in_vram <= 4 {
                log::info!(
                    "amdgpud: client {}: {size} byte system-memory BO placed in VRAM (no contiguous pages)",
                    client.id
                );
            }
        }
    }
    let Some(bo) = placed else {
        // Which pool is full, said for the first refusals and then once in
        // a thousand (a client retries in a loop): the desktop went wrong on
        // the Mac Pro when eleven GPU clients filled CPU-visible VRAM
        // (VFIO run of 2026-12-20, 3364 refusals)
        static REFUSED: AtomicU32 = AtomicU32::new(0);
        let n = REFUSED.fetch_add(1, Ordering::Relaxed);
        if n < 8 || n % 1000 == 0 {
            let (vram, visible, gtt) = a.dev.memory_in_use();
            log::warn!(
                "amdgpud: client {}: GEM_CREATE of {size} bytes in domains {:#x}: no memory \
                 (refusal {}; in use: VRAM {} MiB, of it CPU-visible {} MiB, GTT {} MiB)",
                client.id,
                plan.domains,
                n + 1,
                vram >> 20,
                visible >> 20,
                gtt >> 20
            );
        }
        return Err(err(ENOMEM));
    };
    let kind = bo.domain();
    let handle = client.add_buffer(bo);
    encode_gem_create_out(payload, handle).map_err(|e| err(e.errno()))?;
    log::debug!(
        "amdgpud: client {}: BO {handle}: {size} bytes, domain {kind:#x}",
        client.id
    );
    Ok(0)
}

/// What GET_GEM_CREATE_INFO reports: Linux's `amdgpu_bo_size`, page
/// alignment, `preferred_domains` and `flags`.
fn info_of(plan: &GemCreatePlan, size: usize) -> GemCreateIn {
    GemCreateIn {
        bo_size: size as u64,
        alignment: plan.page_align.saturating_mul(PAGE_SIZE as u64),
        domains: plan.domains,
        domain_flags: plan.flags,
    }
}

fn gtt(size: usize, acct: Option<Arc<Accounting>>, info: GemCreateIn) -> Option<GemBo> {
    let mem = Dma::<[u8]>::zeroed_slice(size).ok()?;
    // SAFETY: zeroed bytes are valid u8s.
    let mem = unsafe { mem.assume_init() };
    if let Some(a) = &acct {
        a.gtt_bytes.fetch_add(size as u64, Ordering::Relaxed);
    }
    Some(GemBo::new(Backing::Gtt { mem }, size, acct, info))
}

/// A system-memory BO of chunks (zeroed, as GEM_CREATE promises).
fn scattered(size: usize, acct: Option<Arc<Accounting>>, info: GemCreateIn) -> Option<GemBo> {
    let mem = Sgl::new(size).ok()?;
    let chunks: Vec<Chunk> = mem
        .chunks()
        .iter()
        .map(|c| Chunk {
            offset: c.offset as u64,
            phys: c.phys as u64,
            // Sgl reports the BO's part of a chunk; whole pages, as size is
            len: (c.length as u64).next_multiple_of(sgpages::PAGE),
        })
        .collect();
    let pages = match sgpages::page_addresses(&chunks, size as u64) {
        Ok(pages) => pages,
        Err(e) => {
            log::warn!("amdgpud: a {size} byte scattered BO has unusable chunks: {e:?}");
            return None;
        }
    };
    // SAFETY: `mem` maps `size` (page-rounded) writable bytes at `as_ptr`.
    unsafe { mem.as_ptr().write_bytes(0, size) };
    if let Some(a) = &acct {
        a.gtt_bytes.fetch_add(size as u64, Ordering::Relaxed);
    }
    Some(GemBo::new(Backing::Scattered { mem, pages }, size, acct, info))
}

/// Zero a fresh VRAM BO through BAR0.
pub fn clear_vram(ptr: NonNull<u8>, bytes: usize) {
    // SAFETY: `ptr..ptr+bytes` is a BAR0 range checked by the caller.
    unsafe { ptr.as_ptr().write_bytes(0, bytes) };
    wc_flush();
}

/// `amdgpu_gem_mmap_ioctl`: the fake offset driver-graphics resolves.
pub fn mmap(client: DriverClient<'_, AmdgpuAdapter>, payload: &mut [u8]) -> syscall::Result<usize> {
    let handle = decode_gem_mmap(payload).map_err(|e| err(e.errno()))?;
    // amdgpu_mode_dumb_mmap: -EPERM for a NO_CPU_ACCESS BO.
    if client.buffer(handle).is_some_and(|bo| bo.ptr().is_null()) {
        return Err(err(EPERM));
    }
    let offset = client.map_offset(handle)?;
    encode_gem_mmap_out(payload, offset).map_err(|e| err(e.errno()))?;
    Ok(0)
}

/// `amdgpu_gem_wait_idle_ioctl`: wait for the last job that used the BO
/// (a fence that does not move while the wait is parked, unless the BO is
/// submitted again), up to the deadline and the job timeout;
/// Linux leaves `domain` zero.
pub fn wait_idle(
    a: &mut AmdgpuAdapter,
    client: DriverClient<'_, AmdgpuAdapter>,
    payload: &mut [u8],
) -> syscall::Result<usize> {
    let args = decode_gem_wait_idle(payload).map_err(|e| err(e.errno()))?;
    let bo = client.buffer(args.handle).ok_or(err(ENOENT))?;
    let idle = match bo.last_use.load(Ordering::Relaxed) {
        NOT_USED => true,
        // 64-bit first: a BO idle for 2^31 jobs or more is not a future fence
        seq if a.dev.signaled64(seq) => true,
        seq => a.dev.fence_wait(seq as u32, args.timeout, || {
            format!("client {} GEM_WAIT_IDLE of BO {}", client.id, args.handle)
        })?,
    };
    encode_gem_wait_idle_out(payload, u32::from(!idle), 0).map_err(|e| err(e.errno()))?;
    Ok(0)
}
