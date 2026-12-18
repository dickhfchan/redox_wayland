//! M5b2 checks: a context, three BOs mapped into the client's VM with
//! GEM_VA, an IB of WRITE_DATA packets submitted with CS that writes a
//! GTT and a VRAM BO through the VM, WAIT_CS, the results read through
//! mmap; then a job writing an unmapped address (the job still
//! completes, INFO GPUVM_FAULT names the page, and a further job runs);
//! then the refusals, and the teardown.
use std::fs::File;
use std::time::{Duration, Instant};

use amdgpu_logic::uapi::abi::*;

use super::gem::{create, map_offset, nr, Map, CPU_ACCESS_REQUIRED, DOMAIN_GTT, DOMAIN_VRAM};
use super::{call, info, u32_at, u64_at, Out};

const IB_VA: u64 = 0x10_0000;
const GTT_VA: u64 = 0x20_0000;
const VRAM_VA: u64 = 0x30_0000;
/// Nothing is mapped here.
const HOLE_VA: u64 = 0x80_0000;
const BO: u64 = 4096;
const WORDS: usize = 16;
const ENOENT: usize = 2;
const EINVAL: usize = 22;

const READABLE: u32 = 1 << 1;
const WRITEABLE: u32 = 1 << 2;
const EXECUTABLE: u32 = 1 << 3;
const OP_MAP: u32 = 1;
const OP_UNMAP: u32 = 2;
const CHUNK_IB: u32 = 1;
const CHUNK_SYNCOBJ_IN: u32 = 4;
const CHUNK_SYNCOBJ_TIMELINE_WAIT: u32 = 8;
const CHUNK_BO_HANDLES: u32 = 6;

/// PACKET3(WRITE_DATA, n): DST_SEL(1) memory (GRBM; SI has no DST_SEL 5,
/// as Mesa's si_cp_dma.c and radeon's si.c show), WR_CONFIRM, ME engine.
pub(super) fn write_data(va: u64, data: &[u32]) -> Vec<u32> {
    let mut d = vec![
        (3 << 30) | (((data.len() as u32 + 2) & 0x3FFF) << 16) | (0x37 << 8),
        (1 << 8) | (1 << 20),
        va as u32,
        (va >> 32) as u32,
    ];
    d.extend(data);
    d
}

/// Pad an IB to 8 dwords (HW_IP_INFO: 32-byte size alignment).
pub(super) fn pad(mut d: Vec<u32>) -> Vec<u32> {
    while !d.len().is_multiple_of(8) {
        d.push(0x8000_0000);
    }
    d
}

pub(super) fn ctx(fd: &File, op: u32, id: u32) -> Result<u32, usize> {
    let mut p = [0u8; 16];
    p[0..4].copy_from_slice(&op.to_le_bytes());
    p[8..12].copy_from_slice(&id.to_le_bytes());
    call(fd, nr(DRM_AMDGPU_CTX), &mut p)?;
    Ok(u32_at(&p, 0))
}

pub(super) fn gem_va(
    fd: &File,
    op: u32,
    handle: u32,
    va: u64,
    offset: u64,
    size: u64,
) -> Result<(), usize> {
    let mut p = [0u8; 40];
    p[0..4].copy_from_slice(&handle.to_le_bytes());
    p[8..12].copy_from_slice(&op.to_le_bytes());
    p[12..16].copy_from_slice(&(READABLE | WRITEABLE | EXECUTABLE).to_le_bytes());
    p[16..24].copy_from_slice(&va.to_le_bytes());
    p[24..32].copy_from_slice(&offset.to_le_bytes());
    p[32..40].copy_from_slice(&size.to_le_bytes());
    call(fd, nr(DRM_AMDGPU_GEM_VA), &mut p).map(|_| ())
}

