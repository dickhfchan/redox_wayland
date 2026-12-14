//! DRM_AMDGPU_GEM_METADATA and DRM_AMDGPU_GEM_OP (M5c1): libdrm sets a
//! BO's tiling and UMD metadata on export and reads them on import.
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard};

use amdgpu_logic::uapi::gem_meta::{
    decode_gem_op, decode_metadata, encode_create_info, encode_metadata, gem_op, set_metadata,
    BoMeta, MetaOp,
};
use driver_graphics::DriverClient;
use syscall::{Error, ENOENT};

use crate::adapter::AmdgpuAdapter;

fn lock(m: &Mutex<BoMeta>) -> MutexGuard<'_, BoMeta> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// `amdgpu_gem_metadata_ioctl`.
pub fn metadata(
    client: DriverClient<'_, AmdgpuAdapter>,
    payload: &mut [u8],
) -> syscall::Result<usize> {
    let req = decode_metadata(payload).map_err(|e| Error::new(e.errno()))?;
    let bo = client.buffer(req.handle).ok_or(Error::new(ENOENT))?;
    let mut meta = lock(&bo.meta);
    match req.op {
        MetaOp::Get => encode_metadata(payload, &meta).map_err(|e| Error::new(e.errno()))?,
        MetaOp::Set => set_metadata(&mut meta, &req).map_err(|e| Error::new(e.errno()))?,
        // amdgpu_gem_metadata_ioctl returns the reserve's 0 for other ops.
        MetaOp::Other(_) => {}
    }
    Ok(0)
}

/// `amdgpu_gem_op_ioctl`: GET_GEM_CREATE_INFO answers after the struct;
/// SET_PLACEMENT changes the preferred domains (nothing moves here, as
/// in Linux until the next validation).
pub fn op(client: DriverClient<'_, AmdgpuAdapter>, payload: &mut [u8]) -> syscall::Result<usize> {
    let (handle, op) = decode_gem_op(payload).map_err(|e| Error::new(e.errno()))?;
    let bo = client.buffer(handle).ok_or(Error::new(ENOENT))?;
    match gem_op(op).map_err(|e| Error::new(e.errno()))? {
        Some(domains) => bo.preferred.store(domains, Ordering::Relaxed),
        None => {
            let mut info = bo.create;
            info.domains = bo.preferred.load(Ordering::Relaxed);
            encode_create_info(payload, &info).map_err(|e| Error::new(e.errno()))?;
        }
    }
    Ok(0)
}
