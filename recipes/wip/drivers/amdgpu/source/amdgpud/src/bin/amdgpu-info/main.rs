//! amdgpu-info: the M5a/M5b1/M5b2 client-side test of amdgpud's render node.
//!
//! Waits for `/scheme/display.amdgpu`, asks DRM_IOCTL_VERSION through
//! relibc, then sends `DRM_AMDGPU_INFO` as a scheme call the way relibc
//! will once it marshals amdgpu ioctls (metadata = ioctl nr; payload = the
//! 32-byte `drm_amdgpu_info` then room for the answer). Checks the answers
//! against what a Pitcairn must report, and that bad requests are refused.
//! Lines go to the serial console: `[amdgpu-info] ...`, ending with
//! `[amdgpu-info] RESULT: PASS` or `FAIL`.
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::thread;
use std::time::Duration;

use amdgpu_logic::uapi::abi::*;
use syscall::CallFlags;

mod defer;
mod gem;
mod harden;
mod kms;
mod kms_abi;
mod submit;

const NODE: &str = "/scheme/display.amdgpu/1";
/// `DRM_COMMAND_BASE + DRM_AMDGPU_INFO`.
const INFO_NR: u64 = 0x40 + DRM_AMDGPU_INFO as u64;
/// `_IOWR('d', 0x00, struct drm_version)` on 64-bit.
const DRM_IOCTL_VERSION: libc::c_ulong = 0xC040_6400;
/// mmGB_ADDR_CONFIG (gfx_6_0_d.h), on the SI read whitelist.
const GB_ADDR_CONFIG: u32 = 0x263E;
/// mmGRBM_STATUS, mmCC_RB_BACKEND_DISABLE (gfx_6_0_d.h), whitelisted.
const GRBM_STATUS: u32 = 0x2004;
const CC_RB_BACKEND_DISABLE: u32 = 0x263D;
/// mmHDP_MEM_COHERENCY_FLUSH_CNTL: not on the whitelist.
const NOT_ALLOWED: u32 = 0x1520;
/// AMDGPU_FAMILY_SI.
const FAMILY_SI: u32 = 110;

struct Out {
    serial: Option<File>,
    failed: u32,
}

impl Out {
    fn say(&mut self, msg: &str) {
        let line = format!("[amdgpu-info] {msg}\n");
        match &mut self.serial {
            Some(f) => {
                let _ = f.write_all(line.as_bytes());
            }
            None => print!("{line}"),
        }
    }

    fn check(&mut self, ok: bool, what: &str) {
        if ok {
            self.say(&format!("ok: {what}"));
        } else {
            self.failed += 1;
            self.say(&format!("FAILED: {what}"));
        }
    }
}

#[repr(C)]
struct DrmVersion {
    major: libc::c_int,
    minor: libc::c_int,
    patchlevel: libc::c_int,
    name_len: libc::size_t,
    name: *mut libc::c_char,
    date_len: libc::size_t,
    date: *mut libc::c_char,
    desc_len: libc::size_t,
    desc: *mut libc::c_char,
}

/// `DRM_AMDGPU_INFO` with `query`, its 16-byte union argument and room for
/// `size` answer bytes: the answer, or the errno.
fn info(fd: &File, query: u32, arg: [u32; 4], size: u32) -> Result<Vec<u8>, usize> {
    let mut p = vec![0u8; 32 + size as usize];
    p[8..12].copy_from_slice(&size.to_le_bytes());
    p[12..16].copy_from_slice(&query.to_le_bytes());
    for (i, a) in arg.iter().enumerate() {
        p[16 + 4 * i..20 + 4 * i].copy_from_slice(&a.to_le_bytes());
    }
    raw_call(fd, &mut p)?;
    Ok(p.split_off(32))
}

fn raw_call(fd: &File, payload: &mut [u8]) -> Result<usize, usize> {
    call(fd, INFO_NR, payload)
}

/// An amdgpu ioctl in the M5 wire format: metadata[0] is the nr, the
/// payload the ioctl's struct; Err is the errno.
fn call(fd: &File, nr: u64, payload: &mut [u8]) -> Result<usize, usize> {
    let raw = usize::try_from(fd.as_raw_fd()).map_err(|_| 9usize)?;
    syscall::call_rw(raw, payload, CallFlags::empty(), &[nr]).map_err(|e| e.errno as usize)
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    b.get(off..off + 4)
        .map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap_or([0; 4])))
}

fn u64_at(b: &[u8], off: usize) -> u64 {
    b.get(off..off + 8)
        .map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap_or([0; 8])))
}

fn wait_for_node(out: &mut Out) -> bool {
    for _ in 0..180 {
        let up = fs::read_dir("/scheme")
            .map(|d| d.flatten().any(|e| e.file_name() == "display.amdgpu"))
            .unwrap_or(false);
        if up {
            return true;
        }
        thread::sleep(Duration::from_secs(1));
    }
    out.say("no /scheme/display.amdgpu after 180 s");
    false
}

