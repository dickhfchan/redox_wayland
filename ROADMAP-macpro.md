# Roadmap: Redox + COSMIC on the Mac Pro 2013

Goal: on the bare-metal Mac Pro (MacPro6,1), the latest COSMIC desktop and an
environment that works like the Pop!_OS host it replaces. Reference
point: the host runs COSMIC 1.12; the Redox COSMIC is pinned around 1.0.x
(Feb 2026).

Status keys: **done**, **in progress**, **planned**, **blocked** (with why).

## 1. Platform: boot and drivers

| Item | Status | Notes |
|---|---|---|
| USB input dying (xhcid) | in progress | `recipes/core/base/redox-xhcid-endpoint-workers.patch`. 2026-12-18: under COSMIC a USB keyboard and mouse went dead (and the mouse's driver sometimes never started). Three causes fixed: a transfer future locked its event slot twice when polled again before the event (any transfer over 50 ms deadlocked the controller); waiters were registered after their TRB was in the ring (a running endpoint could complete it first: `Lost event TRB`); endpoint workers and the enumerator slept through queued requests. Headless QEMU (cosmic-amdgpu image on vesad, USB keyboard + mouse, input injected from the monitor): pointer and keys reach cosmic-comp in 8 of 8 boots whose session started. Rerun under VFIO with the real keyboard and mouse pending |
| Threads and pipelines hanging (kernel) | in progress | 2026-12-18, `recipes/core/kernel/*.patch` (kernel now pinned). Two lost wakeups fixed: futex waiters on private memory were keyed by frame, so after a fork (copy-on-write again, next write moves the page) a wake missed every thread already waiting (`futex-fork-test`: 20 of 20 lost before, 0 after); and a pipe end closed without the pipe's locks, so a reader that had just seen the writer alive never got end-of-file. Third one fixed the same day: a thread that was running when its process exited blocked right after the kill's only wake, so the process never went away and kept its pipes open (`sort | paste` with one of sort's worker threads asleep; `exit-race-test`: 26 of 300 stuck before, 0 after; 3600 looped `sort | paste` without a hang, one at run 813 before). Still open: runnable contexts that sit unscheduled for seconds (`WATCHDOG stranded`, xhcid's "slept through its wakeup" recoveries) |
| PCI BAR sizing under VFIO | done | `redox-pcid-bar-sizing.patch` |
| Wi-Fi: BCM4360 via linux-kpi + `wl` blob | in progress | VFIO 2026-12-17: MSI; joins WPA2-PSK, DHCP, ping and HTTPS worked once (run 2) but stalled. Redox wakes timed sleepers late or never on an idle CPU (kernel `WATCHDOG overdue-timer`), which slowed joins and hung wl-kpid's main thread (run 3); linux-kpi and wl-kpid now poll the last 20 ms of every wait. Rerun pending |
| GPU: native Rust amdgpu (Pitcairn, SI) | in progress | branch `amdgpu`; render node on 02:00.0 under VFIO: M0+M2 (MMIO, VBIOS, GMC/GART/VM), M3 (IH, MSI fences), M4 (firmware, GFX ring, IBs) and M5 (amdgpu uAPI for libdrm_amdgpu, deferred waits) pass on hardware (2026-12-13/14). M5c2b2/b3 (binary syncobjs, sync_file and PRIME sharing, DRM_CAP_SYNCOBJ) written and host-tested; to run: `sudo recipes/wip/drivers/amdgpu/source/tools/vfio-gpu-test.sh 300`, PASS = `[amdgpu-info] RESULT: PASS`. Next: timeline syncobjs, then M1 display. Display work must target **06:00.0** (boot VGA, all 6 DP); 02:00.0 has no monitor. VFCT holds one image tagged bus 2: matched by device ID since d8e1689d7 |
| GPU acceleration in Mesa (radeonsi) | in progress | Mesa 24.0.8 radeonsi with llvm21's AMDGPU target renders offscreen on amdgpud (GBM, EGL, GLES 3.2; PASS on hardware 2026-12-14). Fence fds and cross-process dmabufs are tested on the host, with the hardware run pending. `config/x86_64/cosmic-amdgpu.toml` (cosmic-dev + amdgpud + radeonsi, screen on vesad) and `vfio-gpu-cosmic.sh` are prepared. COSMIC still renders with llvmpipe until cosmic-comp's Redox backend renders on a render node it did not get from the display |
| Audio: internal (PCH HDA, Cirrus CS4208) | planned | `ihdad` starts on all 3 HDA functions (1b.0, 02:00.1, 06:00.1) and they collide on one scheme name: match 8086:1d20 only, or name per device. CS4208 needs no Linux model fixup; ihdad lacks jack sensing |
| Audio: HDMI/DP (1002:aab0 x2) | planned | needs amdgpu's DCE6 audio/ELD first |
| Bluetooth (Apple BCM20702 on EHCI) | planned | needs an **EHCI driver** first (Redox has none; EHCI is INTx-only, see bare-metal B2). With EHCI alone, paired Apple BT keyboards/mice work through the module's HID proxy, no BT stack |
| Power: power button, CPU idle, P-states | planned | acpid has S5 shutdown but no SCI / PM1 fixed events (power button) / GPEs; kernel idles with `hlt` only (no MWAIT C-states, no P-states). No fan driver needed: the SMC runs the fan itself (Linux leaves `fan1_manual=0`) |
| Suspend (S3) | later | device state save/restore in every driver |
| SMC sensors (applesmc) | later | monitoring only; never write SMC fan keys casually |

### 1a. Bare-metal bring-up (from the 2026-12-13 driver survey)

QEMU/VFIO cannot show these: OVMF programs the PCI Interrupt Line and QEMU
devices behave differently.

**Decision (user, 2026-12-13): Redox runs from a USB stick, not the internal
SSD.** Pop keeps the whole SSD. Order:
1. **Live mode first**: the bootloader already loads the whole image into RAM
   through EFI (`lived`), so no Redox storage driver is needed to boot; nothing
   persists across reboots. Build with `make live`, write to a stick, boot from
   the Mac's Startup Manager (hold Option).
2. **Persistent stick later**: needs `usbscsid` back on (commented out in
   `usb/xhcid/drivers.toml`, "causes XHCI errors") and xhcid fixes; testable
   with QEMU's xHCI + usb-storage, but the real FL1100 only on bare metal
   (passing it through takes the host's keyboard and mouse).

| # | Blocker | Status | Notes |
|---|---|---|---|
| B1 | **xhcid on the Fresco Logic FL1100** (`1b73:1100`, behind a PLX switch) | blocked | every external USB port, so keyboard and mouse (no PS/2 on this Mac). Besides the boot hang above: xhcid never does the BIOS/OS handoff (USBLEGSUP defined, unused, `xhci/controller/extended.rs`). Uses MSI-X, so B2 does not hit it |
| B2 | **Legacy PCI interrupts (INTx) are unroutable** | blocked | firmware leaves Interrupt Line = 0 on every device (verified); pcid only replaces 0xFF; nothing evaluates ACPI `_PRT`; the kernel programs I/O APIC inputs 0-15 only, Linux uses GSI 16-23 here. Any INTx-only driver listens on IRQ 0 (the timer). Workaround per driver: MSI. Proper fix: `_PRT` in acpid/pcid + I/O APIC GSI 16-47 (level, active-low), ~400-700 lines |
| B3 | **Internal SSD** (Samsung AHCI `144d:a801`, not NVMe) | later (not needed with the USB stick) | `ahcid` is INTx-only (`ahcid/src/main.rs`), so B2 hits it; MSI as `nvmed` does (~20 lines; Linux runs it on MSI). Only needed to read the SSD from Redox |
| B4 | **First boot: firmware and display** | untested | Apple EFI 1.1 (not UEFI 2.x); GOP framebuffer 2560x1440x32 at 0x90180000 in 06:00.0's BAR0 (monitor is 4K). Interim desktop: COSMIC on `vesad` with software rendering until amdgpu drives 06:00.0. No serial port: log to the screen or the ESP |
| B5 | **Wi-Fi interrupt** | check on first boot | Linux runs the BCM4360 on INTx (GSI 18); `wl-kpid` tries MSI first. Fine if the chip has MSI, else B2 |
| B6 | Platform differences from Linux | watch | Redox enables x2APIC without interrupt remapping (Linux stays xAPIC; APIC IDs <= 27, probably fine); the acpi crate answers `_OSI("Darwin")` false (Linux true); DMAR init stays off; `ps2d` only logs timeouts (no i8042) |
| B7 | **Daemons that abort when their device is missing** | planned | seen in the VFIO test VM (2026-12-13): `netstack` and `audiod` abort with an invalid-opcode fault when there is no NIC or audio device, and init logs "exited without notifying readiness". On the Mac, `netstack` will do this until Wi-Fi (`wl-kpid`) is up. Both should wait for a device or exit cleanly |

Not needed: Ethernet (decided), Thunderbolt (stays quiet with no driver),
MEI, IOAT, SMBus, LPC, gmux, uncore, VT-d.

## 2. COSMIC desktop: catch up to the host (1.12)

| Item | Status | Notes |
|---|---|---|
| comp, panel, launcher, app-library, workspaces, bg, notifications | done (1.0.x) | |
| files, term, edit | done (1.0.x) | |
| settings | partial | |
| Size up the 1.12 upgrade | planned, after amdgpu | Starts once amdgpu is done. Per recipe: the pinned commit vs upstream `epoch-1.12.0` (commits and months behind). For jackpot51's `redox` forks of comp, panel and app-library: how many Redox patches each carries and whether they still apply. Rust toolchain and dependency bumps (smithay, iced/libcosmic, wayland-rs). Output: an order of work and an estimate per recipe |
| Rebase all COSMIC recipes to 1.12 | planned | after the sizing; needs a newer Rust toolchain and dependency bumps checked first |
| osd, screenshot, xdg-desktop-portal-cosmic | planned | |
| cosmic-session, greeter, idle, settings-daemon | planned | needs the session services in §3 |
| XWayland | planned | for X11 apps |
| Firefox (Wayland only) | planned | The browser for this desktop; Chrome has no Redox version. `recipes/wip/web/firefox` (Firefox 150 port) is marked "compiled, need testing", but builds for X11 only. GTK 3 already has its Wayland backend in dynamic builds. Steps: Firefox with `cairo-gtk3-wayland-only` and without the X11 dependencies; then test HTTPS pages, input and video; then the JavaScript JIT (off in the recipe). No X11 or XWayland build. Audio needs §3 |

## 3. System services the host relies on

| Item | Status | Notes |
|---|---|---|
| System D-Bus | planned | COSMIC components and portals expect it |
| libinput-equivalent input stack | planned | touchpad gestures, pointer acceleration |
| logind-equivalent seat/session management | planned | |
| PipeWire (audio + screen capture) | planned | |
| Network management (NetworkManager-like, for the applet) | planned | on top of wl-kpid |
| polkit-equivalent privilege prompts | planned | |
| Power profiles / UPower-like battery and power info | planned | |

## 4. Developer tools on Redox

| Item | Status | Notes |
|---|---|---|
| git, ripgrep | done | recipes exist |
| **Native Rust Claude agent** | planned | see below |

### Native Rust Claude agent

A small terminal coding agent for Redox, written from scratch in Rust against
the **public** Claude API (Messages API with tool use), using only the official
documentation. It is not a port of Claude Code: the official CLI needs
Node.js/Bun, which Redox does not have, and leak-derived ports are off the
table for legal and credential-safety reasons.

Scope, first version:
- terminal chat with streaming responses;
- tools: read file, write/edit file, list/search files, run a shell command
  (with a confirm prompt);
- API key read from a root-readable or user-only config file, never logged;
- conversation kept in memory; optional save to a file.

Steps:
1. Check HTTPS works on Redox: a Rust client with rustls (no OpenSSL) and
   webpki roots, tested in QEMU (e1000) and then over Wi-Fi.
2. Pure logic as a host-testable library (request building, SSE stream parsing,
   tool dispatch, edit application), tests first, ≥80% coverage.
3. Thin binary + Redox recipe; cross-compile with the cookbook.
4. Verify end to end in QEMU, then on the Mac Pro.

Depends on: networking on the target (QEMU now; Wi-Fi for bare metal).
Until then, Claude Code on the Linux host can drive Redox over serial or SSH.
