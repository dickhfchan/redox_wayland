//! `amdgpu-info --kms [vt] [seconds] [plug seconds]`: the M1c2 on-screen
//! test. On the console's VT (so the calls reach the hardware) it shows a
//! 1D-tiled framebuffer, which a CRTC only scans out right if amdgpud
//! programs the tiling, and moves a hardware cursor across it. Then the
//! colours are inverted for three seconds through the gamma ramp, the
//! picture stays for the monitor's cable to be pulled and put back
//! (amdgpud logs the hotplug), and when the test leaves, its framebuffer
//! goes with it and amdgpud blanks the output.
//!
//! The picture: eight vertical colour bars, a white frame and a white
//! diagonal from the top left. Every 8x8 micro tile has one colour, so
//! the order of pixels inside a tile does not matter; scanned out as a
//! linear buffer the picture would break up into 64-pixel dashes.
//! Lines go to the serial console, ending `[amdgpu-info] M1c2 RESULT:`.
use std::fs::File;
use std::os::fd::AsRawFd;
use std::thread;
use std::time::{Duration, Instant};

use amdgpu_logic::uapi::abi::*;

use super::gem::{self, Map};
use super::kms_abi::*;
use super::{call, Out};

/// AMDGPU_TILING: ARRAY_1D_TILED_THIN1, pipe config P4_8x16 (Pitcairn).
const TILING_1D: u64 = 2 | 4 << 4;
/// Micro tile edge in pixels.
const TILE: usize = 8;
const CURSOR: u32 = 64;
/// 75% colour bars, XRGB8888.
const BARS: [u32; 8] = [
    0x00BF_BFBF,
    0x00BF_BF00,
    0x0000_BFBF,
    0x0000_BF00,
    0x00BF_00BF,
    0x00BF_0000,
    0x0000_00BF,
    0x0020_2020,
];

fn ioctl<T>(fd: &File, nr: libc::c_ulong, arg: &mut T) -> Result<(), i32> {
    // SAFETY: `arg` is the struct `nr` names and outlives the call; the
    // pointers inside it are to live buffers of the lengths it states.
    let rc = unsafe { libc::ioctl(fd.as_raw_fd(), nr, arg as *mut T) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(-1))
    }
}

/// The CRTC, and the first connected connector with its preferred mode.
fn find_output(out: &mut Out, fd: &File) -> Option<(u32, u32, ModeInfo)> {
    let mut crtcs = [0u32; 8];
    let mut conns = [0u32; 16];
    let mut res = CardRes {
        crtc_id_ptr: crtcs.as_mut_ptr() as u64,
        connector_id_ptr: conns.as_mut_ptr() as u64,
        count_crtcs: crtcs.len() as u32,
        count_connectors: conns.len() as u32,
        ..Default::default()
    };
    if let Err(e) = ioctl(fd, MODE_GETRESOURCES, &mut res) {
        out.check(false, &format!("GETRESOURCES (errno {e})"));
        return None;
    }
    out.say(&format!(
        "kms: {} CRTC(s), {} connector(s)",
        res.count_crtcs, res.count_connectors
    ));
    let crtc = *crtcs.first().filter(|_| res.count_crtcs > 0)?;
    for &id in conns.iter().take(res.count_connectors as usize) {
        let mut modes = [ModeInfo::default(); 32];
        let mut c = GetConnector {
            connector_id: id,
            ..Default::default()
        };
        if ioctl(fd, MODE_GETCONNECTOR, &mut c).is_err() || c.connection != 1 {
            continue;
        }
        let n = c.count_modes.min(modes.len() as u32);
        let mut c = GetConnector {
            connector_id: id,
            modes_ptr: modes.as_mut_ptr() as u64,
            count_modes: n,
            ..Default::default()
        };
        if let Err(e) = ioctl(fd, MODE_GETCONNECTOR, &mut c) {
            out.say(&format!("kms: connector {id} modes: errno {e}"));
            continue;
        }
        let mode = *modes.first().filter(|_| n > 0)?;
        out.say(&format!(
            "kms: connector {id} connected, {n} mode(s), using {}x{}@{}",
            mode.hdisplay, mode.vdisplay, mode.vrefresh
        ));
        return Some((crtc, id, mode));
    }
    out.check(false, "a connected connector");
    None
}