/// A flattened CS: `drm_amdgpu_cs_in`, then (id, length_dw, data) chunks.
fn cs_payload(ctx_id: u32, chunks: &[(u32, Vec<u32>)]) -> Vec<u8> {
    let mut p = vec![0u8; 24];
    p[0..4].copy_from_slice(&ctx_id.to_le_bytes());
    p[8..12].copy_from_slice(&(chunks.len() as u32).to_le_bytes());
    for (id, data) in chunks {
        p.extend(id.to_le_bytes());
        p.extend((data.len() as u32).to_le_bytes());
        for d in data {
            p.extend(d.to_le_bytes());
        }
    }
    p
}

pub(super) fn ib_chunk(va: u64, dwords: usize, ip: u32) -> (u32, Vec<u32>) {
    let data = vec![
        0,
        0,
        va as u32,
        (va >> 32) as u32,
        dwords as u32 * 4,
        ip,
        0,
        0,
    ];
    (CHUNK_IB, data)
}

pub(super) fn bo_chunk(handles: &[u32]) -> (u32, Vec<u32>) {
    let mut d = vec![0, 0, handles.len() as u32, 8, 0, 0];
    for &h in handles {
        d.extend([h, 0]);
    }
    (CHUNK_BO_HANDLES, d)
}

pub(super) fn submit(fd: &File, ctx_id: u32, chunks: &[(u32, Vec<u32>)]) -> Result<u64, usize> {
    let mut p = cs_payload(ctx_id, chunks);
    call(fd, nr(DRM_AMDGPU_CS), &mut p)?;
    Ok(u64_at(&p, 0))
}

/// WAIT_CS with `ms` from now; Ok(true) when the job is done.
pub(super) fn wait(fd: &File, ctx_id: u32, handle: u64, ms: u64) -> Result<bool, usize> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid timespec to write.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    let now = ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64;
    let mut p = [0u8; 32];
    p[0..8].copy_from_slice(&handle.to_le_bytes());
    p[8..16].copy_from_slice(&(now + ms * 1_000_000).to_le_bytes());
    p[28..32].copy_from_slice(&ctx_id.to_le_bytes());
    call(fd, nr(DRM_AMDGPU_WAIT_CS), &mut p)?;
    Ok(u64_at(&p, 0) == 0)
}

fn pattern(seed: u32, i: usize) -> u32 {
    seed ^ (i as u32).wrapping_mul(0x0101_0101)
}

/// What every job of the test shares.
struct Session<'a> {
    fd: &'a File,
    ctx_id: u32,
    ib_map: &'a Map,
    bos: [u32; 3],
}

/// Submit `ib` (written at byte `at` of the IB BO) and wait for it.
fn run_ib(out: &mut Out, s: &Session<'_>, at: usize, ib: &[u32], what: &str) -> bool {
    let (fd, ctx_id, ib_map, bos) = (s.fd, s.ctx_id, s.ib_map, &s.bos);
    for (i, &d) in ib.iter().enumerate() {
        ib_map.write(at / 4 + i, d);
    }
    let start = Instant::now();
    let chunks = [
        ib_chunk(IB_VA + at as u64, ib.len(), AMDGPU_HW_IP_GFX),
        bo_chunk(bos),
    ];
    let handle = match submit(fd, ctx_id, &chunks) {
        Ok(h) => h,
        Err(e) => {
            out.check(false, &format!("{what}: CS (errno {e})"));
            return false;
        }
    };
    let done = wait(fd, ctx_id, handle, 2000);
    let took = start.elapsed();
    out.check(
        done == Ok(true),
        &format!(
            "{what}: job {handle} done ({done:?}) in {} us",
            took.as_micros()
        ),
    );
    done == Ok(true)
}

fn check_words(out: &mut Out, map: &Map, seed: u32, what: &str) {
    let bad: Vec<(usize, u32)> = (0..WORDS)
        .map(|i| (i, map.read(i)))
        .filter(|&(i, v)| v != pattern(seed, i))
        .collect();
    out.check(
        bad.is_empty(),
        &format!(
            "{what}: {} of {WORDS} words as the IB wrote (first wrong {:x?})",
            WORDS - bad.len(),
            bad.first()
        ),
    );
}

