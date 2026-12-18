//! DRM_AMDGPU_CTX: the 16-byte `union drm_amdgpu_ctx` (in: op, flags,
//! ctx_id u32, priority i32; out: alloc.ctx_id, or state.flags u64 +
//! hangs + reset_status) and `amdgpu_ctx_ioctl`; and the per-context job
//! handles of `amdgpu_ctx_add_fence` / `amdgpu_ctx_get_fence`.
#![allow(clippy::indexing_slicing)]

use amdgpu_logic::uapi::ctx::{
    ctx_ioctl, decode_ctx, encode_ctx_out, op, CtxError, CtxIn, CtxOut, CtxTable, FenceWindow,
    CTX_BYTES, SCHED_JOBS,
};
use amdgpu_logic::uapi::errno;

fn req(o: u32, flags: u32, ctx_id: u32, priority: i32) -> CtxIn {
    CtxIn {
        op: o,
        flags,
        ctx_id,
        priority,
    }
}

#[test]
fn wire() {
    assert_eq!(CTX_BYTES, 16);
    let mut p = [0u8; 16];
    p[0..4].copy_from_slice(&op::ALLOC.to_le_bytes());
    p[8..12].copy_from_slice(&7u32.to_le_bytes());
    p[12..16].copy_from_slice(&(-512i32).to_le_bytes());
    assert_eq!(decode_ctx(&p), Ok(req(op::ALLOC, 0, 7, -512)));
    encode_ctx_out(&mut p, &CtxOut::Alloc { ctx_id: 3 }).unwrap();
    assert_eq!(&p[0..4], &3u32.to_le_bytes());
    assert!(p[4..].iter().all(|&b| b == 0));
    p.fill(0xAA);
    encode_ctx_out(
        &mut p,
        &CtxOut::State {
            flags: 1,
            hangs: 2,
            reset_status: 3,
        },
    )
    .unwrap();
    assert_eq!(&p[0..8], &1u64.to_le_bytes());
    assert_eq!(&p[8..12], &2u32.to_le_bytes());
    assert_eq!(&p[12..16], &3u32.to_le_bytes());
    assert!(decode_ctx(&p[..8]).is_err());
}

#[test]
fn alloc_free_query() {
    let mut t = CtxTable::new();
    assert_eq!(
        ctx_ioctl(&mut t, &req(op::ALLOC, 0, 0, 0)),
        Ok(CtxOut::Alloc { ctx_id: 1 })
    );
    assert_eq!(
        ctx_ioctl(&mut t, &req(op::ALLOC, 0, 0, 0)),
        Ok(CtxOut::Alloc { ctx_id: 2 })
    );
    assert!(t.get(1).is_some());
    let none = CtxOut::State {
        flags: 0,
        hangs: 0,
        reset_status: 0,
    };
    assert_eq!(ctx_ioctl(&mut t, &req(op::QUERY_STATE, 0, 2, 0)), Ok(none));
    assert_eq!(ctx_ioctl(&mut t, &req(op::QUERY_STATE2, 0, 2, 0)), Ok(none));
    assert_eq!(ctx_ioctl(&mut t, &req(op::FREE, 0, 1, 0)), Ok(CtxOut::None));
    assert_eq!(
        ctx_ioctl(&mut t, &req(op::FREE, 0, 1, 0)),
        Err(CtxError::Invalid)
    );
    assert_eq!(
        ctx_ioctl(&mut t, &req(op::QUERY_STATE, 0, 1, 0)),
        Err(CtxError::Invalid)
    );
    // idr hands out the lowest free id again.
    assert_eq!(
        ctx_ioctl(&mut t, &req(op::ALLOC, 0, 0, 0)),
        Ok(CtxOut::Alloc { ctx_id: 1 })
    );
}

#[test]
fn flags_must_be_zero_and_ops_known() {
    let mut t = CtxTable::new();
    for o in [
        op::ALLOC,
        op::FREE,
        op::QUERY_STATE,
        op::QUERY_STATE2,
        op::GET_STABLE_PSTATE,
    ] {
        assert_eq!(
            ctx_ioctl(&mut t, &req(o, 1, 1, 0)),
            Err(CtxError::Invalid),
            "op {o}"
        );
    }
    for o in [0, 7, 100] {
        assert_eq!(ctx_ioctl(&mut t, &req(o, 0, 1, 0)), Err(CtxError::Invalid));
    }
}