/// The colour of micro tile (tx, ty) of a `tw` x `th` tile picture.
fn tile_colour(tx: usize, ty: usize, tw: usize, th: usize) -> u32 {
    let frame = tx == 0 || ty == 0 || tx + 1 == tw || ty + 1 == th;
    let diagonal = tx == ty * tw / th.max(1);
    if frame || diagonal {
        0x00FF_FFFF
    } else {
        BARS.get(tx * BARS.len() / tw.max(1)).copied().unwrap_or(0)
    }
}

/// A 1D-tiled VRAM BO with the picture, as a framebuffer.
fn tiled_fb(out: &mut Out, fd: &File, mode: &ModeInfo) -> Option<(u32, Map)> {
    let (w, h) = (usize::from(mode.hdisplay), usize::from(mode.vdisplay));
    let (tw, th) = (w.div_ceil(TILE), h.div_ceil(TILE));
    let bytes = tw * th * TILE * TILE * 4;
    let handle = match gem::create(fd, bytes as u64, gem::DOMAIN_VRAM, gem::CPU_ACCESS_REQUIRED) {
        Ok(h) => h,
        Err(e) => {
            out.check(false, &format!("a {bytes}-byte VRAM BO (errno {e})"));
            return None;
        }
    };
    let mut meta = [0u8; 288];
    meta[0..4].copy_from_slice(&handle.to_le_bytes());
    meta[4..8].copy_from_slice(&1u32.to_le_bytes()); // AMDGPU_GEM_METADATA_OP_SET_METADATA
    meta[16..24].copy_from_slice(&TILING_1D.to_le_bytes());
    let set = call(fd, gem::nr(DRM_AMDGPU_GEM_METADATA), &mut meta);
    out.check(
        set.is_ok(),
        &format!("tiling flags {TILING_1D:#x} set ({set:?})"),
    );
    let map = gem::map_offset(fd, handle)
        .ok()
        .and_then(|off| Map::new(fd, off, bytes));
    let Some(map) = map else {
        out.check(false, "the BO maps");
        return None;
    };
    // 1D thin: 8x8 micro tiles in raster order, 64 pixels each
    for ty in 0..th {
        for tx in 0..tw {
            let colour = tile_colour(tx, ty, tw, th);
            let base = (ty * tw + tx) * TILE * TILE;
            for i in 0..TILE * TILE {
                map.write(base + i, colour);
            }
        }
    }
    let mut fb = FbCmd {
        width: w as u32,
        height: h as u32,
        pitch: (tw * TILE * 4) as u32,
        bpp: 32,
        depth: 24,
        handle,
        ..Default::default()
    };
    let added = ioctl(fd, MODE_ADDFB, &mut fb);
    out.check(added.is_ok(), &format!("ADDFB of the tiled BO ({added:?})"));
    added.ok().map(|()| (fb.fb_id, map))
}

/// A 64x64 dumb buffer with an arrow: premultiplied ARGB8888.
fn cursor_bo(out: &mut Out, fd: &File) -> Option<(u32, Map)> {
    let mut d = CreateDumb {
        width: CURSOR,
        height: CURSOR,
        bpp: 32,
        ..Default::default()
    };
    let mut m = MapDumb::default();
    let made = ioctl(fd, MODE_CREATE_DUMB, &mut d).and_then(|()| {
        m.handle = d.handle;
        ioctl(fd, MODE_MAP_DUMB, &mut m)
    });
    let map = made
        .ok()
        .and_then(|()| Map::new(fd, m.offset, (CURSOR * CURSOR * 4) as usize));
    out.check(
        map.is_some() && d.pitch == CURSOR * 4,
        &format!("a 64x64 cursor dumb buffer (pitch {}, {made:?})", d.pitch),
    );
    let map = map?;
    for y in 0..CURSOR {
        for x in 0..CURSOR {
            // a triangle with its tip at (0, 0): white, red at its edges
            let inside = x <= y && y < 48;
            let edge = x == 0 || x == y || y == 47;
            let px = match (inside, edge) {
                (true, true) => 0xFFFF_0000,
                (true, false) => 0xFFFF_FFFF,
                _ => 0,
            };
            map.write((y * CURSOR + x) as usize, px);
        }
    }
    Some((d.handle, map))
}

