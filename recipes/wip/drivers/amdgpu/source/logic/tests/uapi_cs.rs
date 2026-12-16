//! DRM_AMDGPU_CS in the Redox flattened format, and DRM_AMDGPU_WAIT_CS.
//! CS: the 24-byte `drm_amdgpu_cs_in` (ctx_id, bo_list_handle,
//! num_chunks, flags u32; chunks u64, ignored), then per chunk
//! `chunk_id` u32, `length_dw` u32 and the data inline; BO_HANDLES data is
//! `drm_amdgpu_bo_list_in` (24 bytes) followed by the entries. Checks as
//! `amdgpu_cs_pass1` / `amdgpu_cs_p1_ib`. WAIT_CS: 32-byte union (in:
//! handle u64, timeout u64, ip_type, ip_instance, ring, ctx_id u32; out:
//! status u64).
#![allow(clippy::indexing_slicing)]

use amdgpu_logic::uapi::cs::{
    check_user_fence, chunk, decode_cs, encode_cs_out, CsError, Dep, IbChunk, UserFence,
    CS_IN_BYTES, IB_FLAG_CE, IB_FLAG_PREAMBLE,
};
use amdgpu_logic::uapi::errno;
use amdgpu_logic::uapi::wait_cs::{
    decode_wait_cs, encode_wait_cs_out, remaining_ns, WaitCsIn, WAIT_CS_BYTES,
};

struct Cs {
    bytes: Vec<u8>,
    chunks: u32,
}

impl Cs {
    fn new(ctx: u32, bo_list: u32) -> Self {
        let mut bytes = vec![0u8; 24];
        bytes[0..4].copy_from_slice(&ctx.to_le_bytes());
        bytes[4..8].copy_from_slice(&bo_list.to_le_bytes());
        bytes[16..24].copy_from_slice(&0xDEAD_BEEFu64.to_le_bytes()); // pointer: ignored
        Self { bytes, chunks: 0 }
    }

    fn chunk(mut self, id: u32, data: &[u32]) -> Self {
        self.bytes.extend(id.to_le_bytes());
        self.bytes.extend((data.len() as u32).to_le_bytes());
        for d in data {
            self.bytes.extend(d.to_le_bytes());
        }
        self.chunks += 1;
        self
    }

    fn ib(self, va: u64, bytes: u32, ip: u32, ring: u32, flags: u32) -> Self {
        let d = [0, flags, va as u32, (va >> 32) as u32, bytes, ip, 0, ring];
        self.chunk(chunk::IB, &d)
    }

    fn done(mut self) -> Vec<u8> {
        self.bytes[8..12].copy_from_slice(&self.chunks.to_le_bytes());
        self.bytes
    }
}

fn bo_handles(handles: &[u32]) -> Vec<u32> {
    let mut d = vec![0, 0, handles.len() as u32, 8, 0, 0];
    for &h in handles {
        d.extend([h, 0]);
    }
    d
}

#[test]
fn one_ib_and_bo_handles() {
    assert_eq!(CS_IN_BYTES, 24);
    let p = Cs::new(1, 0)
        .ib(0x10_0000, 64, 0, 0, 0)
        .chunk(chunk::BO_HANDLES, &bo_handles(&[3, 4]))
        .done();
    let cs = decode_cs(&p).unwrap();
    assert_eq!(cs.ctx_id, 1);
    assert_eq!(
        cs.ibs,
        vec![IbChunk {
            flags: 0,
            va_start: 0x10_0000,
            ib_bytes: 64,
        }]
    );
    assert_eq!(cs.bo_handles, vec![3, 4]);
    assert!(cs.deps.is_empty());
}

#[test]
fn ce_and_preamble_flags_are_kept() {
    let p = Cs::new(1, 0)
        .ib(0x10_0000, 16, 0, 0, IB_FLAG_CE | IB_FLAG_PREAMBLE)
        .ib(0x20_0000, 16, 0, 0, 0)
        .done();
    let cs = decode_cs(&p).unwrap();
    assert_eq!(cs.ibs.len(), 2);
    assert_eq!(cs.ibs[0].flags, IB_FLAG_CE | IB_FLAG_PREAMBLE);
}

#[test]
fn dependencies() {
    let dep = [0u32, 0, 0, 2, 5, 0]; // gfx, instance 0, ring 0, ctx 2, handle 5
    let p = Cs::new(1, 0)
        .ib(0x10_0000, 16, 0, 0, 0)
        .chunk(chunk::DEPENDENCIES, &[dep, dep].concat())
        .done();
    let cs = decode_cs(&p).unwrap();
    assert_eq!(
        cs.deps,
        vec![
            Dep {
                ip_type: 0,
                ip_instance: 0,
                ring: 0,
                ctx_id: 2,
                handle: 5
            };
            2
        ]
    );
}

#[test]
fn shadow_is_ignored() {
    let p = Cs::new(1, 0)
        .ib(0x10_0000, 16, 0, 0, 0)
        .chunk(chunk::CP_GFX_SHADOW, &[0; 8])
        .done();
    assert!(decode_cs(&p).is_ok());
}