fn version(out: &mut Out, fd: &File) {
    let mut name = [0u8; 32];
    let mut v = DrmVersion {
        major: 0,
        minor: 0,
        patchlevel: 0,
        name_len: name.len(),
        name: name.as_mut_ptr().cast(),
        date_len: 0,
        date: std::ptr::null_mut(),
        desc_len: 0,
        desc: std::ptr::null_mut(),
    };
    // SAFETY: `v` and `name` outlive the call; the lengths match the buffers.
    let rc = unsafe { libc::ioctl(fd.as_raw_fd(), DRM_IOCTL_VERSION, &mut v as *mut DrmVersion) };
    let len = v.name_len.min(name.len());
    let n = String::from_utf8_lossy(&name[..len]).into_owned();
    out.say(&format!(
        "VERSION: rc {rc}, {n} {}.{}.{}",
        v.major, v.minor, v.patchlevel
    ));
    out.check(
        rc == 0 && n == "amdgpu" && v.major == 3,
        "VERSION is amdgpu 3.x",
    );
}

fn dev_info(out: &mut Out, fd: &File) {
    let Ok(d) = info(fd, AMDGPU_INFO_DEV_INFO, [0; 4], 512) else {
        return out.check(false, "DEV_INFO answered");
    };
    out.say(&format!(
        "DEV_INFO: device {:#06x} chip_rev {} external_rev {:#x} pci_rev {:#x} family {} \
         SEs {} SH/SE {} counter {} kHz sclk {} MHz mclk {} MHz CUs {} RB mask {:#x} RBs {} \
         contexts {} VA {:#x}..{:#x} vram_type {} width {}",
        u32_at(&d, 0),
        u32_at(&d, 4),
        u32_at(&d, 8),
        u32_at(&d, 12),
        u32_at(&d, 16),
        u32_at(&d, 20),
        u32_at(&d, 24),
        u32_at(&d, 28),
        u64_at(&d, 32) / 1000,
        u64_at(&d, 40) / 1000,
        u32_at(&d, 48),
        u32_at(&d, 120),
        u32_at(&d, 124),
        u32_at(&d, 128),
        u64_at(&d, 144),
        u64_at(&d, 152),
        u32_at(&d, 176),
        u32_at(&d, 180),
    ));
    out.check(u32_at(&d, 16) == FAMILY_SI, "DEV_INFO family is SI (110)");
    out.check(u32_at(&d, 48) > 0, "DEV_INFO: active CUs reported");
}

fn hw_ips(out: &mut Out, fd: &File) {
    for (name, ip) in [("GFX", AMDGPU_HW_IP_GFX), ("DMA", AMDGPU_HW_IP_DMA)] {
        match info(fd, AMDGPU_INFO_HW_IP_INFO, [ip, 0, 0, 0], 32) {
            Ok(b) => {
                out.say(&format!(
                    "HW_IP_INFO {name}: {}.{} rings {:#x} IB align {}/{}",
                    u32_at(&b, 0),
                    u32_at(&b, 4),
                    u32_at(&b, 24),
                    u32_at(&b, 16),
                    u32_at(&b, 20)
                ));
                out.check(
                    u32_at(&b, 24) == 1,
                    &format!("{name} has one ring available"),
                );
            }
            Err(e) => out.check(false, &format!("HW_IP_INFO {name}: errno {e}")),
        }
    }
    let count = info(fd, AMDGPU_INFO_HW_IP_COUNT, [AMDGPU_HW_IP_GFX, 0, 0, 0], 4);
    out.check(
        count.as_deref().map(|b| u32_at(b, 0)) == Ok(1),
        "HW_IP_COUNT GFX is 1",
    );
}

fn firmware(out: &mut Out, fd: &File) {
    for (name, ty) in [
        ("ME", AMDGPU_INFO_FW_GFX_ME),
        ("PFP", AMDGPU_INFO_FW_GFX_PFP),
        ("CE", AMDGPU_INFO_FW_GFX_CE),
        ("RLC", AMDGPU_INFO_FW_GFX_RLC),
        ("GMC", AMDGPU_INFO_FW_GMC),
    ] {
        match info(fd, AMDGPU_INFO_FW_VERSION, [ty, 0, 0, 0], 8) {
            Ok(b) => {
                out.say(&format!(
                    "FW_VERSION {name}: {:#x} feature {}",
                    u32_at(&b, 0),
                    u32_at(&b, 4)
                ));
                out.check(u32_at(&b, 0) != 0, &format!("{name} firmware version set"));
            }
            Err(e) => out.check(false, &format!("FW_VERSION {name}: errno {e}")),
        }
    }
}