fn gpuvm_fault(fd: &File) -> Option<(u64, u32)> {
    let b = info(fd, AMDGPU_INFO_GPUVM_FAULT, [0; 4], 16).ok()?;
    Some((u64_at(&b, 0), u32_at(&b, 8)))
}

struct Bos {
    ib: u32,
    gtt: u32,
    vram: u32,
}

fn make_bos(out: &mut Out, fd: &File) -> Option<(Bos, Map, Map, Map)> {
    let ib = create(fd, BO, DOMAIN_GTT, 0);
    let gtt = create(fd, BO, DOMAIN_GTT, 0);
    let vram = create(fd, BO, DOMAIN_VRAM, CPU_ACCESS_REQUIRED);
    let (Ok(ib), Ok(gtt), Ok(vram)) = (ib, gtt, vram) else {
        out.check(
            false,
            &format!("submit: GEM_CREATE ({ib:?}, {gtt:?}, {vram:?})"),
        );
        return None;
    };
    let map = |h| {
        map_offset(fd, h)
            .ok()
            .and_then(|o| Map::new(fd, o, BO as usize))
    };
    let (Some(mi), Some(mg), Some(mv)) = (map(ib), map(gtt), map(vram)) else {
        out.check(false, "submit: mmap of the BOs");
        return None;
    };
    Some((Bos { ib, gtt, vram }, mi, mg, mv))
}

/// GEM_VA, CTX, CS and WAIT_CS checks.
pub fn run(out: &mut Out, fd: &File) {
    let ctx_id = match ctx(fd, 1, 0) {
        Ok(id) => id,
        Err(e) => {
            out.check(false, &format!("CTX ALLOC (errno {e})"));
            return;
        }
    };
    out.check(ctx_id != 0, &format!("CTX ALLOC gave context {ctx_id}"));
    let Some((bos, ib_map, gtt_map, vram_map)) = make_bos(out, fd) else {
        return;
    };
    let maps = [
        (bos.ib, IB_VA, "IB"),
        (bos.gtt, GTT_VA, "GTT"),
        (bos.vram, VRAM_VA, "VRAM"),
    ];
    for (h, va, name) in maps {
        let r = gem_va(fd, OP_MAP, h, va, 0, BO);
        out.check(
            r.is_ok(),
            &format!("GEM_VA maps the {name} BO at {va:#x} ({r:?})"),
        );
    }
    let all = [bos.ib, bos.gtt, bos.vram];
    let sess = Session {
        fd,
        ctx_id,
        ib_map: &ib_map,
        bos: all,
    };

    // 1. One IB writes both BOs through the VM.
    let mut ib = write_data(
        GTT_VA,
        &(0..WORDS)
            .map(|i| pattern(0x1111_0000, i))
            .collect::<Vec<_>>(),
    );
    ib.extend(write_data(
        VRAM_VA,
        &(0..WORDS)
            .map(|i| pattern(0x2222_0000, i))
            .collect::<Vec<_>>(),
    ));
    if run_ib(out, &sess, 0, &pad(ib), "write job") {
        check_words(out, &gtt_map, 0x1111_0000, "GTT BO");
        check_words(out, &vram_map, 0x2222_0000, "VRAM BO");
    }

    // 2. A write to an unmapped page: reported, not fatal.
    let before = gpuvm_fault(fd);
    out.say(&format!("GPUVM_FAULT before: {before:x?}"));
    let ib = pad(write_data(HOLE_VA, &[0xBAD0_0001; 4]));
    run_ib(out, &sess, 0x400, &ib, "faulting job");
    std::thread::sleep(Duration::from_millis(10));
    let after = gpuvm_fault(fd);
    out.check(
        after.is_some_and(|(addr, status)| addr == HOLE_VA && status != 0),
        &format!("GPUVM_FAULT names the unmapped page {HOLE_VA:#x} ({after:x?})"),
    );

    // 3. The GPU still runs jobs after the fault.
    let ib = pad(write_data(
        GTT_VA,
        &(0..WORDS)
            .map(|i| pattern(0x3333_0000, i))
            .collect::<Vec<_>>(),
    ));
    if run_ib(out, &sess, 0x800, &ib, "job after the fault") {
        check_words(out, &gtt_map, 0x3333_0000, "GTT BO after the fault");
    }

    refusals(out, fd, ctx_id, &bos);

    for (h, va, name) in maps {
        let r = gem_va(fd, OP_UNMAP, h, va, 0, BO);
        out.check(r.is_ok(), &format!("GEM_VA unmaps the {name} BO ({r:?})"));
    }
    out.check(ctx(fd, 2, ctx_id).is_ok(), "CTX FREE");
    out.check(
        ctx(fd, 2, ctx_id) == Err(EINVAL),
        "CTX FREE twice is EINVAL",
    );
    drop((ib_map, gtt_map, vram_map));
    for h in all {
        super::gem::close(fd, h);
    }
}

