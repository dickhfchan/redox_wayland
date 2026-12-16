//! amdgpu ioctl marshalling for relibc (M5c1). A Redox scheme call
//! carries one byte buffer, so what an ioctl struct points at travels
//! inline: INFO's answer area after the struct; CS's chunks after
//! `drm_amdgpu_cs_in`, each as `chunk_id`, `length_dw` and its data (the
//! BO_HANDLES data being `drm_amdgpu_bo_list_in` and its entries);
//! GEM_OP's GET_GEM_CREATE_INFO answer after the struct. Every other
//! amdgpu ioctl is its struct alone. The generic syncobj ioctls that
//! point at handle arrays (WAIT, RESET, SIGNAL; M5c2b2) carry them after
//! their struct, on any DRM node: their numbers are not amdgpu's.
//!
//! This file is both `amdgpu_logic::marshal`, tested on the host, and
//! relibc's `sys_ioctl/redox/amdgpu_marshal.rs` (redox-amdgpu-ioctl.patch
//! adds it verbatim; a test compares the two), so it uses only `alloc`.
use alloc::vec::Vec;

/// DRM_IOCTL_AMDGPU_CS's number.
pub const CS: u8 = 0x44;
/// DRM_IOCTL_AMDGPU_INFO's number.
pub const INFO: u8 = 0x45;
/// DRM_IOCTL_AMDGPU_GEM_OP's number.
pub const GEM_OP: u8 = 0x50;
/// DRM_IOCTL_SYNCOBJ_WAIT's number.
pub const SYNCOBJ_WAIT: u8 = 0xC3;
/// DRM_IOCTL_SYNCOBJ_RESET's number.
pub const SYNCOBJ_RESET: u8 = 0xC4;
/// DRM_IOCTL_SYNCOBJ_SIGNAL's number.
pub const SYNCOBJ_SIGNAL: u8 = 0xC5;
/// The most bytes one call carries (Linux has no such limit; Mesa's
/// largest CS is far below it).
pub const MAX_WIRE_BYTES: usize = 16 << 20;

const CS_IN_BYTES: usize = 24;
const INFO_BYTES: usize = 32;
const GEM_OP_BYTES: usize = 16;
const CREATE_INFO_BYTES: usize = 32;
const CHUNK_BYTES: usize = 16;
const BO_LIST_IN_BYTES: usize = 24;
const CHUNK_ID_BO_HANDLES: u32 = 0x06;
const GEM_OP_GET_GEM_CREATE_INFO: u32 = 0;
/// `sizeof(struct drm_syncobj_wait)`.
const SYNCOBJ_WAIT_BYTES: usize = 40;
/// `sizeof(struct drm_syncobj_array)`.
const SYNCOBJ_ARRAY_BYTES: usize = 16;

/// Why a call cannot be marshalled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarshalError {
    /// A pointer that does not reach readable or writable memory (EFAULT).
    Fault,
    /// More than [`MAX_WIRE_BYTES`] (ENOMEM).
    TooBig,
    /// A struct of the wrong size or shape (EINVAL).
    Invalid,
}

/// The caller's memory, where the struct's pointers point.
pub trait UserMem {
    /// `len` bytes at `addr`.
    fn read(&self, addr: u64, len: usize) -> Result<Vec<u8>, MarshalError>;
    /// Store `data` at `addr`.
    fn write(&mut self, addr: u64, data: &[u8]) -> Result<(), MarshalError>;
}

fn u32_at(b: &[u8], off: usize) -> Result<u32, MarshalError> {
    let mut w = [0u8; 4];
    w.copy_from_slice(b.get(off..off + 4).ok_or(MarshalError::Invalid)?);
    Ok(u32::from_le_bytes(w))
}

fn u64_at(b: &[u8], off: usize) -> Result<u64, MarshalError> {
    Ok(u64::from(u32_at(b, off)?) | (u64::from(u32_at(b, off + 4)?) << 32))
}

fn exact(arg: &[u8], len: usize) -> Result<(), MarshalError> {
    if arg.len() == len {
        Ok(())
    } else {
        Err(MarshalError::Invalid)
    }
}

fn grow(wire: &mut Vec<u8>, more: usize) -> Result<(), MarshalError> {
    if wire.len().saturating_add(more) > MAX_WIRE_BYTES {
        return Err(MarshalError::TooBig);
    }
    wire.reserve(more);
    Ok(())
}

