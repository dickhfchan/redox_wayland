/*
 * Copyright 2009 Jerome Glisse.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */
//! Per-ring fence sequence numbers (M3).
//!
//! The bookkeeping of Linux amdgpu_fence.c (MIT, notice above):
//! `amdgpu_fence_emit` (`++sync_seq`, one slot per in-flight fence out of
//! `num_fences_mask + 1`), `amdgpu_fence_process` (advance `last_seq` to
//! the value the GPU wrote), `amdgpu_fence_wait_polling` (signed 32-bit
//! comparison across the wrap) and `amdgpu_fence_driver_force_completion`.
//! Differences: a read-back value outside `last_seq ..= sync_seq` is
//! rejected instead of trusted, a full ring is an error instead of a wait,
//! and the timeout is counted in caller ticks without progress (the
//! fallback timer / job timeout), not wall-clock time.

/// Largest number of in-flight fences per ring.
pub const MAX_CAPACITY: u32 = 1 << 16;

/// Why the fence tracker refused something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceError {
    /// Capacity is not a power of two in 1..=[`MAX_CAPACITY`].
    BadCapacity,
    /// All fence slots are in flight.
    RingFull,
    /// The GPU-written value is not between the last signalled and the
    /// last emitted sequence number (corrupt or stale writeback).
    InvalidSeq {
        /// The value read back.
        seq: u32,
    },
}

/// Fences that became signalled: `first ..= last` (wrapping), `count` of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signaled {
    /// First newly signalled sequence number.
    pub first: u32,
    /// Last newly signalled sequence number.
    pub last: u32,
    /// How many (0: no progress; then `first`/`last` are meaningless).
    pub count: u32,
}

/// Result of [`FenceRing::tick`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceState {
    /// Nothing in flight.
    Idle,
    /// Fences in flight, no progress for `stalled_ticks` ticks.
    Waiting {
        /// Ticks since the last progress.
        stalled_ticks: u32,
    },
    /// No progress for the timeout: the ring is hung (reset it).
    TimedOut,
}

/// Fence state of one ring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenceRing {
    capacity: u32,
    timeout_ticks: u32,
    sync_seq: u32,
    last_seq: u32,
    stalled: u32,
}

impl FenceRing {
    /// A ring starting at sequence 0 (Linux's initial state).
    pub fn new(capacity: u32, timeout_ticks: u32) -> Result<Self, FenceError> {
        Self::with_start(capacity, timeout_ticks, 0)
    }

    /// A ring whose last emitted and signalled sequence number is `start`
    /// (e.g. after a reset, or to test the wrap).
    pub fn with_start(capacity: u32, timeout_ticks: u32, start: u32) -> Result<Self, FenceError> {
        if !capacity.is_power_of_two() || capacity > MAX_CAPACITY {
            return Err(FenceError::BadCapacity);
        }
        Ok(Self {
            capacity,
            timeout_ticks,
            sync_seq: start,
            last_seq: start,
            stalled: 0,
        })
    }

    /// Fences emitted but not yet signalled.
    pub fn outstanding(&self) -> u32 {
        self.sync_seq.wrapping_sub(self.last_seq)
    }

    /// Last sequence number handed out.
    pub const fn last_emitted(&self) -> u32 {
        self.sync_seq
    }

    /// Last sequence number known to be signalled.
    pub const fn last_signaled(&self) -> u32 {
        self.last_seq
    }

    /// Allocate the next sequence number (to emit in the ring's fence
    /// packet); fails when every slot is in flight.
    pub fn emit(&mut self) -> Result<u32, FenceError> {
        if self.outstanding() >= self.capacity {
            return Err(FenceError::RingFull);
        }
        self.sync_seq = self.sync_seq.wrapping_add(1);
        Ok(self.sync_seq)
    }

    /// Take the value the GPU wrote to the fence address.
    pub fn process(&mut self, hw_seq: u32) -> Result<Signaled, FenceError> {
        let advance = hw_seq.wrapping_sub(self.last_seq);
        if advance > self.outstanding() {
            return Err(FenceError::InvalidSeq { seq: hw_seq });
        }
        Ok(self.advance_to(hw_seq))
    }

    fn advance_to(&mut self, seq: u32) -> Signaled {
        let count = seq.wrapping_sub(self.last_seq);
        let first = self.last_seq.wrapping_add(1);
        if count > 0 {
            self.last_seq = seq;
            self.stalled = 0;
        }
        Signaled {
            first,
            last: seq,
            count,
        }
    }

    /// Whether fence `seq` has signalled, comparing as signed 32-bit
    /// distances like `amdgpu_fence_wait_polling` (valid for sequence
    /// numbers within 2^31 of the current one).
    pub fn is_signaled(&self, seq: u32) -> bool {
        // Reinterpreting the wrapped distance as signed is the point.
        (self.last_seq.wrapping_sub(seq) as i32) >= 0
    }

    /// Mark everything emitted as signalled (after a GPU reset).
    pub fn force_completion(&mut self) -> Signaled {
        self.advance_to(self.sync_seq)
    }

    /// Account one timer tick: idle, still waiting, or timed out.
    pub fn tick(&mut self) -> FenceState {
        if self.outstanding() == 0 {
            self.stalled = 0;
            return FenceState::Idle;
        }
        self.stalled = self.stalled.saturating_add(1);
        if self.stalled >= self.timeout_ticks {
            FenceState::TimedOut
        } else {
            FenceState::Waiting {
                stalled_ticks: self.stalled,
            }
        }
    }
}
