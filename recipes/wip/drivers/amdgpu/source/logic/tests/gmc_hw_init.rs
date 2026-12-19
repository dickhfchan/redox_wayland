//! gmc_v6_0_sw_init / mc_init / hw_init as the daemon runs them (M2):
//! the VRAM setup (layout, reservations, scratch page, GART table), the
//! mc_program step list with its MC idle waits and VGA lock-out, and the
//! post-gart_enable checks. Expected values computed by hand from Linux
//! gmc_v6_0.c, amdgpu_gmc.c and the gmc_6_0 / oss_1_0 / dce_6_0 / bif_3_0
//! register headers.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::gmc::hw_init::{
    gart_table_bytes, hdp_flush_steps, hdp_invalidate_steps, mc_idle_poll, mc_program_steps,
    readback_checks, BIF_FB_EN, BIF_FB_EN_READ_WRITE, FAULT_STATUS_REGS,
    HDP_MEM_COHERENCY_FLUSH_CNTL, MC_BUSY_MASK, SRBM_STATUS, VGA_HDP_CONTROL, VGA_RENDER_CONTROL,
};
use amdgpu_logic::gmc::program::{gart_enable_writes, mc_program_writes, GartParams};
use amdgpu_logic::gmc::regs;
use amdgpu_logic::gmc::setup::{mc_setup, McReadings, SetupError, SetupInputs};
use amdgpu_logic::gmc::{McInputs, GART_SIZE_DEFAULT, GART_SIZE_PITCAIRN};
use amdgpu_logic::mem::vram::Reservation;
use amdgpu_logic::pci_ids::Chip;
use amdgpu_logic::step::{OnTimeout, Poll, RegStep, USEC_TIMEOUT};
use amdgpu_logic::RegWrite;

const MIB: u64 = 1 << 20;

fn readings() -> McReadings {
    McReadings {
        fb_location: 0xF47F_F400,
        config_memsize: 2048,
        d1vga_control: 0,
        viewport_size: 0,
    }
}

fn inputs() -> SetupInputs {
    SetupInputs {
        readings: readings(),
        aperture_bytes: 256 * MIB,
        chip: Chip::Pitcairn,
        subsystem_vendor: 0x106B,
    }
}

#[test]
fn register_numbers_match_the_headers() {
    assert_eq!(SRBM_STATUS, 0x0394);
    assert_eq!(MC_BUSY_MASK, 0x1F00, "VMC|MCB|MCB_NON_DISPLAY|MCC|MCD");
    assert_eq!(VGA_HDP_CONTROL, 0x00CA);
    assert_eq!(VGA_RENDER_CONTROL, 0x00C0);
    assert_eq!(BIF_FB_EN, 0x1524);
    assert_eq!(BIF_FB_EN_READ_WRITE, 0x3);
    assert_eq!(HDP_MEM_COHERENCY_FLUSH_CNTL, 0x1520);
    assert_eq!(FAULT_STATUS_REGS, [0x0536, 0x0537]);
}

#[test]
fn setup_places_vram_from_fb_location_and_keeps_scratch_visible() {
    let s = mc_setup(&inputs()).unwrap();
    assert_eq!(s.layout.vram_start, 0xF4_0000_0000);
    assert_eq!(s.layout.vram_end, 0xF4_7FFF_FFFF);
    assert_eq!(s.layout.visible_vram_size, 256 * MIB);
    assert_eq!(s.layout.gart_size, GART_SIZE_PITCAIRN);
    assert!(s.reservations.is_empty(), "no pre-OS buffer, VRAM not at 0");
    let usage = s.vram.usage();
    assert_eq!(usage.total_pages, 2048 * 256);
    assert_eq!(usage.visible_pages, 256 * 256);
    assert_eq!(usage.used_pages, 1, "the scratch page");
    assert!(s.scratch_offset < 256 * MIB);
    assert_eq!(s.scratch_offset % 4096, 0);
    assert_eq!(
        s.mc_addr(s.scratch_offset),
        Some(0xF4_0000_0000 + s.scratch_offset)
    );
    assert_eq!(s.mc_addr(2048 * MIB), None, "past VRAM");
}