#[test]
fn refusals() {
    let inv = Err(CsError::Invalid);
    // No chunks; no IB.
    assert_eq!(decode_cs(&Cs::new(1, 0).done()), inv);
    assert_eq!(
        decode_cs(
            &Cs::new(1, 0)
                .chunk(chunk::BO_HANDLES, &bo_handles(&[1]))
                .done()
        ),
        inv
    );
    // Short IB and BO_HANDLES chunks.
    assert_eq!(
        decode_cs(&Cs::new(1, 0).chunk(chunk::IB, &[0; 7]).done()),
        inv
    );
    let short_bo = Cs::new(1, 0)
        .ib(0x10_0000, 16, 0, 0, 0)
        .chunk(chunk::BO_HANDLES, &[0; 5]);
    assert_eq!(decode_cs(&short_bo.done()), inv);
    // Unknown chunk.
    let unk = Cs::new(1, 0).ib(0x10_0000, 16, 0, 0, 0).chunk(0x77, &[]);
    assert_eq!(decode_cs(&unk.done()), inv);
    // Rings: DMA and compute are not taking jobs; ring 1; instance 1.
    for (ip, ring) in [(2, 0), (1, 0), (0, 1), (10, 0)] {
        let p = Cs::new(1, 0).ib(0x10_0000, 16, ip, ring, 0).done();
        assert_eq!(decode_cs(&p), inv, "ip {ip} ring {ring}");
    }
    let mut inst = Cs::new(1, 0).ib(0x10_0000, 16, 0, 0, 0).done();
    inst[24 + 8 + 24..24 + 8 + 28].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(decode_cs(&inst), inv);
    // Two BO lists.
    let two = Cs::new(1, 7)
        .ib(0x10_0000, 16, 0, 0, 0)
        .chunk(chunk::BO_HANDLES, &bo_handles(&[1]));
    assert_eq!(decode_cs(&two.done()), inv);
}

#[test]
fn timeline_chunks_are_refused() {
    for id in [chunk::SYNCOBJ_TIMELINE_WAIT, chunk::SYNCOBJ_TIMELINE_SIGNAL] {
        let p = Cs::new(1, 0)
            .ib(0x10_0000, 16, 0, 0, 0)
            .chunk(id, &[0; 4])
            .done();
        assert_eq!(decode_cs(&p), Err(CsError::Unsupported(id)), "chunk {id}");
    }
    assert_eq!(CsError::Unsupported(8).errno(), errno::EINVAL);
}

#[test]
fn syncobj_chunks_list_their_handles() {
    // drm_amdgpu_cs_chunk_sem: one u32 handle each (amdgpu_cs_p2_syncobj_in/out).
    let p = Cs::new(1, 0)
        .chunk(chunk::SYNCOBJ_IN, &[3, 4])
        .ib(0x10_0000, 16, 0, 0, 0)
        .chunk(chunk::SYNCOBJ_OUT, &[9])
        .chunk(chunk::SYNCOBJ_IN, &[5])
        .done();
    let req = decode_cs(&p).unwrap();
    assert_eq!(req.syncobj_in, vec![3, 4, 5]);
    assert_eq!(req.syncobj_out, vec![9]);
    // Empty chunks are allowed and add nothing.
    let p = Cs::new(1, 0)
        .ib(0x10_0000, 16, 0, 0, 0)
        .chunk(chunk::SYNCOBJ_OUT, &[])
        .done();
    let req = decode_cs(&p).unwrap();
    assert!(req.syncobj_in.is_empty() && req.syncobj_out.is_empty());
}

#[test]
fn bo_list_handle_without_bo_lists() {
    // No BO_LIST ioctl: any list handle is unknown (amdgpu_bo_list_get).
    let p = Cs::new(1, 3).ib(0x10_0000, 16, 0, 0, 0).done();
    assert_eq!(decode_cs(&p), Err(CsError::NoEntry));
    assert_eq!(CsError::NoEntry.errno(), errno::ENOENT);
}

#[test]
fn too_many_ibs() {
    let mut c = Cs::new(1, 0);
    for _ in 0..192 {
        c = c.ib(0x10_0000, 16, 0, 0, 0);
    }
    assert!(decode_cs(&c.done()).is_ok());
    let mut c = Cs::new(1, 0);
    for _ in 0..193 {
        c = c.ib(0x10_0000, 16, 0, 0, 0);
    }
    assert_eq!(decode_cs(&c.done()), Err(CsError::Invalid));
}