#[test]
fn priorities() {
    let mut t = CtxTable::new();
    // NORMAL and below are allowed; garbage counts as NORMAL.
    for p in [-2048, -1023, -512, 0, 1, 77, -5] {
        assert!(ctx_ioctl(&mut t, &req(op::ALLOC, 0, 0, p)).is_ok(), "{p}");
    }
    // Above NORMAL needs CAP_SYS_NICE or DRM master, which clients lack.
    for p in [512, 1023] {
        let r = ctx_ioctl(&mut t, &req(op::ALLOC, 0, 0, p));
        assert_eq!(r, Err(CtxError::Access), "{p}");
    }
    assert_eq!(CtxError::Access.errno(), errno::EACCES);
    assert_eq!(CtxError::Invalid.errno(), errno::EINVAL);
}

#[test]
fn stable_pstate() {
    let mut t = CtxTable::new();
    ctx_ioctl(&mut t, &req(op::ALLOC, 0, 0, 0)).unwrap();
    assert_eq!(
        ctx_ioctl(&mut t, &req(op::GET_STABLE_PSTATE, 0, 1, 0)),
        Ok(CtxOut::Pstate { flags: 0 })
    );
    assert_eq!(
        ctx_ioctl(&mut t, &req(op::GET_STABLE_PSTATE, 0, 9, 0)),
        Err(CtxError::Invalid)
    );
    // No DPM on this driver: setting a stable pstate is refused.
    assert_eq!(
        ctx_ioctl(&mut t, &req(op::SET_STABLE_PSTATE, 1, 1, 0)),
        Err(CtxError::Invalid)
    );
}

#[test]
fn context_limit() {
    let mut t = CtxTable::new();
    for _ in 1..4096 {
        ctx_ioctl(&mut t, &req(op::ALLOC, 0, 0, 0)).unwrap();
    }
    // idr_alloc(.., 1, AMDGPU_VM_MAX_NUM_CTX): ids 1..4095.
    assert_eq!(
        ctx_ioctl(&mut t, &req(op::ALLOC, 0, 0, 0)),
        Err(CtxError::NoSpace)
    );
    assert_eq!(CtxError::NoSpace.errno(), errno::ENOSPC);
}

#[test]
fn fence_window_handles() {
    let mut w = FenceWindow::new();
    assert_eq!(w.lookup(1), Err(CtxError::Invalid)); // not issued yet
    assert_eq!(w.lookup(0), Ok(None)); // never a job: signaled
    assert_eq!(w.push(100), 1);
    assert_eq!(w.push(101), 2);
    assert_eq!(w.lookup(1), Ok(Some(100)));
    assert_eq!(w.lookup(2), Ok(Some(101)));
    assert_eq!(w.lookup(u64::MAX), Ok(Some(101))); // ~0: the latest
    assert_eq!(w.lookup(3), Err(CtxError::Invalid));
}

#[test]
fn fence_window_forgets_old_jobs() {
    let mut w = FenceWindow::new();
    for i in 0..(SCHED_JOBS as u32 + 5) {
        w.push(1000 + i);
    }
    // seq + amdgpu_sched_jobs < sequence: gone, i.e. signaled.
    assert_eq!(w.lookup(5), Ok(None));
    assert_eq!(w.lookup(6), Ok(Some(1005)));
    assert_eq!(
        w.lookup(SCHED_JOBS + 5),
        Ok(Some(1000 + SCHED_JOBS as u32 + 4))
    );
}

#[test]
fn fence_window_latest_of_none() {
    let w = FenceWindow::new();
    assert_eq!(w.lookup(u64::MAX), Ok(None));
}

#[test]
fn next_handle_is_what_push_returns() {
    let mut w = FenceWindow::new();
    assert_eq!(w.next_handle(), 1);
    let h = w.push(40);
    assert_eq!(h, 1);
    assert_eq!(w.next_handle(), 2);
    assert_eq!(w.push(41), 2);
}