fn refusals(out: &mut Out, fd: &File, ctx_id: u32, bos: &Bos) {
    let low = gem_va(fd, OP_MAP, bos.gtt, 0x1000, 0, BO);
    out.check(
        low == Err(EINVAL),
        &format!("GEM_VA below 64 KiB is EINVAL ({low:?})"),
    );
    let overlap = gem_va(fd, OP_MAP, bos.gtt, GTT_VA, 0, BO);
    out.check(
        overlap == Err(EINVAL),
        &format!("GEM_VA over a mapping is EINVAL ({overlap:?})"),
    );
    let past = gem_va(fd, OP_MAP, bos.gtt, 0x40_0000, 0, 2 * BO);
    out.check(
        past == Err(EINVAL),
        &format!("GEM_VA past the BO's end is EINVAL ({past:?})"),
    );
    let none = gem_va(fd, OP_UNMAP, bos.gtt, 0x50_0000, 0, BO);
    out.check(
        none == Err(ENOENT),
        &format!("GEM_VA UNMAP where nothing is is ENOENT ({none:?})"),
    );
    let ib = [ib_chunk(IB_VA, 8, AMDGPU_HW_IP_GFX)];
    let r = submit(fd, ctx_id + 100, &ib);
    out.check(
        r == Err(EINVAL),
        &format!("CS on an unknown context is EINVAL ({r:?})"),
    );
    let r = submit(fd, ctx_id, &[]);
    out.check(
        r == Err(EINVAL),
        &format!("CS without chunks is EINVAL ({r:?})"),
    );
    let r = submit(fd, ctx_id, &[ib_chunk(IB_VA, 8, AMDGPU_HW_IP_DMA)]);
    out.check(
        r == Err(EINVAL),
        &format!("CS on the DMA ring is EINVAL for now ({r:?})"),
    );
    // Syncobjs (M5c2b2): an unknown one is ENOENT, as Linux's
    // drm_syncobj_find_fence; timeline points wait for M5c2b4.
    let r = submit(fd, ctx_id, &[ib[0].clone(), (CHUNK_SYNCOBJ_IN, vec![0; 4])]);
    out.check(
        r == Err(ENOENT),
        &format!("CS waiting for an unknown syncobj is ENOENT ({r:?})"),
    );
    let r = submit(
        fd,
        ctx_id,
        &[ib[0].clone(), (CHUNK_SYNCOBJ_TIMELINE_WAIT, vec![0; 4])],
    );
    out.check(
        r == Err(EINVAL),
        &format!("CS with timeline syncobjs is EINVAL until M5c2b4 ({r:?})"),
    );
    let r = wait(fd, ctx_id, 1 << 40, 10);
    out.check(
        r == Err(EINVAL),
        &format!("WAIT_CS on a future handle is EINVAL ({r:?})"),
    );
}
