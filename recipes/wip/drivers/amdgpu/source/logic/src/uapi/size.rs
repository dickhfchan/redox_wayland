//! `drm_ioctl`'s struct-size rule: a caller built against a newer or older
//! uapi header passes a struct of another size. Linux gives the driver a
//! buffer of the driver's size (the caller's bytes, zero-filled or cut)
//! and copies back only the caller's size. Applied here to the ioctls
//! that are a fixed struct; INFO, CS and GEM_OP carry what they point at
//! (see `marshal`) and are decoded as they come.
use alloc::vec::Vec;

use super::abi;

/// The struct size this driver decodes (Linux v6.12's) for ioctl `nr`.
pub fn kernel_size(nr: u32) -> Option<usize> {
    Some(match nr {
        abi::DRM_AMDGPU_GEM_CREATE => 32,
        abi::DRM_AMDGPU_GEM_MMAP => 8,
        abi::DRM_AMDGPU_CTX => 16,
        abi::DRM_AMDGPU_GEM_METADATA => 288,
        abi::DRM_AMDGPU_GEM_WAIT_IDLE => 16,
        abi::DRM_AMDGPU_GEM_VA => 40,
        abi::DRM_AMDGPU_WAIT_CS => 32,
        abi::DRM_AMDGPU_FENCE_TO_HANDLE => 32,
        _ => return None,
    })
}

/// The caller's bytes as a `ksize` struct.
pub fn to_kernel(user: &[u8], ksize: usize) -> Vec<u8> {
    let mut k = Vec::with_capacity(ksize);
    k.extend(user.iter().take(ksize));
    k.resize(ksize, 0);
    k
}

/// Copy the driver's answer back, no further than the caller's struct.
pub fn back_to_user(user: &mut [u8], kernel: &[u8]) {
    for (u, k) in user.iter_mut().zip(kernel) {
        *u = *k;
    }
}
