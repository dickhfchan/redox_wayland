//! drm_ioctl's struct-size rule for fixed-size driver ioctls: the driver
//! sees its own struct size (the caller's bytes, zero-filled or cut), and
//! the caller gets back no more than it passed.
#![allow(clippy::indexing_slicing)]

use amdgpu_logic::uapi::abi;
use amdgpu_logic::uapi::size::{back_to_user, kernel_size, to_kernel};

#[test]
fn fixed_sizes_are_linux_6_12s() {
    assert_eq!(kernel_size(abi::DRM_AMDGPU_GEM_CREATE), Some(32));
    assert_eq!(kernel_size(abi::DRM_AMDGPU_GEM_MMAP), Some(8));
    assert_eq!(kernel_size(abi::DRM_AMDGPU_CTX), Some(16));
    assert_eq!(kernel_size(abi::DRM_AMDGPU_GEM_METADATA), Some(288));
    assert_eq!(kernel_size(abi::DRM_AMDGPU_GEM_WAIT_IDLE), Some(16));
    assert_eq!(kernel_size(abi::DRM_AMDGPU_GEM_VA), Some(40));
    assert_eq!(kernel_size(abi::DRM_AMDGPU_WAIT_CS), Some(32));
    assert_eq!(kernel_size(abi::DRM_AMDGPU_FENCE_TO_HANDLE), Some(32));
    // Carried with what they point at: decoded as they come.
    assert_eq!(kernel_size(abi::DRM_AMDGPU_INFO), None);
    assert_eq!(kernel_size(abi::DRM_AMDGPU_CS), None);
    assert_eq!(kernel_size(abi::DRM_AMDGPU_GEM_OP), None);
}

#[test]
fn a_longer_struct_is_cut_and_its_tail_kept() {
    // libdrm 2.4.125's drm_amdgpu_gem_va is 64 bytes (timeline fields).
    let mut user: Vec<u8> = (0..64).collect();
    let mut k = to_kernel(&user, 40);
    assert_eq!(k, (0..40).collect::<Vec<u8>>());
    k[0] = 0xAA;
    back_to_user(&mut user, &k);
    assert_eq!(user[0], 0xAA);
    assert_eq!(&user[40..], &(40..64).collect::<Vec<u8>>()[..]);
}

#[test]
fn a_shorter_struct_is_zero_filled_and_copied_back_short() {
    let mut user = vec![7u8; 24];
    let mut k = to_kernel(&user, 40);
    assert_eq!(&k[..24], &[7u8; 24]);
    assert_eq!(&k[24..], &[0u8; 16]);
    k[23] = 1;
    k[30] = 9;
    back_to_user(&mut user, &k);
    assert_eq!(user.len(), 24);
    assert_eq!(user[23], 1);
}