#[test]
fn setup_matches_mc_layout_for_the_same_inputs() {
    let s = mc_setup(&inputs()).unwrap();
    let direct = amdgpu_logic::gmc::mc_layout(&McInputs {
        fb_location: 0xF47F_F400,
        vram_bytes: 2048 * MIB,
        aperture_bytes: 256 * MIB,
        gart_bytes: GART_SIZE_PITCAIRN,
    })
    .unwrap();
    assert_eq!(s.layout, direct);
    assert_eq!(s.vm, amdgpu_logic::gmc::vm_config(0));
}

#[test]
fn hainan_gets_the_small_gart_and_no_display_reservation() {
    let mut i = inputs();
    i.chip = Chip::Hainan;
    i.readings.d1vga_control = 1;
    let s = mc_setup(&i).unwrap();
    assert_eq!(s.layout.gart_size, GART_SIZE_DEFAULT);
    assert!(s.reservations.is_empty());
}

#[test]
fn pre_os_framebuffer_is_reserved_before_the_scratch_page() {
    let mut i = inputs();
    i.readings.viewport_size = (1920 << 16) | 1080;
    let s = mc_setup(&i).unwrap();
    let fb = 1920 * 1080 * 4;
    assert_eq!(
        s.reservations,
        [Reservation {
            offset: 0,
            size: fb
        }]
    );
    assert!(s.scratch_offset >= fb);
    assert_eq!(s.vram.usage().reserved_pages, fb / 4096);
}

#[test]
fn apple_board_with_vram_at_zero_keeps_stolen_vga_memory() {
    let mut i = inputs();
    i.readings.fb_location = 0x007F_0000; // VRAM at MC 0
    let s = mc_setup(&i).unwrap();
    assert_eq!(s.layout.vram_start, 0);
    assert_eq!(
        s.reservations,
        [Reservation {
            offset: 0,
            size: 9 * MIB
        }]
    );
    i.subsystem_vendor = 0x1002;
    assert!(mc_setup(&i).unwrap().reservations.is_empty());
}

#[test]
fn unposted_or_absent_memory_is_an_error() {
    for memsize in [0, u32::MAX] {
        let mut i = inputs();
        i.readings.config_memsize = memsize;
        assert!(matches!(mc_setup(&i), Err(SetupError::NotPosted(_))));
    }
    let mut i = inputs();
    i.aperture_bytes = 0;
    assert!(mc_setup(&i).is_err());
    let mut i = inputs();
    i.readings.fb_location = 0xFFFF_FFFF; // VRAM would end past 40 bits
    assert!(matches!(mc_setup(&i), Err(SetupError::Layout(_))));
}

#[test]
fn gart_table_is_8_bytes_per_gpu_page_in_visible_vram() {
    assert_eq!(gart_table_bytes(GART_SIZE_PITCAIRN), 2 * MIB);
    assert_eq!(gart_table_bytes(GART_SIZE_DEFAULT), 512 * 1024);
    let mut s = mc_setup(&inputs()).unwrap();
    let t = s.alloc_gart_table().unwrap();
    assert_eq!(t.bytes, 2 * MIB);
    assert_eq!(t.offset % 4096, 0);
    assert!(
        t.offset + t.bytes <= 256 * MIB,
        "CPU must reach it to clear it"
    );
    assert_ne!(t.offset, s.scratch_offset);
    assert_eq!(t.mc_addr, 0xF4_0000_0000 + t.offset);
    assert_eq!(s.vram.usage().used_pages, 1 + 512);
}

fn idle(on_timeout: OnTimeout) -> RegStep {
    RegStep::Poll(Poll {
        reg: 0x0394,
        mask: 0x1F00,
        value: 0,
        timeout_us: USEC_TIMEOUT,
        on_timeout,
    })
}

#[test]
fn idle_poll_waits_for_no_mc_busy_bits() {
    assert_eq!(mc_idle_poll(OnTimeout::Fail), idle(OnTimeout::Fail));
}