/// The bytes to send for ioctl `nr` (0x40-based) with struct `arg`.
pub fn to_wire(nr: u8, arg: &[u8], mem: &impl UserMem) -> Result<Vec<u8>, MarshalError> {
    match nr {
        INFO => {
            exact(arg, INFO_BYTES)?;
            let size = u32_at(arg, 8)? as usize;
            let mut wire = arg.to_vec();
            grow(&mut wire, size)?;
            wire.extend(mem.read(u64_at(arg, 0)?, size)?);
            Ok(wire)
        }
        CS => cs_to_wire(arg, mem),
        // handles, timeout, count_handles, ...: the handles follow.
        SYNCOBJ_WAIT => handles_to_wire(arg, SYNCOBJ_WAIT_BYTES, 16, mem),
        // handles, count_handles, pad.
        SYNCOBJ_RESET | SYNCOBJ_SIGNAL => handles_to_wire(arg, SYNCOBJ_ARRAY_BYTES, 8, mem),
        GEM_OP => {
            exact(arg, GEM_OP_BYTES)?;
            let mut wire = arg.to_vec();
            if u32_at(arg, 4)? == GEM_OP_GET_GEM_CREATE_INFO {
                wire.resize(GEM_OP_BYTES + CREATE_INFO_BYTES, 0);
            }
            Ok(wire)
        }
        _ => Ok(arg.to_vec()),
    }
}

/// A struct of `len` bytes pointing (at offset 0) at `u32` handles whose
/// count is at `count_at`: the struct, then the handles.
fn handles_to_wire(
    arg: &[u8],
    len: usize,
    count_at: usize,
    mem: &impl UserMem,
) -> Result<Vec<u8>, MarshalError> {
    exact(arg, len)?;
    let bytes = (u32_at(arg, count_at)? as usize)
        .checked_mul(4)
        .ok_or(MarshalError::TooBig)?;
    let mut wire = arg.to_vec();
    grow(&mut wire, bytes)?;
    wire.extend(mem.read(u64_at(arg, 0)?, bytes)?);
    Ok(wire)
}

fn cs_to_wire(arg: &[u8], mem: &impl UserMem) -> Result<Vec<u8>, MarshalError> {
    exact(arg, CS_IN_BYTES)?;
    let num = u32_at(arg, 8)? as usize;
    let table_bytes = num.checked_mul(8).ok_or(MarshalError::TooBig)?;
    if table_bytes > MAX_WIRE_BYTES {
        return Err(MarshalError::TooBig);
    }
    let table = mem.read(u64_at(arg, 16)?, table_bytes)?;
    let mut wire = arg.to_vec();
    for i in 0..num {
        let c = mem.read(u64_at(&table, i * 8)?, CHUNK_BYTES)?;
        let id = u32_at(&c, 0)?;
        let len = (u32_at(&c, 4)? as usize)
            .checked_mul(4)
            .ok_or(MarshalError::TooBig)?;
        grow(&mut wire, 8usize.saturating_add(len))?;
        let mut data = mem.read(u64_at(&c, 8)?, len)?;
        if id == CHUNK_ID_BO_HANDLES && data.len() >= BO_LIST_IN_BYTES {
            data.truncate(BO_LIST_IN_BYTES);
            let number = u32_at(&data, 8)? as usize;
            let size = u32_at(&data, 12)? as usize;
            if !size.is_multiple_of(4) {
                return Err(MarshalError::Invalid);
            }
            let bytes = number.checked_mul(size).ok_or(MarshalError::TooBig)?;
            grow(&mut wire, BO_LIST_IN_BYTES.saturating_add(bytes))?;
            data.extend(mem.read(u64_at(&data, 16)?, bytes)?);
        }
        let dw = u32::try_from(data.len() / 4).map_err(|_| MarshalError::TooBig)?;
        wire.extend(id.to_le_bytes());
        wire.extend(dw.to_le_bytes());
        wire.extend(data);
    }
    Ok(wire)
}

/// After the call: update `arg` and the memory it points at from `wire`.
pub fn from_wire(
    nr: u8,
    arg: &mut [u8],
    wire: &[u8],
    mem: &mut impl UserMem,
) -> Result<(), MarshalError> {
    match nr {
        INFO => {
            let answer = wire.get(INFO_BYTES..).ok_or(MarshalError::Invalid)?;
            mem.write(u64_at(arg, 0)?, answer)
        }
        CS => {
            let out = wire.get(..8).ok_or(MarshalError::Invalid)?;
            arg.get_mut(..8)
                .ok_or(MarshalError::Invalid)?
                .copy_from_slice(out);
            Ok(())
        }
        GEM_OP if wire.len() == GEM_OP_BYTES + CREATE_INFO_BYTES => {
            let answer = wire.get(GEM_OP_BYTES..).ok_or(MarshalError::Invalid)?;
            mem.write(u64_at(arg, 8)?, answer)
        }
        _ => {
            for (a, w) in arg.iter_mut().zip(wire) {
                *a = *w;
            }
            Ok(())
        }
    }
}
