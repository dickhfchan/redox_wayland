/*
 * Copyright 2007-2018 Advanced Micro Devices, Inc.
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
//! The software side of GMC v6 bring-up: everything `gmc_v6_0_sw_init`,
//! `gmc_v6_0_mc_init`, `amdgpu_device_mem_scratch_init` and
//! `amdgpu_gmc_get_vbios_allocations` decide from a few register reads,
//! before the daemon programs anything.
//!
//! Ported from Linux amdgpu (MIT, notice above): gmc_v6_0.c (VRAM size from
//! CONFIG_MEMSIZE, BAR0 as the visible window, GART size per chip,
//! `gmc_v6_0_gart_init` table in visible VRAM), amdgpu_gmc.c
//! (`keep_stolen_vga_memory` for Apple boards with VRAM at MC 0),
//! amdgpu_device.c (`mem_scratch`: one GPU page). The VM size ignores the
//! machine's RAM (`vm_config(0)`: the 64 GiB minimum); M2 does not use
//! VMIDs 1..15.
use alloc::vec::Vec;

use super::hw_init::gart_table_bytes;
use super::layout::{mc_layout, vm_config, LayoutError, McInputs, McLayout, VmConfig};
use super::table_pool::TablePool;
use super::{GART_SIZE_DEFAULT, GART_SIZE_PITCAIRN};
use crate::mem::vram::{stolen_vga_reservations, vbios_fb_size, Reservation};
use crate::mem::{AllocError, AllocId, AllocRequest, RangeAllocator, PAGE_SHIFT, PAGE_SIZE};
use crate::pci_ids::Chip;
use crate::si;

/// PCI_VENDOR_ID_APPLE.
pub const APPLE_VENDOR_ID: u16 = 0x106B;

/// Registers read before setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McReadings {
    /// mmMC_VM_FB_LOCATION.
    pub fb_location: u32,
    /// mmCONFIG_MEMSIZE (MiB).
    pub config_memsize: u32,
    /// mmD1VGA_CONTROL.
    pub d1vga_control: u32,
    /// mmVIEWPORT_SIZE.
    pub viewport_size: u32,
}

/// Everything setup needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupInputs {
    /// Register values.
    pub readings: McReadings,
    /// BAR0 size in bytes.
    pub aperture_bytes: u64,
    /// The chip.
    pub chip: Chip,
    /// PCI subsystem vendor ID.
    pub subsystem_vendor: u16,
}

/// Why setup failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupError {
    /// CONFIG_MEMSIZE says the GPU was never posted (raw value).
    NotPosted(u32),
    /// No MC layout fits.
    Layout(LayoutError),
    /// A reservation or the scratch page could not be placed.
    Alloc(AllocError),
}

/// The decided memory map and the VRAM allocator.
#[derive(Debug)]
pub struct McSetup {
    /// MC address layout.
    pub layout: McLayout,
    /// GPUVM geometry.
    pub vm: VmConfig,
    /// VRAM pages, reservations and the scratch page already taken.
    pub vram: RangeAllocator,
    /// Pre-OS framebuffer reservations.
    pub reservations: Vec<Reservation>,
    /// VRAM offset of `adev->mem_scratch` (MC_VM_SYSTEM_APERTURE_DEFAULT_ADDR).
    pub scratch_offset: u64,
    /// Kept back for page tables ([`McSetup::reserve_tables`]).
    pub(super) tables: Option<TablePool>,
}

/// A contiguous, CPU-visible VRAM buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VramBo {
    /// The allocation.
    pub id: AllocId,
    /// VRAM (and BAR0) offset.
    pub offset: u64,
    /// Size in bytes (whole pages).
    pub bytes: u64,
    /// MC address.
    pub mc_addr: u64,
}

/// The GART page table in VRAM (its `mc_addr` is
/// VM_CONTEXT0_PAGE_TABLE_BASE_ADDR << 12).
pub type GartTable = VramBo;

fn gart_size(chip: Chip) -> u64 {
    match chip {
        Chip::Hainan => GART_SIZE_DEFAULT,
        _ => GART_SIZE_PITCAIRN,
    }
}

/// One contiguous, page-aligned, CPU-visible VRAM allocation.
fn visible_request(
    bytes: u64,
    align_bytes: u64,
    visible_pages: u64,
) -> Result<AllocRequest, AllocError> {
    let align = align_bytes.max(PAGE_SIZE).checked_next_power_of_two();
    let mut req = AllocRequest::from_bytes(bytes, align.ok_or(AllocError::BadAlignment)?)?;
    req.contiguous = true;
    req.limit_pages = Some(visible_pages);
    Ok(req)
}

fn reserve_all(vram: &mut RangeAllocator, list: &[Reservation]) -> Result<(), AllocError> {
    for r in list {
        let pages = r.size.div_ceil(PAGE_SIZE);
        vram.reserve(r.offset >> PAGE_SHIFT, pages)?;
    }
    Ok(())
}

/// Decide the layout, reserve the pre-OS buffer, take the scratch page.
pub fn mc_setup(inputs: &SetupInputs) -> Result<McSetup, SetupError> {
    let r = &inputs.readings;
    if si::needs_post(r.config_memsize) {
        return Err(SetupError::NotPosted(r.config_memsize));
    }
    let layout = mc_layout(&McInputs {
        fb_location: r.fb_location,
        vram_bytes: si::vram_bytes(r.config_memsize),
        aperture_bytes: inputs.aperture_bytes,
        gart_bytes: gart_size(inputs.chip),
    })
    .map_err(SetupError::Layout)?;
    let keep_stolen = inputs.subsystem_vendor == APPLE_VENDOR_ID && layout.vram_start == 0;
    let reservations = stolen_vga_reservations(
        layout.real_vram_size,
        vbios_fb_size(r.d1vga_control, r.viewport_size),
        keep_stolen,
        inputs.chip.has_display(),
    );
    let visible_pages = layout.visible_vram_size >> PAGE_SHIFT;
    let mut vram = RangeAllocator::new(layout.real_vram_size >> PAGE_SHIFT, visible_pages)
        .map_err(SetupError::Alloc)?;
    reserve_all(&mut vram, &reservations).map_err(SetupError::Alloc)?;
    let scratch = visible_request(PAGE_SIZE, PAGE_SIZE, visible_pages)
        .and_then(|req| vram.alloc(&req))
        .map_err(SetupError::Alloc)?;
    let scratch_offset =
        first_byte(&vram, scratch).ok_or(SetupError::Alloc(AllocError::NoSpace))?;
    Ok(McSetup {
        layout,
        vm: vm_config(0),
        vram,
        reservations,
        scratch_offset,
        tables: None,
    })
}

fn first_byte(vram: &RangeAllocator, id: AllocId) -> Option<u64> {
    let start = vram.extents(id)?.first()?.start;
    start.checked_mul(PAGE_SIZE)
}

impl McSetup {
    /// MC address of VRAM offset `offset`, if it is inside VRAM.
    pub fn mc_addr(&self, offset: u64) -> Option<u64> {
        (offset < self.layout.real_vram_size).then(|| self.layout.vram_start + offset)
    }

    /// `amdgpu_gart_table_vram_alloc`: the GART table, contiguous in
    /// CPU-visible VRAM so the daemon can clear it through BAR0.
    pub fn alloc_gart_table(&mut self) -> Result<GartTable, AllocError> {
        self.alloc_visible(gart_table_bytes(self.layout.gart_size))
    }

    /// `bytes` (rounded up to pages) of contiguous VRAM the CPU reaches
    /// through BAR0, e.g. for DMA engine tests.
    pub fn alloc_visible(&mut self, bytes: u64) -> Result<VramBo, AllocError> {
        self.alloc_visible_aligned(bytes, PAGE_SIZE)
    }

    /// [`Self::alloc_visible`] at a multiple of `align_bytes` (rounded up
    /// to a power of two, at least a page): a BO's GEM_CREATE alignment.
    pub fn alloc_visible_aligned(
        &mut self,
        bytes: u64,
        align_bytes: u64,
    ) -> Result<VramBo, AllocError> {
        let visible = self.layout.visible_vram_size >> PAGE_SHIFT;
        let req = visible_request(bytes, align_bytes, visible)?;
        self.alloc_contiguous(&req)
    }

    /// [`Self::alloc_visible`] from the end of the visible window.
    pub(super) fn alloc_visible_top(&mut self, bytes: u64) -> Result<VramBo, AllocError> {
        let visible = self.layout.visible_vram_size >> PAGE_SHIFT;
        let mut req = visible_request(bytes, PAGE_SIZE, visible)?;
        req.top_down = true;
        self.alloc_contiguous(&req)
    }

    /// `bytes` of contiguous VRAM for a BO the CPU never maps
    /// (`AMDGPU_GEM_CREATE_NO_CPU_ACCESS`: tiled textures, scanout
    /// buffers): anywhere in VRAM, from the top, so the part behind BAR0
    /// is the last to be used.
    pub fn alloc_hidden_aligned(
        &mut self,
        bytes: u64,
        align_bytes: u64,
    ) -> Result<VramBo, AllocError> {
        let mut req = visible_request(bytes, align_bytes, 0)?;
        req.limit_pages = None;
        req.top_down = true;
        self.alloc_contiguous(&req)
    }

    fn alloc_contiguous(&mut self, req: &AllocRequest) -> Result<VramBo, AllocError> {
        let id = self.vram.alloc(req)?;
        let found = first_byte(&self.vram, id).and_then(|o| Some((o, self.mc_addr(o)?)));
        let Some((offset, mc_addr)) = found else {
            let _ = self.vram.free(id);
            return Err(AllocError::NoSpace);
        };
        Ok(VramBo {
            id,
            offset,
            bytes: req.pages * PAGE_SIZE,
            mc_addr,
        })
    }
}