#[test]
fn mc_program_steps_follow_gmc_v6_0_mc_program() {
    let s = mc_setup(&inputs()).unwrap();
    let scratch = s.mc_addr(s.scratch_offset).unwrap();
    let steps = mc_program_steps(&s.layout, scratch, true).unwrap();
    let writes = mc_program_writes(&s.layout, scratch).unwrap();
    let as_steps = |w: &[RegWrite]| w.iter().map(|w| RegStep::Write(*w)).collect::<Vec<_>>();
    // HDP init (161 writes), idle wait, VGA lock-out, apertures, idle wait,
    // then BIF_FB_EN so the CPU can use BAR0.
    assert_eq!(steps[..161], as_steps(&writes[..161])[..]);
    assert_eq!(steps[161], idle(OnTimeout::Warn));
    assert_eq!(
        steps[162],
        RegStep::Modify {
            reg: 0x00CA,
            keep: u32::MAX,
            set: 0x10
        },
        "VGA_HDP_CONTROL |= VGA_MEMORY_DISABLE"
    );
    assert_eq!(
        steps[163],
        RegStep::Modify {
            reg: 0x00C0,
            keep: 0x0003_0000,
            set: 0
        },
        "VGA_RENDER_CONTROL &= VGA_VSTATUS_CNTL"
    );
    assert_eq!(steps[164..170], as_steps(&writes[161..])[..]);
    assert_eq!(steps[170], idle(OnTimeout::Warn));
    assert_eq!(steps[171], RegStep::Write(RegWrite::new(0x1524, 0x3)));
    assert_eq!(steps.len(), 172);
}

#[test]
fn display_less_parts_skip_the_vga_lockout() {
    let s = mc_setup(&inputs()).unwrap();
    let steps = mc_program_steps(&s.layout, 0x1000, false).unwrap();
    assert_eq!(steps.len(), 170);
    assert!(!steps.iter().any(|s| matches!(s, RegStep::Modify { .. })));
}

#[test]
fn mc_program_steps_reject_a_bad_scratch_address() {
    let s = mc_setup(&inputs()).unwrap();
    assert!(mc_program_steps(&s.layout, 0x1001, true).is_err());
}

#[test]
fn hdp_flush_is_write_then_posting_read() {
    assert_eq!(
        hdp_flush_steps(),
        [
            RegStep::Write(RegWrite::new(0x1520, 1)),
            RegStep::Read(0x1520)
        ]
    );
}

#[test]
fn readback_checks_take_the_final_control_values() {
    let mut s = mc_setup(&inputs()).unwrap();
    let t = s.alloc_gart_table().unwrap();
    let params = GartParams {
        table_addr: t.mc_addr,
        dummy_page_addr: 0x1234_5000,
        fault_enable_default: true,
    };
    let writes = gart_enable_writes(&s.layout, &s.vm, &params).unwrap();
    let checks = readback_checks(&writes);
    let regs_checked: Vec<u32> = checks.iter().map(|w| w.reg).collect();
    assert_eq!(
        regs_checked,
        [
            regs::MC_VM_MX_L1_TLB_CNTL,
            regs::VM_L2_CNTL,
            regs::VM_L2_CNTL3,
            regs::VM_CONTEXT0_PAGE_TABLE_BASE_ADDR,
            regs::VM_CONTEXT0_CNTL,
            regs::VM_CONTEXT1_CNTL,
        ]
    );
    // The last of the two VM_CONTEXT1_CNTL writes (fault defaults on).
    let last_ctx1 = writes
        .iter()
        .rev()
        .find(|w| w.reg == regs::VM_CONTEXT1_CNTL)
        .unwrap();
    assert_eq!(checks[5], *last_ctx1);
    assert_eq!(checks[3].value, (t.mc_addr >> 12) as u32);
    // Self-clearing or trigger registers are never checked.
    assert!(!regs_checked.contains(&regs::VM_L2_CNTL2));
    assert!(!regs_checked.contains(&regs::VM_INVALIDATE_REQUEST));
}

