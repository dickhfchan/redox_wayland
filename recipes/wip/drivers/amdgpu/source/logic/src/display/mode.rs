//! Display modes in DRM's `drm_display_mode` terms, the DMT 640x480 mode
//! and CVT reduced-blanking (v1) generation.
//!
//! CVT is computed from the VESA CVT 1.1 formulas in exact integer
//! arithmetic (the flooring steps are evaluated as rational numbers), so
//! the results match the VESA tables, e.g. 1920x1080@60 RB = 138.50 MHz.

/// `DRM_MODE_FLAG_*` bits used here.
pub mod flags {
    /// Positive horizontal sync.
    pub const PHSYNC: u32 = 1 << 0;
    /// Negative horizontal sync.
    pub const NHSYNC: u32 = 1 << 1;
    /// Positive vertical sync.
    pub const PVSYNC: u32 = 1 << 2;
    /// Negative vertical sync.
    pub const NVSYNC: u32 = 1 << 3;
    /// Interlaced.
    pub const INTERLACE: u32 = 1 << 4;
    /// Double scan.
    pub const DBLSCAN: u32 = 1 << 5;
    /// Composite sync.
    pub const CSYNC: u32 = 1 << 6;
}

/// A display mode (the timing fields of `struct drm_display_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    /// Pixel clock in kHz.
    pub clock: u32,
    /// Active width.
    pub hdisplay: u32,
    /// Horizontal sync start.
    pub hsync_start: u32,
    /// Horizontal sync end.
    pub hsync_end: u32,
    /// Horizontal total.
    pub htotal: u32,
    /// Active height.
    pub vdisplay: u32,
    /// Vertical sync start.
    pub vsync_start: u32,
    /// Vertical sync end.
    pub vsync_end: u32,
    /// Vertical total.
    pub vtotal: u32,
    /// [`flags`] bits.
    pub flags: u32,
}

impl Mode {
    /// Refresh rate in Hz, rounded (`drm_mode_vrefresh` without the
    /// interlace / double-scan adjustments); 0 if the totals are zero.
    pub fn refresh_hz(&self) -> u32 {
        let total = u64::from(self.htotal) * u64::from(self.vtotal);
        if total == 0 {
            return 0;
        }
        let r = (u64::from(self.clock) * 1000 + total / 2) / total;
        u32::try_from(r).unwrap_or(u32::MAX)
    }
}

/// DMT 640x480@60 (25.175 MHz, -h -v): the mode every monitor accepts.
pub const fn dmt_640x480_60() -> Mode {
    Mode {
        clock: 25_175,
        hdisplay: 640,
        hsync_start: 656,
        hsync_end: 752,
        htotal: 800,
        vdisplay: 480,
        vsync_start: 490,
        vsync_end: 492,
        vtotal: 525,
        flags: flags::NHSYNC | flags::NVSYNC,
    }
}

/// CVT RB_MIN_V_BLANK (us), RB_V_FPORCH, MIN_V_BPORCH, RB_H_BLANK, RB_H_SYNC.
const RB_MIN_V_BLANK_US: u64 = 460;
const RB_V_FPORCH: u64 = 3;
const MIN_V_BPORCH: u64 = 6;
const RB_H_BLANK: u64 = 160;
const RB_H_SYNC: u64 = 32;
/// CLOCK_STEP in kHz.
const CLOCK_STEP_KHZ: u64 = 250;
const CELL_GRAN: u64 = 8;

/// The CVT vsync width, by aspect ratio (4:3, 16:9, 16:10, 5:4, 15:9).
fn cvt_vsync(h: u64, v: u64) -> u64 {
    let is = |a: u64, b: u64| h * b == v * a;
    if is(4, 3) {
        4
    } else if is(16, 9) {
        5
    } else if is(16, 10) {
        6
    } else if is(5, 4) || is(15, 9) {
        7
    } else {
        10
    }
}

/// CVT reduced-blanking (v1) mode for `hdisplay` x `vdisplay` at `refresh`
/// Hz, progressive, no margins. `hdisplay` is rounded down to the 8-pixel
/// cell. `None` for zero or absurd inputs, or if a frame cannot hold the
/// 460 us blanking.
pub fn cvt_reduced(hdisplay: u32, vdisplay: u32, refresh: u32) -> Option<Mode> {
    let (h, v, r) = (u64::from(hdisplay), u64::from(vdisplay), u64::from(refresh));
    let h = h - h % CELL_GRAN;
    if h == 0 || v == 0 || r == 0 || h > 0xFFFF || v > 0xFFFF {
        return None;
    }
    let frame_us_minus_blank = 1_000_000u64.checked_sub(RB_MIN_V_BLANK_US * r)?;
    if frame_us_minus_blank == 0 {
        return None;
    }
    let vsync = cvt_vsync(h, v);
    // VBI_LINES = floor(RB_MIN_V_BLANK / H_PERIOD_EST) + 1, with
    // H_PERIOD_EST = (1e6 / r - RB_MIN_V_BLANK) / v.
    let vbi = RB_MIN_V_BLANK_US * v * r / frame_us_minus_blank + 1;
    let vbi = vbi.max(RB_V_FPORCH + vsync + MIN_V_BPORCH);
    let vtotal = v + vbi;
    let htotal = h + RB_H_BLANK;
    let clock = CLOCK_STEP_KHZ * (r * vtotal * htotal / (CLOCK_STEP_KHZ * 1000));
    let hsync_end = h + RB_H_BLANK / 2;
    let fits = |x: u64| u32::try_from(x).ok();
    Some(Mode {
        clock: fits(clock).filter(|&c| c > 0)?,
        hdisplay: fits(h)?,
        hsync_start: fits(hsync_end - RB_H_SYNC)?,
        hsync_end: fits(hsync_end)?,
        htotal: fits(htotal)?,
        vdisplay: fits(v)?,
        vsync_start: fits(v + RB_V_FPORCH)?,
        vsync_end: fits(v + RB_V_FPORCH + vsync)?,
        vtotal: fits(vtotal)?,
        flags: flags::PHSYNC | flags::NVSYNC,
    })
}
