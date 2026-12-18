/*
 * Copyright 2008-2022 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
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

//! A VM's mappings (M5b2): the interval tree of `amdgpu_vm.c` as a
//! sorted map. `map` refuses overlap like `amdgpu_vm_bo_map` (-EINVAL),
//! `unmap` finds the BO's mapping by its start like `amdgpu_vm_bo_unmap`
//! (-ENOENT), and `clear` cuts a range out like
//! `amdgpu_vm_bo_clear_mappings`, keeping the pieces before and after it
//! (the one after with its BO offset moved on). Addresses are bytes;
//! `end` is exclusive.
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// One mapping of `bo` at `start .. end`, from byte `offset` of the BO.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry<T> {
    /// First byte.
    pub start: u64,
    /// One past the last byte.
    pub end: u64,
    /// Offset into the BO of `start`.
    pub offset: u64,
    /// AMDGPU_VM_PAGE_* flags.
    pub flags: u32,
    /// The BO.
    pub bo: T,
}

/// Why a mapping change was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceError {
    /// The range overlaps an existing mapping.
    Conflict,
    /// No mapping of that BO starts there.
    NotFound,
}

/// The mappings of one VM.
#[derive(Debug, Clone)]
pub struct VaSpace<T> {
    by_start: BTreeMap<u64, Entry<T>>,
}

impl<T> Default for VaSpace<T> {
    fn default() -> Self {
        Self {
            by_start: BTreeMap::new(),
        }
    }
}

impl<T: Clone> VaSpace<T> {
    /// No mappings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of mappings.
    pub fn len(&self) -> usize {
        self.by_start.len()
    }

    /// No mappings?
    pub fn is_empty(&self) -> bool {
        self.by_start.is_empty()
    }

    /// Mappings in address order.
    pub fn iter(&self) -> impl Iterator<Item = &Entry<T>> {
        self.by_start.values()
    }

    /// Starts of the mappings overlapping `start .. end`.
    fn overlapping(&self, start: u64, end: u64) -> Vec<u64> {
        let mut out = Vec::new();
        if let Some((&s, e)) = self.by_start.range(..start).next_back() {
            if e.end > start {
                out.push(s);
            }
        }
        out.extend(self.by_start.range(start..end).map(|(&s, _)| s));
        out
    }

    /// Add `e`; it must not overlap another mapping.
    pub fn map(&mut self, e: Entry<T>) -> Result<(), SpaceError> {
        if !self.overlapping(e.start, e.end).is_empty() {
            return Err(SpaceError::Conflict);
        }
        self.by_start.insert(e.start, e);
        Ok(())
    }

    /// Remove the mapping starting at `start` if its BO satisfies `is_bo`.
    pub fn unmap(
        &mut self,
        start: u64,
        is_bo: impl Fn(&T) -> bool,
    ) -> Result<Entry<T>, SpaceError> {
        match self.by_start.get(&start) {
            Some(e) if is_bo(&e.bo) => self.by_start.remove(&start).ok_or(SpaceError::NotFound),
            _ => Err(SpaceError::NotFound),
        }
    }

    /// Cut `start .. end` out of every mapping; returns the removed parts.
    pub fn clear(&mut self, start: u64, end: u64) -> Vec<Entry<T>> {
        let mut removed = Vec::new();
        for s in self.overlapping(start, end) {
            let Some(e) = self.by_start.remove(&s) else {
                continue;
            };
            let (cut_start, cut_end) = (e.start.max(start), e.end.min(end));
            if e.start < start {
                let mut head = e.clone();
                head.end = start;
                self.by_start.insert(head.start, head);
            }
            if e.end > end {
                let mut tail = e.clone();
                tail.offset = e.offset + (end - e.start);
                tail.start = end;
                self.by_start.insert(tail.start, tail);
            }
            let mut cut = e;
            cut.offset += cut_start - cut.start;
            cut.start = cut_start;
            cut.end = cut_end;
            removed.push(cut);
        }
        removed
    }

    /// Remove every mapping whose BO satisfies `is_bo`.
    pub fn remove_where(&mut self, is_bo: impl Fn(&T) -> bool) -> Vec<Entry<T>> {
        let starts: Vec<u64> = self
            .by_start
            .iter()
            .filter(|(_, e)| is_bo(&e.bo))
            .map(|(&s, _)| s)
            .collect();
        starts
            .into_iter()
            .filter_map(|s| self.by_start.remove(&s))
            .collect()
    }
}