fn memory(out: &mut Out, fd: &File) {
    match info(fd, AMDGPU_INFO_VRAM_GTT, [0; 4], 24) {
        Ok(b) => {
            out.say(&format!(
                "VRAM_GTT: VRAM {} MiB ({} MiB CPU-visible), GTT {} MiB",
                u64_at(&b, 0) >> 20,
                u64_at(&b, 8) >> 20,
                u64_at(&b, 16) >> 20
            ));
            out.check(u64_at(&b, 0) > 0, "VRAM size reported");
        }
        Err(e) => out.check(false, &format!("VRAM_GTT: errno {e}")),
    }
    let usage = info(fd, AMDGPU_INFO_VRAM_USAGE, [0; 4], 8);
    out.say(&format!("VRAM_USAGE: {:?}", usage.map(|b| u64_at(&b, 0))));
    // drm_amdgpu_memory_info: vram, cpu_accessible_vram, gtt heaps, each
    // total_heap_size, usable_heap_size, heap_usage, max_allocation (u64).
    match info(fd, AMDGPU_INFO_MEMORY, [0; 4], 96) {
        Ok(b) => {
            let (total, usable, max) = (u64_at(&b, 0), u64_at(&b, 8), u64_at(&b, 24));
            out.say(&format!(
                "MEMORY: VRAM heap {} MiB, usable {} MiB, max allocation {} MiB; GTT {} MiB",
                total >> 20,
                usable >> 20,
                max >> 20,
                u64_at(&b, 64) >> 20
            ));
            out.check(
                total > 0 && usable <= total && max <= usable,
                "MEMORY: usable <= total, max allocation <= usable",
            );
        }
        Err(e) => out.check(false, &format!("MEMORY: errno {e}")),
    }
}

fn registers(out: &mut Out, fd: &File) {
    // read_mmr_reg: dword_offset, count, instance (SE/SH broadcast), flags.
    let broadcast = 0xFFFF_FFFF;
    match info(
        fd,
        AMDGPU_INFO_READ_MMR_REG,
        [GB_ADDR_CONFIG, 1, broadcast, 0],
        4,
    ) {
        Ok(b) => {
            out.say(&format!(
                "READ_MMR_REG GB_ADDR_CONFIG: {:#010x}",
                u32_at(&b, 0)
            ));
            out.check(u32_at(&b, 0) != 0, "GB_ADDR_CONFIG readable");
        }
        Err(e) => out.check(false, &format!("READ_MMR_REG GB_ADDR_CONFIG: errno {e}")),
    }
    // Live MMIO read (not cached): GRBM_STATUS.
    match info(
        fd,
        AMDGPU_INFO_READ_MMR_REG,
        [GRBM_STATUS, 1, broadcast, 0],
        4,
    ) {
        Ok(b) => out.say(&format!(
            "READ_MMR_REG GRBM_STATUS: {:#010x}",
            u32_at(&b, 0)
        )),
        Err(e) => out.check(false, &format!("READ_MMR_REG GRBM_STATUS: errno {e}")),
    }
    // Per-SE: libdrm's instance encoding (SE in bits 7:0, SH 0xff = all).
    let se1 = 1 | 0xff << AMDGPU_INFO_MMR_SH_INDEX_SHIFT;
    let rb = info(
        fd,
        AMDGPU_INFO_READ_MMR_REG,
        [CC_RB_BACKEND_DISABLE, 1, se1, 0],
        4,
    );
    let rb = rb.map(|b| u32_at(&b, 0));
    out.say(&format!("READ_MMR_REG CC_RB_BACKEND_DISABLE SE1: {rb:?}"));
    out.check(rb.is_ok(), "per-SE register read for SE 1");
    let se4 = 4 | 0xff << AMDGPU_INFO_MMR_SH_INDEX_SHIFT;
    let bad_se = info(
        fd,
        AMDGPU_INFO_READ_MMR_REG,
        [CC_RB_BACKEND_DISABLE, 1, se4, 0],
        4,
    );
    out.check(
        bad_se.is_err(),
        "a read for SE 4 (Pitcairn has 2) is refused",
    );
    let denied = info(
        fd,
        AMDGPU_INFO_READ_MMR_REG,
        [NOT_ALLOWED, 1, broadcast, 0],
        4,
    );
    out.say(&format!(
        "READ_MMR_REG {NOT_ALLOWED:#x}: {:?}",
        denied.as_ref().err()
    ));
    out.check(denied.is_err(), "a register off the whitelist is refused");
}

