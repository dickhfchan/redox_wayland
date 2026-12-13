# Roadmap: Redox + COSMIC on the Mac Pro 2013

Goal: on the bare-metal Mac Pro (MacPro6,1), the latest COSMIC desktop and an
environment that works like the Pop!_OS host it replaces. Reference
point: the host runs COSMIC 1.12; the Redox COSMIC is pinned around 1.0.x
(Feb 2026).

Status keys: **done**, **in progress**, **planned**, **blocked** (with why).

## 1. Platform: boot and drivers

| Item | Status | Notes |
|---|---|---|
| Boot hang (xhcid single-threaded scheme) | in progress | `recipes/core/base/redox-xhcid-endpoint-workers.patch`; 8/18 → 2/18 hangs in QEMU, last cause being traced |
| PCI BAR sizing under VFIO | done | `redox-pcid-bar-sizing.patch` |
| Wi-Fi: BCM4360 via linux-kpi + `wl` blob | in progress | attaches and scans; WPA2 join not working yet (own supplicant, TKIP group key) |
| GPU: native Rust amdgpu (Pitcairn, SI) | in progress | branch `amdgpu`; M0+M2 waiting on a VFIO hardware run; M1 display logic written |
| GPU acceleration in Mesa (radeonsi) | blocked | needs LLVM with the AMDGPU target, or a newer Mesa (user decision) |
| Audio (HDMI / internal) | planned | |
| Bluetooth | planned | |
| Power: suspend, fan, CPU frequency | planned | |

## 2. COSMIC desktop: catch up to the host (1.12)

| Item | Status | Notes |
|---|---|---|
| comp, panel, launcher, app-library, workspaces, bg, notifications | done (1.0.x) | |
| files, term, edit | done (1.0.x) | |
| settings | partial | |
| Rebase all COSMIC recipes to 1.12 | planned | needs a newer Rust toolchain and dependency bumps checked first |
| osd, screenshot, xdg-desktop-portal-cosmic | planned | |
| cosmic-session, greeter, idle, settings-daemon | planned | needs the session services in §3 |
| XWayland | planned | for X11 apps |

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