#[test]
fn readback_checks_of_nothing_is_nothing() {
    assert!(readback_checks(&[]).is_empty());
}

#[test]
fn buffers_the_cpu_never_maps_come_from_the_top_of_vram() {
    // 2 GiB of VRAM, 256 MiB of it behind BAR0: tiled textures
    // (NO_CPU_ACCESS) must not use up the part the CPU can reach.
    let mut s = mc_setup(&inputs()).unwrap();
    let a = s.alloc_hidden_aligned(32 * MIB, 2 * MIB).unwrap();
    let b = s.alloc_hidden_aligned(32 * MIB, 2 * MIB).unwrap();
    for bo in [a, b] {
        assert!(bo.offset >= 256 * MIB, "outside what BAR0 shows");
        assert!(bo.offset + bo.bytes <= 2048 * MIB);
        assert_eq!(bo.offset % (2 * MIB), 0);
        assert_eq!(bo.mc_addr, 0xF4_0000_0000 + bo.offset);
    }
    assert!(a.offset + a.bytes <= b.offset || b.offset + b.bytes <= a.offset);
    // More than the visible part in all, and the visible part is untouched.
    let before = s.vram.usage().visible_used_pages;
    for _ in 0..10 {
        s.alloc_hidden_aligned(32 * MIB, 2 * MIB).unwrap();
    }
    assert_eq!(s.vram.usage().visible_used_pages, before);
    assert!(s.alloc_hidden_aligned(4096 * MIB, 4096).is_err());
}

#[test]
fn visible_vram_buffers_honour_the_requested_alignment() {
    // A 2D-tiled surface's base must be aligned (addrlib's base alignment)
    // or the CRTC reads other bytes than the GPU wrote.
    let mut s = mc_setup(&inputs()).unwrap();
    let _odd = s.alloc_visible(3 * 4096).unwrap();
    let a = s.alloc_visible_aligned(MIB, 2 * MIB).unwrap();
    assert_eq!(a.offset % (2 * MIB), 0);
    assert_eq!(a.mc_addr % (2 * MIB), 0, "VRAM starts on a 2 MiB boundary");
    let b = s.alloc_visible_aligned(8192, 64 * 1024).unwrap();
    assert_eq!(b.offset % (64 * 1024), 0);
    // Not a power of two: rounded up to one; 0 and 1 mean a page.
    let c = s.alloc_visible_aligned(4096, 3 * 4096).unwrap();
    assert_eq!(c.offset % (4 * 4096), 0);
    assert!(s.alloc_visible_aligned(4096, 0).is_ok());
}

#[test]
fn visible_vram_buffers_are_contiguous_page_aligned_and_cpu_reachable() {
    let mut s = mc_setup(&inputs()).unwrap();
    let a = s.alloc_visible(64 * 1024).unwrap();
    let b = s.alloc_visible(5000).unwrap();
    assert_eq!(a.bytes, 64 * 1024);
    assert_eq!(b.bytes, 8192, "rounded up to whole pages");
    for bo in [a, b] {
        assert_eq!(bo.offset % 4096, 0);
        assert!(bo.offset + bo.bytes <= 256 * MIB);
        assert_eq!(bo.mc_addr, 0xF4_0000_0000 + bo.offset);
    }
    assert!(a.offset + a.bytes <= b.offset || b.offset + b.bytes <= a.offset);
    assert_eq!(s.vram.usage().used_pages, 1 + 16 + 2);
    assert!(s.alloc_visible(0).is_err());
    assert!(s.alloc_visible(512 * MIB).is_err(), "more than BAR0 shows");
}

#[test]
fn hdp_invalidate_writes_then_reads_hdp_debug0() {
    // si_invalidate_hdp: WREG32(HDP_DEBUG0, 1); RREG32(HDP_DEBUG0)
    assert_eq!(
        hdp_invalidate_steps(),
        [
            RegStep::Write(RegWrite::new(0xBCC, 1)),
            RegStep::Read(0xBCC)
        ]
    );
}
