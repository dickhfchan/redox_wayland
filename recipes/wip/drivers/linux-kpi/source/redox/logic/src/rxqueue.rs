//! Frames received from the driver (its softirq/IRQ threads) waiting for
//! the network scheme (main thread). Bounded: when full, new frames are
//! dropped, as a NIC drops when its ring is full.
use std::collections::VecDeque;

pub struct RxQueue {
    frames: VecDeque<Vec<u8>>,
    capacity: usize,
    dropped: u64,
}

impl RxQueue {
    pub fn new(capacity: usize) -> Self {
        Self { frames: VecDeque::with_capacity(capacity), capacity, dropped: 0 }
    }

    /// Queues a copy of frame; false if it was dropped
    pub fn push(&mut self, frame: &[u8]) -> bool {
        if self.frames.len() >= self.capacity {
            self.dropped += 1;
            return false;
        }
        self.frames.push_back(frame.to_vec());
        true
    }

    /// Copies the oldest frame into buf (truncating) and returns its length
    pub fn pop_into(&mut self, buf: &mut [u8]) -> Option<usize> {
        let frame = self.frames.pop_front()?;
        let n = frame.len().min(buf.len());
        buf[..n].copy_from_slice(&frame[..n]);
        Some(n)
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_order() {
        let mut q = RxQueue::new(4);
        assert!(q.push(b"one"));
        assert!(q.push(b"two"));
        let mut buf = [0u8; 16];
        assert_eq!(q.pop_into(&mut buf), Some(3));
        assert_eq!(&buf[..3], b"one");
        assert_eq!(q.pop_into(&mut buf), Some(3));
        assert_eq!(&buf[..3], b"two");
        assert_eq!(q.pop_into(&mut buf), None);
        assert!(q.is_empty());
    }

    #[test]
    fn drops_when_full_and_counts() {
        let mut q = RxQueue::new(2);
        assert!(q.push(b"a"));
        assert!(q.push(b"b"));
        assert!(!q.push(b"c"));
        assert_eq!(q.len(), 2);
        assert_eq!(q.dropped(), 1);
    }

    #[test]
    fn truncates_to_buffer() {
        let mut q = RxQueue::new(2);
        q.push(&[7u8; 100]);
        let mut small = [0u8; 10];
        assert_eq!(q.pop_into(&mut small), Some(10));
        assert_eq!(small, [7u8; 10]);
    }
}