/// Move the cursor along the diagonal for `hold`, then hide it.
fn sweep(out: &mut Out, fd: &File, crtc: u32, handle: u32, mode: &ModeInfo, hold: Duration) {
    let mut c = Cursor2 {
        flags: CURSOR_BO | CURSOR_MOVE,
        crtc_id: crtc,
        x: -32,
        y: -32,
        width: CURSOR,
        height: CURSOR,
        handle,
        ..Default::default()
    };
    let shown = ioctl(fd, MODE_CURSOR2, &mut c);
    out.check(
        shown.is_ok(),
        &format!("CURSOR2 shows the cursor ({shown:?})"),
    );
    let (w, h) = (i32::from(mode.hdisplay), i32::from(mode.vdisplay));
    let start = Instant::now();
    let (mut moves, mut failed) = (0u32, 0u32);
    while start.elapsed() < hold {
        // one pass in five seconds, running off both ends of the diagonal
        let t = (start.elapsed().as_millis() % 5000) as i32;
        c.flags = CURSOR_MOVE;
        c.x = -32 + (w + 32) * t / 5000;
        c.y = -32 + (h + 32) * t / 5000;
        failed += u32::from(ioctl(fd, MODE_CURSOR2, &mut c).is_err());
        moves += 1;
        thread::sleep(Duration::from_millis(16));
    }
    out.check(
        failed == 0,
        &format!("{moves} cursor moves ({failed} failed)"),
    );
    c.flags = CURSOR_BO;
    c.handle = 0;
    let hidden = ioctl(fd, MODE_CURSOR2, &mut c);
    out.check(
        hidden.is_ok(),
        &format!("CURSOR2 hides the cursor ({hidden:?})"),
    );
}

/// MODE_SETGAMMA with `ramp(i)` for all three colours.
fn gamma(fd: &File, crtc: u32, ramp: impl Fn(u16) -> u16) -> Result<(), i32> {
    let mut lut: Vec<u16> = (0..256).map(ramp).collect();
    let ptr = lut.as_mut_ptr() as u64;
    let mut g = CrtcLut {
        crtc_id: crtc,
        gamma_size: 256,
        red: ptr,
        green: ptr,
        blue: ptr,
    };
    ioctl(fd, MODE_SETGAMMA, &mut g)
}

/// Inverted colours for three seconds, then the normal ramp again.
fn gamma_test(out: &mut Out, fd: &File, crtc: u32) {
    out.say("kms: the colours invert for 3 s (white frame turns black)");
    let inverted = gamma(fd, crtc, |i| (255 - i) * 0x101);
    out.check(
        inverted.is_ok(),
        &format!("SETGAMMA, inverted ramp ({inverted:?})"),
    );
    thread::sleep(Duration::from_secs(3));
    let linear = gamma(fd, crtc, |i| i * 0x101);
    out.check(
        linear.is_ok(),
        &format!("SETGAMMA, linear ramp ({linear:?})"),
    );
}

pub(super) fn run(out: &mut Out, vt: &str, hold: Duration, plug: Duration) {
    let node = format!("/scheme/display.amdgpu/{vt}");
    let fd = match File::options().read(true).write(true).open(&node) {
        Ok(f) => f,
        Err(e) => {
            out.check(false, &format!("open {node} ({e})"));
            return;
        }
    };
    out.say(&format!("kms: opened {node}"));
    let Some((crtc, connector, mode)) = find_output(out, &fd) else {
        return;
    };
    let Some((fb, _picture)) = tiled_fb(out, &fd, &mode) else {
        return;
    };
    let mut connectors = [connector];
    let mut set = Crtc {
        set_connectors_ptr: connectors.as_mut_ptr() as u64,
        count_connectors: 1,
        crtc_id: crtc,
        fb_id: fb,
        mode_valid: 1,
        mode,
        ..Default::default()
    };
    let shown = ioctl(&fd, MODE_SETCRTC, &mut set);
    out.check(
        shown.is_ok(),
        &format!("SETCRTC with the tiled framebuffer ({shown:?})"),
    );
    out.say("kms: on screen: colour bars, a white frame and a white diagonal, all clean");
    if let Some((handle, _image)) = cursor_bo(out, &fd) {
        out.say("kms: a white arrow with a red edge runs down the diagonal");
        sweep(out, &fd, crtc, handle, &mode, hold);
    } else {
        thread::sleep(hold);
    }
    gamma_test(out, &fd, crtc);
    if !plug.is_zero() {
        out.say(&format!(
            "kms: {} s to pull the monitor's cable and put it back: the picture must return",
            plug.as_secs()
        ));
        thread::sleep(plug);
    }
    out.say("kms: removing the framebuffer: the screen goes black (output blanked)");
    let mut id = fb;
    let removed = ioctl(&fd, MODE_RMFB, &mut id);
    out.check(removed.is_ok(), &format!("RMFB ({removed:?})"));
}
