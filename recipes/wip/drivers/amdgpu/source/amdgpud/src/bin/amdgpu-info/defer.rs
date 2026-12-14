//! M5c2b1 checks: fence waits are parked, not blocking amdgpud. A job
//! waits (WAIT_REG_MEM) for a flag word the CPU writes later. Meanwhile
//! a WAIT_CS from another thread is parked, a second fd is answered,
//! WAIT_CS with no time left answers busy at once and with 50 ms answers
//! busy after the timer fires; writing the flag ends the job and its
//! end-of-pipe interrupt answers the parked WAIT_CS.
use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use amdgpu_logic::uapi::abi::*;

use super::gem::{close, create, map_offset, Map, DOMAIN_GTT};
use super::submit::{bo_chunk, ctx, gem_va, ib_chunk, pad, submit, wait, write_data};
use super::{info, Out, NODE};

const IB_VA: u64 = 0x50_0000;
const FLAG_VA: u64 = 0x60_0000;
const BO: u64 = 4096;
const DONE: u32 = 0xD0_4E00;

/// Writes the flag that releases the job, also when the checks panic
/// (the ring would wait on it for ever: SI's WAIT_REG_MEM has no timeout
/// and amdgpud no ring reset). A run killed while the job waits leaves
/// the ring stuck until the next boot; the window is about 200 ms.
struct Release<'a>(&'a Map);

impl Release<'_> {
    fn now(&self) {
        self.0.write(0, 1);
    }
}

impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.now();
    }
}

/// WAIT_REG_MEM until the dword at `va` equals `value` (memory, ME).
fn wait_mem(va: u64, value: u32) -> Vec<u32> {
    vec![
        (3 << 30) | (5 << 16) | (0x3C << 8),
        (1 << 4) | 3,
        va as u32,
        (va >> 32) as u32,
        value,
        0xFFFF_FFFF,
        4,
    ]
}

/// The parked-wait checks, on `fd` and a second fd of the node.
pub(super) fn run(out: &mut Out, fd: &File) {
    let Ok(other) = File::open(NODE) else {
        out.check(false, "defer: a second fd");
        return;
    };
    let ctx_id = match ctx(fd, 1, 0) {
        Ok(id) => id,
        Err(e) => return out.check(false, &format!("defer: CTX ALLOC (errno {e})")),
    };
    let (Ok(ib), Ok(flag)) = (create(fd, BO, DOMAIN_GTT, 0), create(fd, BO, DOMAIN_GTT, 0)) else {
        return out.check(false, "defer: GEM_CREATE");
    };
    let map = |h| {
        map_offset(fd, h)
            .ok()
            .and_then(|o| Map::new(fd, o, BO as usize))
    };
    let (Some(ib_map), Some(flag_map)) = (map(ib), map(flag)) else {
        return out.check(false, "defer: mmap");
    };
    let mapped = gem_va(fd, 1, ib, IB_VA, 0, BO).and_then(|()| gem_va(fd, 1, flag, FLAG_VA, 0, BO));
    if mapped.is_err() {
        return out.check(false, &format!("defer: GEM_VA ({mapped:?})"));
    }
    flag_map.write(0, 0);
    flag_map.write(1, 0);
    let mut words = wait_mem(FLAG_VA, 1);
    words.extend(write_data(FLAG_VA + 4, &[DONE]));
    let words = pad(words);
    for (i, &w) in words.iter().enumerate() {
        ib_map.write(i, w);
    }
    let chunks = [
        ib_chunk(IB_VA, words.len(), AMDGPU_HW_IP_GFX),
        bo_chunk(&[ib, flag]),
    ];
    let handle = match submit(fd, ctx_id, &chunks) {
        Ok(h) => h,
        Err(e) => return out.check(false, &format!("defer: CS (errno {e})")),
    };
    let release = Release(&flag_map);
    let started = AtomicBool::new(false);
    let finished = AtomicBool::new(false);
    let (parked, released) = std::thread::scope(|s| {
        let waiter = s.spawn(|| {
            started.store(true, Ordering::SeqCst);
            let r = wait(fd, ctx_id, handle, 5000);
            finished.store(true, Ordering::SeqCst);
            (r, Instant::now())
        });
        while !started.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        // Time for its WAIT_CS to reach amdgpud and be parked.
        std::thread::sleep(Duration::from_millis(100));
        let t = Instant::now();
        let answered = info(&other, AMDGPU_INFO_ACCEL_WORKING, [0; 4], 4).is_ok();
        out.check(
            answered && !finished.load(Ordering::SeqCst),
            &format!(
                "defer: a second fd is answered in {} us while a WAIT_CS is parked",
                t.elapsed().as_micros()
            ),
        );
        let t = Instant::now();
        let poll = wait(fd, ctx_id, handle, 0);
        out.check(
            poll == Ok(false) && t.elapsed() < Duration::from_millis(20),
            &format!(
                "defer: WAIT_CS with no time left is busy at once ({poll:?}, {} us)",
                t.elapsed().as_micros()
            ),
        );
        let t = Instant::now();
        let timed = wait(fd, ctx_id, handle, 50);
        let took = t.elapsed();
        out.check(
            timed == Ok(false)
                && took >= Duration::from_millis(45)
                && took < Duration::from_millis(500),
            &format!(
                "defer: WAIT_CS of 50 ms is busy after {} ms ({timed:?})",
                took.as_millis()
            ),
        );
        let parked = !finished.load(Ordering::SeqCst);
        let t = Instant::now();
        release.now();
        let (r, at) = waiter.join().unwrap_or((Err(0), Instant::now()));
        (parked && r == Ok(true), at.saturating_duration_since(t))
    });
    drop(release);
    // Without the end-of-pipe interrupt's wake it would answer busy at 5 s.
    out.check(
        parked && released < Duration::from_millis(100),
        &format!(
            "defer: the parked WAIT_CS answers done {} us after the flag is written",
            released.as_micros()
        ),
    );
    out.check(
        flag_map.read(1) == DONE,
        &format!("defer: the job ran past its wait ({:#x})", flag_map.read(1)),
    );
    let _ = gem_va(fd, 2, ib, IB_VA, 0, BO);
    let _ = gem_va(fd, 2, flag, FLAG_VA, 0, BO);
    let _ = ctx(fd, 2, ctx_id);
    drop((ib_map, flag_map));
    close(fd, ib);
    close(fd, flag);
}
