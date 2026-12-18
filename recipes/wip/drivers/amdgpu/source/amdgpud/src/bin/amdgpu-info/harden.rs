//! M5c2a checks: a mapped BO outlives GEM_CLOSE until munmap (freed VRAM
//! is never reachable through a stale mapping), GEM_CLOSE unmaps the BO
//! from the GPU VM, and GETPLANE of an unknown plane is refused while the
//! node keeps serving.
use std::fs::File;
use std::os::fd::AsRawFd;

use amdgpu_logic::uapi::abi::*;

use super::gem::{close, create, map_offset, Map, CPU_ACCESS_REQUIRED, DOMAIN_GTT, DOMAIN_VRAM};
use super::submit::gem_va;
use super::{info, u64_at, Out};

const BO_BYTES: u64 = 64 * 1024;
const MARK: u32 = 0x5AFE_C105;
const VA: u64 = 0x40_0000;
const OP_MAP: u32 = 1;
/// DRM_IOCTL_MODE_GETPLANE: _IOWR('d', 0xB6, struct drm_mode_get_plane) (32 bytes).
const DRM_IOCTL_MODE_GETPLANE: libc::c_ulong = 0xC020_64B6;

fn vram_usage(fd: &File) -> u64 {
    info(fd, AMDGPU_INFO_VRAM_USAGE, [0; 4], 8).map_or(u64::MAX, |b| u64_at(&b, 0))
}

fn alive(fd: &File) -> bool {
    info(fd, AMDGPU_INFO_ACCEL_WORKING, [0; 4], 4).is_ok()
}

fn mapped_close(out: &mut Out, fd: &File) {
    let Ok(h) = create(fd, BO_BYTES, DOMAIN_VRAM, CPU_ACCESS_REQUIRED) else {
        out.check(false, "harden: VRAM GEM_CREATE");
        return;
    };
    let Some(map) = map_offset(fd, h)
        .ok()
        // Not a whole number of pages: the kernel unmaps whole pages.
        .and_then(|o| Map::new(fd, o, BO_BYTES as usize - 0x800))
    else {
        out.check(false, "harden: mapping the VRAM BO");
        return;
    };
    map.write(0, MARK);
    let before = vram_usage(fd);
    out.check(close(fd, h), "harden: GEM_CLOSE of a mapped VRAM BO");
    let after_close = vram_usage(fd);
    out.check(
        after_close == before && map.read(0) == MARK,
        &format!(
            "harden: still allocated and readable while mapped ({before} -> {after_close} bytes)"
        ),
    );
    drop(map);
    let after_unmap = vram_usage(fd);
    out.check(
        after_unmap.wrapping_add(BO_BYTES) == before,
        &format!("harden: freed at munmap ({after_close} -> {after_unmap} bytes)"),
    );
}

fn va_close(out: &mut Out, fd: &File) {
    let (Ok(a), Ok(b)) = (
        create(fd, BO_BYTES, DOMAIN_GTT, 0),
        create(fd, BO_BYTES, DOMAIN_GTT, 0),
    ) else {
        out.check(false, "harden: GTT GEM_CREATE");
        return;
    };
    let first = gem_va(fd, OP_MAP, a, VA, 0, BO_BYTES);
    out.check(
        first.is_ok(),
        &format!("harden: GEM_VA map at {VA:#x} ({first:?})"),
    );
    out.check(close(fd, a), "harden: GEM_CLOSE of a VA-mapped BO");
    let again = gem_va(fd, OP_MAP, b, VA, 0, BO_BYTES);
    out.check(
        again.is_ok(),
        &format!("harden: GEM_CLOSE unmapped it: {VA:#x} maps again ({again:?})"),
    );
    close(fd, b);
}

/// GETPLANE of an unknown plane panicked driver-graphics. (A call without
/// metadata and a plain dup never reach the scheme as such: redox-scheme
/// always delivers metadata, and the kernel answers an empty dup itself.)
fn malformed(out: &mut Out, fd: &File) {
    let mut plane = [0u8; 32];
    plane[0..4].copy_from_slice(&0xDEADu32.to_le_bytes());
    // SAFETY: GETPLANE reads and writes the 32 bytes of `plane`.
    let r = unsafe { libc::ioctl(fd.as_raw_fd(), DRM_IOCTL_MODE_GETPLANE, plane.as_mut_ptr()) };
    out.check(
        r != 0 && alive(fd),
        &format!("harden: GETPLANE of an unknown plane is refused ({r}), node alive"),
    );
}

pub(super) fn run(out: &mut Out, fd: &File) {
    mapped_close(out, fd);
    va_close(out, fd);
    malformed(out, fd);
}
