//! User fences (M5c1): where a CS's FENCE chunk has the GPU write the
//! job's handle. The write is the ring's (VMID 0), so it needs an MC
//! address: VRAM BOs have one; GTT BOs get a GART page from a small pool
//! (Linux pins the BO in GTT, `amdgpu_ttm_alloc_gart`). A page stays with
//! its BO until the BO is gone; a job holds its fence BO until it retires,
//! so a stale GART entry is never written through.
use std::sync::{Arc, Weak};

use amdgpu_logic::uapi::cs::check_user_fence;
use syscall::{Error, EINVAL, ENOMEM};

use crate::gem::GemBo;
use crate::info::Device;
use crate::m3::map_pages;

/// GART pages for user fences, past M3/M4/M4c's fixed pages (0..=45):
/// 16 MiB of the 1 GiB GART. Mesa keeps one fence BO per context.
const FIRST_PAGE: u64 = 128;
const PAGES: u64 = 4096;

/// The GART pages lent to user-fence BOs.
#[derive(Debug, Default)]
pub(crate) struct UfenceGart {
    lent: Vec<(Weak<GemBo>, u64, u64)>,
}

impl UfenceGart {
    fn mc_of(&self, bo: &Arc<GemBo>) -> Option<u64> {
        let w = Arc::downgrade(bo);
        self.lent
            .iter()
            .find(|(b, _, _)| b.ptr_eq(&w))
            .map(|&(_, _, mc)| mc)
    }

    /// A page no live BO holds.
    fn free_page(&mut self) -> Option<u64> {
        self.lent.retain(|(b, _, _)| b.strong_count() > 0);
        (FIRST_PAGE..FIRST_PAGE + PAGES).find(|p| self.lent.iter().all(|&(_, q, _)| q != *p))
    }
}

/// `amdgpu_cs_p1_user_fence` and the BO's GPU address: the MC address the
/// job's handle is written to.
pub(crate) fn user_fence_addr(
    dev: &mut Device,
    bo: &Arc<GemBo>,
    offset: u32,
) -> syscall::Result<u64> {
    use amdgpu_logic::uapi::cs::CsError;
    check_user_fence(bo.size_bytes() as u64, offset).map_err(|e: CsError| Error::new(e.errno()))?;
    let Device {
        mmio, gpu, ufence, ..
    } = dev;
    let g = gpu.as_mut().ok_or(Error::new(EINVAL))?;
    if let Some(off) = bo.vram_offset() {
        return Ok(g.m2.setup.layout.vram_start + off + u64::from(offset));
    }
    let phys = bo.gtt_phys().ok_or(Error::new(EINVAL))?;
    if let Some(mc) = ufence.mc_of(bo) {
        return Ok(mc + u64::from(offset));
    }
    let Some(page) = ufence.free_page() else {
        log::warn!("amdgpud: all {PAGES} user-fence GART pages in use (fence BOs alive)");
        return Err(Error::new(ENOMEM));
    };
    let mc = map_pages(mmio, &mut g.m2, page, phys, 1).map_err(|e| {
        log::warn!("amdgpud: user fence GART map: {e}");
        Error::new(ENOMEM)
    })?;
    ufence.lent.push((Arc::downgrade(bo), page, mc));
    Ok(mc + u64::from(offset))
}