fn timestamps(out: &mut Out, fd: &File) {
    let a = info(fd, AMDGPU_INFO_TIMESTAMP, [0; 4], 8).map(|b| u64_at(&b, 0));
    thread::sleep(Duration::from_millis(10));
    let b = info(fd, AMDGPU_INFO_TIMESTAMP, [0; 4], 8).map(|b| u64_at(&b, 0));
    out.say(&format!("TIMESTAMP: {a:?} then {b:?} 10 ms later"));
    out.check(
        matches!((a, b), (Ok(x), Ok(y)) if y > x),
        "GPU clock counter runs",
    );
}

fn bad_requests(out: &mut Out, fd: &File) {
    let unknown = info(fd, 0x7777, [0; 4], 8);
    out.check(unknown.is_err(), "an unknown query is refused");
    let mut short = vec![0u8; 32 + 4];
    short[8..12].copy_from_slice(&64u32.to_le_bytes());
    short[12..16].copy_from_slice(&AMDGPU_INFO_DEV_INFO.to_le_bytes());
    out.check(
        raw_call(fd, &mut short).is_err(),
        "a payload shorter than return_size is refused",
    );
    let mut tiny = vec![0u8; 8];
    out.check(
        raw_call(fd, &mut tiny).is_err(),
        "a truncated header is refused",
    );
}

/// How long a client test may run: a GPU hang inside it (a fence that
/// never signals) must still end in a verdict on the serial console.
const CLIENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// A client test in its own recipe, which logs its own lines and exits
/// with its count of failed checks; `what` names the path it covers.
fn client_test(out: &mut Out, name: &str, what: &str) {
    let bin = format!("/usr/bin/{name}");
    if !std::path::Path::new(&bin).exists() {
        out.say(&format!("{bin} not installed: {what} not tested"));
        return;
    }
    let mut child = match std::process::Command::new(&bin).spawn() {
        Ok(c) => c,
        Err(e) => {
            out.check(false, &format!("{name} starts ({e})"));
            return;
        }
    };
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Ok(s),
            Ok(None) if start.elapsed() < CLIENT_TIMEOUT => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("killed after {} s", CLIENT_TIMEOUT.as_secs()));
            }
            Err(e) => break Err(e.to_string()),
        }
    };
    out.check(
        matches!(status, Ok(s) if s.success()),
        &format!("{name} passes ({status:?})"),
    );
}

fn main() {
    let serial = OpenOptions::new().write(true).open("/scheme/debug").ok();
    let mut out = Out { serial, failed: 0 };
    if !wait_for_node(&mut out) {
        out.say("RESULT: FAIL");
        std::process::exit(1);
    }
    // `--kms [vt] [seconds]`: only the on-screen test (M1c2)
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--kms") {
        let vt = args.get(2).map_or("2", String::as_str);
        let secs = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(20);
        let plug = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(0);
        // let the console take the display over from vesad first: its
        // own SETCRTC on this VT would replace the picture
        thread::sleep(Duration::from_secs(8));
        kms::run(
            &mut out,
            vt,
            Duration::from_secs(secs),
            Duration::from_secs(plug),
        );
        // amdgpud blanks when the framebuffer goes: let it be seen
        thread::sleep(Duration::from_secs(1));
        let verdict = if out.failed == 0 { "PASS" } else { "FAIL" };
        out.say(&format!(
            "M1c2 RESULT: {verdict} ({} check(s) failed)",
            out.failed
        ));
        std::process::exit(i32::from(out.failed != 0));
    }
    let fd = match File::open(NODE) {
        Ok(f) => f,
        Err(e) => {
            out.say(&format!("open {NODE}: {e}"));
            out.say("RESULT: FAIL");
            std::process::exit(1);
        }
    };
    out.say(&format!("opened {NODE}"));
    version(&mut out, &fd);
    let accel = info(&fd, AMDGPU_INFO_ACCEL_WORKING, [0; 4], 4).map(|b| u32_at(&b, 0));
    out.check(accel == Ok(1), &format!("ACCEL_WORKING is 1 ({accel:?})"));
    dev_info(&mut out, &fd);
    hw_ips(&mut out, &fd);
    firmware(&mut out, &fd);
    memory(&mut out, &fd);
    registers(&mut out, &fd);
    timestamps(&mut out, &fd);
    bad_requests(&mut out, &fd);
    gem::run(&mut out, &fd);
    submit::run(&mut out, &fd);
    harden::run(&mut out, &fd);
    defer::run(&mut out, &fd);
    // M5c1: libdrm_amdgpu; M5d: Mesa's radeonsi through GBM and EGL.
    client_test(&mut out, "amdgpu-drm-test", "the libdrm path");
    client_test(&mut out, "amdgpu-gl-test", "radeonsi");
    let verdict = if out.failed == 0 { "PASS" } else { "FAIL" };
    out.say(&format!("{} check(s) failed", out.failed));
    out.say(&format!("RESULT: {verdict}"));
    std::process::exit(i32::from(out.failed != 0));
}
