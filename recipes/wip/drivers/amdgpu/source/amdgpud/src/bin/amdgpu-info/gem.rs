//! M5b1 checks: GEM_CREATE in GTT and VRAM, GEM_MMAP + mmap twice (what
//! one mapping writes the other reads, and fresh BOs are zero),
//! GEM_WAIT_IDLE, the usage counters, refusals, and GEM_CLOSE giving the
//! memory back. GTT first: if mapping VRAM through BAR0 hangs (risk R5),
//! the GTT result is already on the serial console.
use std::fs::File;
use std::os::fd::AsRawFd;

use amdgpu_logic::uapi::abi::*;

use super::{call, info, u32_at, u64_at, Out};

pub(super) const DOMAIN_GTT: u64 = 0x2;
pub(super) const DOMAIN_VRAM: u64 = 0x4;
pub(super) const CPU_ACCESS_REQUIRED: u64 = 0x1;
const BO_BYTES: usize = 64 * 1024;
/// `DRM_IOCTL_GEM_CLOSE`: _IOW('d', 0x09, struct drm_gem_close) (8 bytes).
const DRM_IOCTL_GEM_CLOSE: libc::c_ulong = 0x4008_6409;
const ENOENT: usize = 2;
const EINVAL: usize = 22;

pub(super) fn nr(n: u32) -> u64 {
    0x40 + u64::from(n)
}

pub(super) fn create(fd: &File, size: u64, domains: u64, flags: u64) -> Result<u32, usize> {
    let mut p = [0u8; 32];
    p[0..8].copy_from_slice(&size.to_le_bytes());
    p[8..16].copy_from_slice(&4096u64.to_le_bytes());
    p[16..24].copy_from_slice(&domains.to_le_bytes());
    p[24..32].copy_from_slice(&flags.to_le_bytes());
    call(fd, nr(DRM_AMDGPU_GEM_CREATE), &mut p)?;
    Ok(u32_at(&p, 0))
}

pub(super) fn map_offset(fd: &File, handle: u32) -> Result<u64, usize> {
    let mut p = [0u8; 8];
    p[0..4].copy_from_slice(&handle.to_le_bytes());
    call(fd, nr(DRM_AMDGPU_GEM_MMAP), &mut p)?;
    Ok(u64_at(&p, 0))
}

fn wait_idle(fd: &File, handle: u32) -> Result<(u32, u32), usize> {
    let mut p = [0u8; 16];
    p[0..4].copy_from_slice(&handle.to_le_bytes());
    p[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
    call(fd, nr(DRM_AMDGPU_GEM_WAIT_IDLE), &mut p)?;
    Ok((u32_at(&p, 0), u32_at(&p, 4)))
}

pub(super) fn close(fd: &File, handle: u32) -> bool {
    let mut arg = [handle, 0u32];
    // SAFETY: DRM_IOCTL_GEM_CLOSE reads 8 bytes from `arg`.
    unsafe { libc::ioctl(fd.as_raw_fd(), DRM_IOCTL_GEM_CLOSE, arg.as_mut_ptr()) == 0 }
}

fn usage(fd: &File, query: u32) -> u64 {
    info(fd, query, [0; 4], 8).map_or(u64::MAX, |b| u64_at(&b, 0))
}

/// A shared mapping of BO bytes `0..len` at the fake `offset`.
pub(super) struct Map {
    ptr: *mut u32,
    len: usize,
}

impl Map {
    pub(super) fn new(fd: &File, offset: u64, len: usize) -> Option<Self> {
        let off = libc::off_t::try_from(offset).ok()?;
        // SAFETY: a fresh shared mapping; amdgpud resolves the offset.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                off,
            )
        };
        (ptr != libc::MAP_FAILED).then(|| Self {
            ptr: ptr.cast(),
            len,
        })
    }

    fn words(&self) -> usize {
        self.len / 4
    }

    pub(super) fn read(&self, i: usize) -> u32 {
        // SAFETY: i < words() (callers loop below it); mapped while self lives.
        unsafe { self.ptr.add(i).read_volatile() }
    }

    pub(super) fn write(&self, i: usize, v: u32) {
        // SAFETY: as in `read`.
        unsafe { self.ptr.add(i).write_volatile(v) }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: mapped in `new` with this length.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
    }
}

fn pattern(i: usize) -> u32 {
    (i as u32).wrapping_mul(0x9E37_79B9) ^ 0xA5A5_0000
}