#[test]
fn malformed_bytes_fault() {
    let good = Cs::new(1, 0).ib(0x10_0000, 16, 0, 0, 0).done();
    let fault = Err(CsError::Fault);
    assert_eq!(decode_cs(&good[..20]), fault);
    assert_eq!(decode_cs(&good[..good.len() - 4]), fault);
    let mut extra = good.clone();
    extra.extend([0; 4]);
    assert_eq!(decode_cs(&extra), fault);
    // num_chunks says two, one follows.
    let mut lie = good.clone();
    lie[8..12].copy_from_slice(&2u32.to_le_bytes());
    assert_eq!(decode_cs(&lie), fault);
    // A length that overflows.
    let mut big = Cs::new(1, 0).chunk(chunk::IB, &[]).done();
    big[24 + 4..24 + 8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(decode_cs(&big), fault);
    // BO entries that do not fill the chunk.
    let mut d = bo_handles(&[1, 2]);
    d[2] = 3;
    let p = Cs::new(1, 0)
        .ib(0x10_0000, 16, 0, 0, 0)
        .chunk(chunk::BO_HANDLES, &d)
        .done();
    assert_eq!(decode_cs(&p), fault);
    assert_eq!(CsError::Fault.errno(), errno::EFAULT);
}

#[test]
fn bo_entry_size() {
    // bo_info_size larger than the entry: the extra bytes are skipped.
    let d = [0, 0, 2, 12, 0, 0, 7, 0, 0xFF, 8, 0, 0xFF];
    let p = Cs::new(1, 0)
        .ib(0x10_0000, 16, 0, 0, 0)
        .chunk(chunk::BO_HANDLES, &d)
        .done();
    assert_eq!(decode_cs(&p).unwrap().bo_handles, vec![7, 8]);
    // Smaller than the handle: refused.
    let d = [0, 0, 1, 0, 0, 0];
    let p = Cs::new(1, 0)
        .ib(0x10_0000, 16, 0, 0, 0)
        .chunk(chunk::BO_HANDLES, &d)
        .done();
    assert_eq!(decode_cs(&p), Err(CsError::Invalid));
}

#[test]
fn cs_out() {
    let mut p = Cs::new(1, 0).ib(0x10_0000, 16, 0, 0, 0).done();
    encode_cs_out(&mut p, 0x1234).unwrap();
    assert_eq!(&p[0..8], &0x1234u64.to_le_bytes());
    assert!(encode_cs_out(&mut [0u8; 4], 1).is_err());
}

#[test]
fn wait_cs_wire() {
    assert_eq!(WAIT_CS_BYTES, 32);
    let mut p = [0u8; 32];
    p[0..8].copy_from_slice(&9u64.to_le_bytes());
    p[8..16].copy_from_slice(&1_000u64.to_le_bytes());
    p[28..32].copy_from_slice(&4u32.to_le_bytes());
    assert_eq!(
        decode_wait_cs(&p),
        Ok(WaitCsIn {
            handle: 9,
            timeout: 1_000,
            ip_type: 0,
            ip_instance: 0,
            ring: 0,
            ctx_id: 4,
        })
    );
    encode_wait_cs_out(&mut p, true).unwrap();
    assert_eq!(&p[0..8], &1u64.to_le_bytes());
    assert!(p[8..].iter().all(|&b| b == 0));
    assert!(decode_wait_cs(&p[..16]).is_err());
}

#[test]
fn amdgpu_gem_timeout() {
    // Negative as i64: forever.
    assert_eq!(remaining_ns(u64::MAX, 5), None);
    assert_eq!(remaining_ns(1 << 63, 5), None);
    assert_eq!(remaining_ns(1_000, 400), Some(600));
    assert_eq!(remaining_ns(1_000, 2_000), Some(0));
    assert_eq!(remaining_ns(0, 2_000), Some(0));
}

#[test]
fn user_fence_chunk() {
    // struct drm_amdgpu_cs_chunk_fence: handle u32, offset u32.
    let p = Cs::new(1, 0)
        .chunk(chunk::FENCE, &[7, 0x40])
        .ib(0x10_0000, 16, 0, 0, 0)
        .done();
    assert_eq!(
        decode_cs(&p).unwrap().user_fence,
        Some(UserFence {
            handle: 7,
            offset: 0x40
        })
    );
    let short = Cs::new(1, 0)
        .chunk(chunk::FENCE, &[7])
        .ib(0x10_0000, 16, 0, 0, 0)
        .done();
    assert_eq!(decode_cs(&short), Err(CsError::Invalid));
    let none = Cs::new(1, 0).ib(0x10_0000, 16, 0, 0, 0).done();
    assert_eq!(decode_cs(&none).unwrap().user_fence, None);
}

#[test]
fn user_fence_bo_rules() {
    // amdgpu_cs_p1_user_fence: a one-page BO, offset <= size - 8.
    assert_eq!(check_user_fence(4096, 0), Ok(()));
    assert_eq!(check_user_fence(4096, 4088), Ok(()));
    assert_eq!(check_user_fence(4096, 4089), Err(CsError::Invalid));
    assert_eq!(check_user_fence(8192, 0), Err(CsError::Invalid));
    assert_eq!(check_user_fence(4096, u32::MAX), Err(CsError::Invalid));
    assert_eq!(check_user_fence(4096, 4), Err(CsError::Invalid));
}