/// Create a BO, map it twice, check zero-fill and write/read-back; returns
/// the handle for the caller to close.
fn exercise(out: &mut Out, fd: &File, name: &str, domains: u64, flags: u64) -> Option<u32> {
    let handle = match create(fd, BO_BYTES as u64, domains, flags) {
        Ok(h) => h,
        Err(e) => {
            out.check(false, &format!("{name}: GEM_CREATE (errno {e})"));
            return None;
        }
    };
    out.check(
        handle != 0,
        &format!("{name}: GEM_CREATE gave handle {handle}"),
    );
    let idle = wait_idle(fd, handle);
    out.check(
        idle == Ok((0, 0)),
        &format!("{name}: GEM_WAIT_IDLE says idle ({idle:x?})"),
    );
    let offset = match map_offset(fd, handle) {
        Ok(o) => o,
        Err(e) => {
            out.check(false, &format!("{name}: GEM_MMAP (errno {e})"));
            return Some(handle);
        }
    };
    out.say(&format!("{name}: GEM_MMAP offset {offset:#x}"));
    let (Some(a), Some(b)) = (
        Map::new(fd, offset, BO_BYTES),
        Map::new(fd, offset, BO_BYTES),
    ) else {
        out.check(false, &format!("{name}: mmap of the BO"));
        return Some(handle);
    };
    let nonzero = (0..a.words()).filter(|&i| a.read(i) != 0).count();
    out.check(
        nonzero == 0,
        &format!("{name}: new BO reads zero ({nonzero} words not)"),
    );
    for i in 0..a.words() {
        a.write(i, pattern(i));
    }
    let bad: Vec<usize> = (0..b.words())
        .filter(|&i| b.read(i) != pattern(i))
        .collect();
    out.check(
        bad.is_empty(),
        &format!(
            "{name}: second mapping reads the first's writes ({} of {} words differ, first {:?})",
            bad.len(),
            b.words(),
            bad.first()
        ),
    );
    // amdgpud logs what it reads through its own (uncached) BAR0 mapping
    // when the BO is released; equal values mean the writes reached VRAM,
    // not just this process's cache. Compared by reading the log.
    let digest = (0..a.words()).fold(0u32, |acc, i| acc ^ pattern(i) ^ i as u32);
    out.say(&format!(
        "{name}: expect amdgpud's release digest {digest:#010x} (VRAM BOs only)"
    ));
    Some(handle)
}

/// GEM checks; GTT then VRAM.
pub fn run(out: &mut Out, fd: &File) {
    let gtt0 = usage(fd, AMDGPU_INFO_GTT_USAGE);
    let gtt = exercise(out, fd, "GTT", DOMAIN_GTT, 0);
    let gtt1 = usage(fd, AMDGPU_INFO_GTT_USAGE);
    out.check(
        gtt.is_none() || gtt1 == gtt0.wrapping_add(BO_BYTES as u64),
        &format!("GTT_USAGE {gtt0} -> {gtt1}"),
    );

    let vram0 = usage(fd, AMDGPU_INFO_VRAM_USAGE);
    let vram = exercise(out, fd, "VRAM", DOMAIN_VRAM, CPU_ACCESS_REQUIRED);
    let vram1 = usage(fd, AMDGPU_INFO_VRAM_USAGE);
    out.check(
        vram.is_none() || vram1 == vram0.wrapping_add(BO_BYTES as u64),
        &format!("VRAM_USAGE {vram0} -> {vram1}"),
    );

    let bad_flags = create(fd, 4096, DOMAIN_GTT, 1 << 30);
    out.check(
        bad_flags == Err(EINVAL),
        &format!("GEM_CREATE with an unknown flag is refused ({bad_flags:?})"),
    );
    let zero = create(fd, 0, DOMAIN_GTT, 0);
    out.check(
        zero == Err(EINVAL),
        &format!("GEM_CREATE of 0 bytes is refused ({zero:?})"),
    );
    let huge = create(fd, 1 << 40, DOMAIN_VRAM, 0);
    out.check(
        huge.is_err(),
        &format!("GEM_CREATE of 1 TiB is refused ({huge:?})"),
    );
    let none = wait_idle(fd, 0x7777);
    out.check(
        none == Err(ENOENT),
        &format!("GEM_WAIT_IDLE on an unknown handle is ENOENT ({none:?})"),
    );
    out.check(
        map_offset(fd, 0x7777).is_err(),
        "GEM_MMAP on an unknown handle is refused",
    );

    for (name, handle) in [("GTT", gtt), ("VRAM", vram)] {
        if let Some(h) = handle {
            out.check(close(fd, h), &format!("{name}: GEM_CLOSE"));
        }
    }
    let gtt2 = usage(fd, AMDGPU_INFO_GTT_USAGE);
    let vram2 = usage(fd, AMDGPU_INFO_VRAM_USAGE);
    out.check(
        gtt2 == gtt0 && vram2 == vram0,
        &format!("usage back after GEM_CLOSE: GTT {gtt2} (was {gtt0}), VRAM {vram2} (was {vram0})"),
    );
}
