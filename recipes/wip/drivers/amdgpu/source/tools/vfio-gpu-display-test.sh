#!/usr/bin/env bash
# M1a display probe (or M1b modeset) of amdgpud on the Mac Pro's DISPLAY FirePro (0000:06:00.0,
# the boot VGA, with all six DisplayPort outputs, and its HDMI audio 06:00.1:
# one IOMMU group) in a headless Redox VM over VFIO, then gives both back.
# A copy of vfio-gpu-test.sh (same VBIOS/VFCT handling and hand-back) aimed at
# 06:00.0 with the amdgpu-display-test image, which stops amdgpud after M1a
# (/etc/amdgpud/stop-after): it lists the VBIOS connectors, senses HPD and
# reads each connected monitor's DPCD and EDID over DP AUX. Nothing is
# modeset and the memory controller is not touched.
#
# With --stage M1b it boots the amdgpu-display-m1b image instead, which stops
# after M1b: M1a, then a test pattern drawn into VRAM and a modeset of the
# first monitor M1a read (CRTC 0, its UNIPHY, PLL, timing, link training, DP
# video on). The pattern stays up for HOLD seconds (default 30) before the
# hand-back: look at the monitor.
#
# With --stage M1c it boots the amdgpu-display-m1c image: the whole driver,
# with amdgpud as the system's display. Redox's console moves from the VM's
# emulated VGA to the monitor (a dumb buffer in VRAM, a modeset when the
# first framebuffer arrives). The console stays up for HOLD seconds.
# With --stage M1c2 it boots the amdgpu-display-m1c2 image: M1c, then
# `amdgpu-info --kms` shows a tiled test picture (colour bars, a white frame
# and a white diagonal), moves a hardware cursor down the diagonal for 10
# seconds, inverts the colours for 3, waits 25 seconds for the monitor's cable
# to be pulled and put back, then blanks the screen; PASS is "M1c2 RESULT:
# PASS" with all of that seen on the monitor.
# With --stage cosmic it boots the cosmic-amdgpu image (4 CPUs, 8 GiB, an
# emulated USB keyboard and mouse fed from the host's own through evdev, which
# QEMU grabs for the run; INPUT=0 to leave them): the COSMIC desktop on
# amdgpud. No RESULT line: the run ends HOLD (90) seconds after amdgpud scans
# out the compositor's tiled buffer, or after 300 seconds.
# In stage cosmic the guest also gets the host's Broadcom Wi-Fi card: THE HOST
# IS OFFLINE for the run (WIFI=0 leaves the card, and the network, to the
# host). Afterwards the card goes back to Linux's wl and the host's connection
# is brought up again. The network is remembered between runs in the host's
# build/wifi.conf (ssid= and psk= lines, as wl-kpid's wifi.conf; mode 600,
# outside git): it is put into the image for the run, so the guest joins it at
# boot, and taken out again after. A network joined in Settings > Wi-Fi is
# saved there at the hand-back; one forgotten in Settings is not joined again.
# Either way the file before it is kept as build/wifi.conf.prev.
#
#   sudo tools/vfio-gpu-display-test.sh --take-host-display [--stage M1a|M1b|M1c|M1c2|cosmic] [seconds]
#   (seconds: test window, default 120)
#
# THE HOST LOSES ITS SCREEN while this runs: 06:00.0 drives the monitor. Run
# it over SSH, after stopping the desktop (e.g. `sudo systemctl stop
# display-manager`); it refuses while any process holds the card's DRM nodes.
# Afterwards the card goes back to amdgpu (and the framebuffer console is
# rebound); restart the desktop yourself. SI GPUs reset badly: reset methods
# are turned off for the run, but if amdgpu cannot take the card back the
# host has no display until a reboot.
#
# PASS: the run ends with "M1a RESULT: PASS" (a DP sink's DPCD and EDID read);
# for M1b, "M1b RESULT: PASS" (link trained, CRTC counting frames) and the
# monitor shows eight colour bars (white, yellow, cyan, green, magenta, red,
# blue, black) over a grey ramp, inside a white border; for M1c, "M1c RESULT:
# PASS" (CRTC counting frames on a client's framebuffer) and the monitor
# shows Redox's text console.
set -euo pipefail

[ "${1:-}" = --take-host-display ] || {
    sed -n '2,/^set -e/p' "$0" | grep '^#' | sed 's/^# \{0,1\}//' >&2
    echo "refusing to run without --take-host-display" >&2
    exit 1
}
shift
STAGE=M1a
if [ "${1:-}" = --stage ]; then STAGE="${2:-}"; shift 2 || true; fi
case "${STAGE}" in
    M1a) CONFIG=amdgpu-display-test; DONE='amdgpud: M0\+M1a complete|ERROR\].*amdgpud' ;;
    M1b) CONFIG=amdgpu-display-m1b; DONE='amdgpud: M0\+M1a\+M1b complete' ;;
    M1c) CONFIG=amdgpu-display-m1c; DONE='M1c RESULT: |amdgpud: M5a stops serving|FAILED' ;;
    # the client holds its picture itself, then reports
    M1c2) CONFIG=amdgpu-display-m1c2; HOLD="${HOLD:-5}"
        DONE='M1c2 RESULT: |M1c RESULT: FAIL|amdgpud: M5a stops serving|M[2-5][a-c]? step .*FAILED' ;;
    # the desktop: no RESULT line; done when cosmic-comp's (tiled) buffer is
    # scanned out, then HOLD seconds to look at it
    cosmic) CONFIG=cosmic-amdgpu; HOLD="${HOLD:-90}"; DEFAULT_DURATION=300
        VM="-smp 4 -m 8192"; VM_DEV="-device qemu-xhci -device usb-kbd -device usb-mouse"
        WANT_INPUT=1
        DONE='M1c2 scanout: tiled framebuffer|direct GPU scanout unavailable|amdgpud: M5a stops serving|M[2-5][a-c]? step .*FAILED' ;;
    *) echo "--stage takes M1a, M1b, M1c, M1c2 or cosmic, not '${STAGE}'" >&2; exit 1 ;;
esac
VM="${VM:--smp 1 -m 4096}"
DURATION="${1:-${DEFAULT_DURATION:-120}}"
HOLD="${HOLD:-30}"
GPU=0000:06:00.0
FUNCS="0000:06:00.0 0000:06:00.1"
ROOT="$(cd "$(dirname "$0")/../../../../../.." && pwd)"   # redox checkout
IMG="${ROOT}/build/x86_64/${CONFIG}/harddrive.img"
OUT="${ROOT}/build/${CONFIG}"
SERIAL="${OUT}/serial.log"
ROM="${OUT}/vbios.rom"
VFCT="${OUT}/vfct.aml"
GUEST_SLOT=03   # the GPU's device number on the guest's pcie.0 (bus 0, fn 0)
QEMU_PID=""
declare -A HOST_DRIVER RESET_METHOD
VTCONS=""   # framebuffer consoles unbound for the run
HP_UNBOUND=""  # pciehp taken off the slot's port for the run
HP_PORT=""
WIFI_DEV=0000:0d:00.0   # BCM4360 on the Mac Pro 2013
WIFI_TAKEN=""           # the Wi-Fi card is with VFIO
WIFI_IFACE=""
WIFI_CONN=""            # NetworkManager's connection on it before the run
WIFI_ARGS=()
SOUND_DEV=0000:00:1b.0  # the Mac Pro's own sound chip (headphones, line out, speaker)
SOUND_CARD=""           # its ALSA name, while the guest plays through it
SOUND_BEFORE=""         # its Master level before the run
SOUND_ARGS=()
WIFI_CONF="${WIFI_CONF:-${ROOT}/build/wifi.conf}"   # the network to join at boot, if the file is there
WARP_CONF="${WARP_CONF:-${ROOT}/build/warp.json}"   # the VPN's registration (Cloudflare WARP), if the file is there
VPN07_CONF="${VPN07_CONF:-${ROOT}/build/vpn07.json}"   # and the vpn07 account, likewise
WIFI_PRESET=""          # it was put into the image for this run
KLOG_PID=""
GIVEN_BACK=""

say() {
    printf '\033[1;35m[vfio-gpu-display-test]\033[0m %s\n' "$*" 2>/dev/null
    [ -d "${OUT}" ] || return 0
    printf '%s %s\n' "$(date +%T)" "$*" >> "${OUT}/run.log"
    # On the disk before the next step: if that step kills the host, the last
    # line of run.log names it
    sync -d "${OUT}/run.log" 2>/dev/null || true
}
# The kernel's messages during the run, each on the disk as it arrives (the
# journal loses its last minutes when the host dies)
klog_start() {
    : > "${OUT}/kernel.log"
    ( dmesg -W 2>/dev/null | while IFS= read -r l; do
        printf '%s\n' "${l}" >> "${OUT}/kernel.log"
        sync -d "${OUT}/kernel.log" 2>/dev/null || true
    done ) &
    KLOG_PID=$!
}
klog_stop() {
    [ -n "${KLOG_PID}" ] || return 0
    pkill -P "${KLOG_PID}" 2>/dev/null
    kill "${KLOG_PID}" 2>/dev/null
    KLOG_PID=""
}
# Keeps the logs of the run before this one (cosmic-test.sh does the same
# before it empties run.log)
keep_previous_logs() {
    local f
    [ -s "${OUT}/run.log" ] || return 0
    for f in run.log kernel.log serial.log qemu.log; do
        [ -e "${OUT}/$f" ] && cp -f "${OUT}/$f" "${OUT}/$f.prev"
    done
    return 0
}
previous_run_verdict() {   # says so if the run before this one never finished
    [ -s "${OUT}/run.log.prev" ] || return 0
    grep -q 'run complete$' "${OUT}/run.log.prev" && return 0
    say "the run before this one did not finish (the host died or the unit was killed); its last step was:"
    say "  $(tail -n 1 "${OUT}/run.log.prev")"
    say "  its logs: ${OUT}/run.log.prev and kernel.log.prev"
}
die() { say "error: $*"; exit 1; }
sysdev() { echo "/sys/bus/pci/devices/$1"; }
driver_of() { basename "$(readlink "$(sysdev "$1")/driver" 2>/dev/null)" 2>/dev/null || true; }

dri_nodes() {   # /dev/dri nodes of the GPU
    local p
    for p in /dev/dri/by-path/pci-${GPU}-card /dev/dri/by-path/pci-${GPU}-render; do
        [ -e "$p" ] && readlink -f "$p"
    done
}

dump_vbios() {   # the image the host's amdgpu uses, else the PCI ROM
    [ -s "${ROM}" ] && { say "VBIOS: reusing ${ROM}"; return; }
    local dbg
    mount | grep -q ' /sys/kernel/debug ' || mount -t debugfs none /sys/kernel/debug
    for dbg in /sys/kernel/debug/dri/*/; do
        grep -qs "dev=${GPU}" "${dbg}name" && [ -r "${dbg}amdgpu_vbios" ] \
            && cat "${dbg}amdgpu_vbios" > "${ROM}" && break
    done
    # Not bound to amdgpu (vfio-gpu-reserve.sh): the copy in the ACPI VFCT table,
    # which is where amdgpu fetches it from on this machine
    [ -s "${ROM}" ] || vfct_vbios > "${ROM}" || true
    if [ ! -s "${ROM}" ]; then
        echo 1 > "$(sysdev "${GPU}")/rom"
        cat "$(sysdev "${GPU}")/rom" > "${ROM}" 2>/dev/null || true
        echo 0 > "$(sysdev "${GPU}")/rom"
    fi
    [ "$(head -c 2 "${ROM}" | od -An -tx1 | tr -d ' ')" = 55aa ] || { rm -f "${ROM}"; die "no VBIOS (debugfs amdgpu_vbios, ACPI VFCT, PCI ROM)"; }
    say "VBIOS: dumped $(stat -c %s "${ROM}") bytes to ${ROM}"
}

vfct_vbios() {   # prints the VFCT image of ${GPU} (layout as in amdgpu_acpi_vfct_bios)
    [ -r /sys/firmware/acpi/tables/VFCT ] || return 1
    python3 -I - "${GPU}" /sys/firmware/acpi/tables/VFCT <<'PY'
import struct, sys
dom_bus, dev_fn = sys.argv[1].rsplit(":", 1)
bus, (dev, fn) = int(dom_bus.split(":")[1], 16), map(lambda x: int(x, 16), dev_fn.split("."))
t = open(sys.argv[2], "rb").read()
want = int(open(f"/sys/bus/pci/devices/{sys.argv[1]}/device").read(), 16)
off = struct.unpack_from("<I", t, 52)[0]          # VBIOSImageOffset
by_id = None
while off + 28 <= len(t):
    b, d, f, ven, did, _, _, _, n = struct.unpack_from("<IIIHHHHII", t, off)
    if n == 0 or off + 28 + n > len(t):
        break
    img = t[off + 28:off + 28 + n]
    if (b, d, f, ven) == (bus, dev, fn, 0x1002):
        sys.stdout.buffer.write(img); sys.exit(0)
    # This Mac's VFCT has one image, tagged bus 2: amdgpud matches by id too
    if (ven, did) == (0x1002, want) and by_id is None:
        by_id = img
    off += 28 + n
if by_id is not None:
    sys.stdout.buffer.write(by_id); sys.exit(0)
sys.exit(1)
PY
}

guest_vfct() {   # writes ${VFCT}: one image, ${ROM}, for 00:${GUEST_SLOT}.0
    python3 -I - "${ROM}" "${VFCT}" "${GUEST_SLOT}" "$(cat "$(sysdev "${GPU}")/device")" \
        "$(cat "$(sysdev "${GPU}")/subsystem_vendor")" "$(cat "$(sysdev "${GPU}")/subsystem_device")" \
        "$(cat "$(sysdev "${GPU}")/revision")" <<'PY'
import struct, sys
rom_path, out, slot, did, ssvid, ssid, rev = sys.argv[1:]
rom = open(rom_path, "rb").read()
# QEMU takes -acpitable tables up to 65535 bytes, and a 64 KiB ROM does not
# fit: drop trailing 0x00/0xFF padding, keeping whole 512-byte blocks. The
# ROM header still declares the full size, so amdgpud logs checksum BAD.
room = 0xFFFF - 36 - 0x28 - 28
if len(rom) > room:
    end = len(rom.rstrip(b"\x00").rstrip(b"\xff").rstrip(b"\x00"))
    end = (end + 511) & ~511
    if end > room:
        sys.exit(f"VBIOS data ends at {end:#x}: too big for a QEMU ACPI table ({room:#x})")
    print(f"VFCT: VBIOS trimmed from {len(rom):#x} to {end:#x} bytes (padding)", file=sys.stderr)
    rom = rom[:end]
# VFCT_IMAGE_HEADER: bus, device, function, vendor, device, ssvid, ssid, revision, length
image = struct.pack("<IIIHHHHII", 0, int(slot, 16), 0, 0x1002, int(did, 16),
                    int(ssvid, 16), int(ssid, 16), int(rev, 16), len(rom)) + rom
# UEFI_ACPI_VFCT after the ACPI header: UUID, VBIOSImageOffset, Lib1ImageOffset, reserved
body = bytes(16) + struct.pack("<II", 0x4C, 0) + bytes(16) + image
length = 36 + len(body)
header = b"VFCT" + struct.pack("<IBB", length, 1, 0) + b"REDOX " + b"AMDGPUT " \
    + struct.pack("<I", 1) + b"RDOX" + struct.pack("<I", 1)
table = bytearray(header + body)
table[9] = (-sum(table)) & 0xFF
open(out, "wb").write(table)
PY
}

# Lends the host's Wi-Fi card to the guest (unless WIFI=0); see linux-kpi's
# tools/vfio-wifi-test.sh, which tests the driver alone the same way.
wifi_take() {
    [ -e "$(sysdev "${WIFI_DEV}")" ] || { say "Wi-Fi: no PCI device ${WIFI_DEV}: the guest gets no Wi-Fi"; return; }
    WIFI_IFACE="$(ls "$(sysdev "${WIFI_DEV}")/net" 2>/dev/null | head -n 1)" || true
    [ -n "${WIFI_IFACE}" ] || { say "Wi-Fi: ${WIFI_DEV} has no network interface (is wl loaded?): the guest gets no Wi-Fi"; return; }
    WIFI_CONN="$(nmcli -t -f NAME,DEVICE connection show --active 2>/dev/null | sed -n "s/^\(.*\):${WIFI_IFACE}\$/\1/p" | head -n 1)" || true
    say "taking the Wi-Fi card ${WIFI_DEV} (${WIFI_IFACE}${WIFI_CONN:+, \"${WIFI_CONN}\"}): the host is OFFLINE until the hand-back (WIFI=0 to keep the host's network)"
    WIFI_TAKEN=1
    # wl is unbound next: leave the network first, so it is not torn off an
    # associated interface that NetworkManager is using
    nmcli device disconnect "${WIFI_IFACE}" > /dev/null 2>&1 || true
    echo vfio-pci > "$(sysdev "${WIFI_DEV}")/driver_override"
    say "step: unbinding ${WIFI_DEV} from $(driver_of "${WIFI_DEV}")"
    echo "${WIFI_DEV}" > "$(sysdev "${WIFI_DEV}")/driver/unbind"
    say "step: binding ${WIFI_DEV} to vfio-pci"
    echo "${WIFI_DEV}" > /sys/bus/pci/drivers_probe
    [ "$(driver_of "${WIFI_DEV}")" = vfio-pci ] || die "vfio-pci did not bind ${WIFI_DEV}"
    WIFI_ARGS=(-device "vfio-pci,host=${WIFI_DEV}")
}

# Gives the guest a sound card that plays on the host's (unless SOUND=0). The
# host keeps the device; QEMU has it open for the run.
sound_take() {
    local c pcm="" i
    for c in /proc/asound/card[0-9]*; do
        [ "$(readlink -f "/sys/class/sound/${c##*/}/device")" = "$(readlink -f "$(sysdev "${SOUND_DEV}")")" ] || continue
        SOUND_CARD="$(cat "$c/id")"
        pcm="/dev/snd/pcmC${c##*card}D0p"
    done
    [ -n "${SOUND_CARD}" ] || { say "sound: no card at ${SOUND_DEV}: the guest gets no sound"; return; }
    # The host's sound server outlives the desktop, and lets go of the card a few
    # seconds after the last sound
    for i in $(seq 15); do [ -n "$(fuser "${pcm}" 2>/dev/null)" ] || break; sleep 1; done
    [ -z "$(fuser "${pcm}" 2>/dev/null)" ] || say "sound: ${pcm} is still in use on the host: the guest may be silent"
    SOUND_ARGS=(-audiodev "alsa,id=snd,out.dev=plughw:${SOUND_CARD},out.buffer-length=80000,out.period-length=10000"
        -device ich9-intel-hda -device "hda-output,audiodev=snd")
    say "sound: the guest plays on ${SOUND_CARD} (SOUND=0 for none)"
}
# Redox starts at volume 50, which audiod plays 18 dB down: the host's Master goes
# up by as much for the run, so that 50 in Redox is as loud as the host was. Only
# once QEMU has the card: the change wakes the host's sound server, which then
# opens the card itself for a few seconds.
sound_level_up() {
    [ -n "${SOUND_CARD}" ] || return 0
    local level
    level="$(amixer -c "${SOUND_CARD}" cget name='Master Playback Volume' 2>/dev/null | sed -n 's/^ *: values=\([0-9]*\).*/\1/p')" || true
    if [ -n "${level}" ] && amixer -q -c "${SOUND_CARD}" sset Master 18dB+ > /dev/null 2>&1; then SOUND_BEFORE="${level}"; fi
}
sound_give_back() {
    [ -n "${SOUND_BEFORE}" ] || return 0
    amixer -q -c "${SOUND_CARD}" cset name='Master Playback Volume' "${SOUND_BEFORE}" > /dev/null 2>&1 \
        || say "sound: could not set ${SOUND_CARD}'s Master level back to ${SOUND_BEFORE}"
    SOUND_BEFORE=""
}

wl_rebind() {   # wl cannot re-probe a device it was unbound from: reload it
    modprobe -r wl 2>/dev/null
    modprobe wl
    for _ in $(seq 20); do ls "$(sysdev "${WIFI_DEV}")/net" > /dev/null 2>&1 && return 0; sleep 1; done
    return 1
}

# Runs "$@" with the image's filesystem mounted and its path as the last
# argument; fails if the image cannot be mounted
with_image_mounted() {
    local mnt ret=1
    mnt="$(mktemp -d)"
    # redoxfs puts itself in the background once the image is mounted; its
    # daemon is found by the mount point, which no other process has
    timeout 20 "${ROOT}/build/fstools/bin/redoxfs" "${IMG}" "${mnt}" > /dev/null 2>&1
    for _ in $(seq 50); do mountpoint -q "${mnt}" && break; sleep 0.2; done
    if mountpoint -q "${mnt}"; then
        "$@" "${mnt}" && ret=0
        sync
    fi
    image_unmount "${mnt}" || ret=2
    rmdir "${mnt}" 2>/dev/null
    return "${ret}"
}

# Unmounts MNT and waits for the redoxfs daemon behind it to let go of the
# image. Fails (the image may still be open for writing on the host) if
# either does not happen in 15 s.
image_unmount() {
    local mnt="$1"
    for _ in $(seq 15); do
        if mountpoint -q "${mnt}"; then
            fusermount3 -u "${mnt}" 2>/dev/null || fusermount -u "${mnt}" 2>/dev/null || umount "${mnt}" 2>/dev/null
        elif ! pgrep -f "redoxfs ${IMG} ${mnt}" > /dev/null; then
            return 0
        else
            pkill -f "redoxfs ${IMG} ${mnt}"   # a mount that never came up, or a daemon slow to leave
        fi
        sleep 1
    done
    return 1
}

wifi_conf_install() { install -D -m 600 "${WIFI_CONF}" "$1/etc/wl-kpid/wifi.conf"; }
# wifi.conf.new: a network Settings was still joining (its password too)
wifi_conf_remove() { rm -f "$1/etc/wl-kpid/wifi.conf" "$1/etc/wl-kpid/wifi.conf.new"; }

# Whether FILE is a wifi.conf that wl-kpid takes (linux-kpi's wificonf.rs has
# the same rules). Prints nothing: the file has a password in it.
wifi_conf_valid() {
    [ -f "$1" ] && [ ! -L "$1" ] && [ "$(stat -c %s "$1")" -le 4096 ] || return 1
    local LC_ALL=C line ssid="" psk="" has_psk=""   # C: lengths in bytes
    while IFS= read -r line || [ -n "${line}" ]; do
        line="${line%$'\r'}"
        line="${line#"${line%%[![:space:]]*}"}"
        case "${line}" in
            ''|'#'*) ;;
            ssid=*) ssid="${line#ssid=}" ;;
            psk=*) psk="${line#psk=}"; has_psk=1 ;;
            *) return 1 ;;
        esac
    done < "$1"
    [ "${#ssid}" -ge 1 ] && [ "${#ssid}" -le 32 ] || return 1
    [ -z "${has_psk}" ] || { [ "${#psk}" -ge 8 ] && [ "${#psk}" -le 63 ]; }
}
wifi_conf_ssid() { sed -n 's/^[[:space:]]*ssid=//p' "$1" | tail -n 1 | tr -d '\r'; }

# Puts FILE in WIFI_CONF's place, whole or not at all, readable by its owner
# only (the owner of the directory: this runs as root); what was there stays
# as WIFI_CONF.prev
wifi_conf_keep() {
    local dir new
    dir="$(dirname "${WIFI_CONF}")"
    new="$(mktemp "${dir}/.wifi.conf.XXXXXX")" || return 1   # mktemp: mode 600
    if cat "$1" > "${new}" && chown --reference="${dir}" "${new}" \
        && { [ ! -e "${WIFI_CONF}" ] || cp -pf "${WIFI_CONF}" "${WIFI_CONF}.prev"; } \
        && mv -f "${new}" "${WIFI_CONF}"; then
        [ ! -e "${WIFI_CONF}.prev" ] || chmod 600 "${WIFI_CONF}.prev"
        return 0
    fi
    rm -f "${new}"
    return 1
}

# After the run: takes over what the guest did with its network (MNT: the
# image). The host's file is only ever replaced by a valid one, or set aside.
wifi_conf_save() {
    local conf="$1/etc/wl-kpid/wifi.conf"
    if [ ! -e "${conf}" ] && [ ! -L "${conf}" ]; then
        # Gone although it was put there: forgotten in Settings
        if [ -n "${WIFI_PRESET}" ] && [ -e "${WIFI_CONF}" ]; then
            if mv -f "${WIFI_CONF}" "${WIFI_CONF}.prev"; then
                say "the network was forgotten in Settings: the next run joins none (to undo: mv ${WIFI_CONF}.prev ${WIFI_CONF})"
            else
                say "the network was forgotten in Settings, but ${WIFI_CONF} could not be set aside: the next run joins it again"
            fi
        fi
    elif ! wifi_conf_valid "${conf}"; then
        say "the image's Wi-Fi network is not valid: ${WIFI_CONF} is left as it was"
    elif cmp -s "${conf}" "${WIFI_CONF}"; then
        say "Wi-Fi network unchanged"
    elif wifi_conf_keep "${conf}"; then
        say "Wi-Fi network \"$(wifi_conf_ssid "${WIFI_CONF}")\" saved for the next runs in ${WIFI_CONF}"
    else
        say "could not save the Wi-Fi network to ${WIFI_CONF}: join it again in the next run"
    fi
}
wifi_conf_collect() { wifi_conf_save "$1"; wifi_conf_remove "$1"; warp_conf_remove "$1"; }

# The VPN's registration (warpd's tools/warp-register.py makes it) and account
# (tools/vpn07-servers.py) are secrets: they go into the image for the run only,
# as the Wi-Fi password does
warp_conf_install() {
    local conf
    for conf in "${WARP_CONF}" "${VPN07_CONF}"; do
        [ ! -s "${conf}" ] || install -D -m 600 "${conf}" "$1/etc/warpd/$(basename "${conf}")" || return 1
    done
}
warp_conf_remove() { rm -f "$1/etc/warpd/warp.json" "$1/etc/warpd/vpn07.json"; }
warp_preset_in_image() {
    [ -s "${WARP_CONF}" ] || [ -s "${VPN07_CONF}" ] || { say "no ${WARP_CONF} or ${VPN07_CONF}: the VPN cannot be switched on"; return 0; }
    local ret=0
    with_image_mounted warp_conf_install || ret=$?
    case "${ret}" in
        0) say "VPN registration and account set in the image from ${WARP_CONF%/*}" ;;
        2) say "${IMG} is still mounted on the host: not starting the guest on it"; return 1 ;;
        *) say "could not put the VPN's registration and account into ${IMG}: the VPN cannot be switched on" ;;
    esac
}

# A network kept on the host (WIFI_CONF, wl-kpid's wifi.conf format: ssid=
# and psk= lines) goes into the image for the run, so the guest joins it at
# boot with nothing typed. The file stays on the host only: it is outside
# git, and the image's copy is removed again at the hand-back.
wifi_preset_in_image() {
    [ -s "${WIFI_CONF}" ] || { say "no ${WIFI_CONF}: join a network from Settings > Wi-Fi (it is remembered)"; return 0; }
    local ret=0
    with_image_mounted wifi_conf_install || ret=$?
    case "${ret}" in
        0) WIFI_PRESET=1; say "Wi-Fi network \"$(wifi_conf_ssid "${WIFI_CONF}")\" set in the image from ${WIFI_CONF}" ;;
        2) say "${IMG} is still mounted on the host: not starting the guest on it"; return 1 ;;
        *) say "could not put ${WIFI_CONF} into ${IMG}: join a network from Settings > Wi-Fi" ;;
    esac
}

# The network in the image (preset, or saved by Settings) carries its
# password: keep it on the host for the next run, and take it out
wifi_forget_in_image() {
    if with_image_mounted wifi_conf_collect; then
        say "Wi-Fi network, VPN registration and account removed from the image"
    else
        say "could not mount ${IMG}: a Wi-Fi network (with its password) and the VPN's registration and account may still be in it"
    fi
}

wifi_give_back() {
    [ -n "${WIFI_TAKEN}" ] || return
    wifi_forget_in_image   # first, so the password is gone even if the rest hangs
    say "giving the Wi-Fi card ${WIFI_DEV} back to Linux"
    echo > "$(sysdev "${WIFI_DEV}")/driver_override"
    [ -e "$(sysdev "${WIFI_DEV}")/driver" ] && echo "${WIFI_DEV}" > "$(sysdev "${WIFI_DEV}")/driver/unbind"
    if ! wl_rebind; then
        say "wl did not bind: removing and rescanning ${WIFI_DEV}"
        modprobe -r wl 2>/dev/null
        echo 1 > "$(sysdev "${WIFI_DEV}")/remove"
        sleep 1
        echo 1 > /sys/bus/pci/rescan
        wl_rebind || say "wl still not bound"
    fi
    for _ in $(seq 30); do ip link show "${WIFI_IFACE}" > /dev/null 2>&1 && break; sleep 1; done
    [ -z "${WIFI_CONN}" ] || nmcli connection up "${WIFI_CONN}" > /dev/null 2>&1
    for _ in $(seq 30); do ping -c 1 -W 2 1.1.1.1 > /dev/null 2>&1 && break; sleep 1; done
    if ping -c 1 -W 2 1.1.1.1 > /dev/null 2>&1; then say "host is back online"; else say "host still offline: reboot to recover"; fi
}

finish() {   # the EXIT trap: the hand-back, once
    [ -z "${GIVEN_BACK}" ] || return 0
    GIVEN_BACK=1
    trap '' INT TERM   # a second signal must not cut the hand-back short
    give_back
    say "run complete"
    klog_stop
}

give_back() {
    set +e
    say "giving ${FUNCS} back to Linux"
    [ -n "${QEMU_PID}" ] && kill "${QEMU_PID}" 2>/dev/null && sleep 2 && kill -9 "${QEMU_PID}" 2>/dev/null
    sound_give_back
    wifi_give_back
    local f gone=""
    # A failed reset can drop the card off the bus (pciehp "Card not present")
    for f in ${FUNCS}; do
        [ -e "$(sysdev "$f")" ] || gone="${gone} $f"
    done
    if [ -n "${gone}" ]; then
        say "${gone# } gone from the bus: rescanning"; echo 1 > /sys/bus/pci/rescan; sleep 2
    fi
    for f in ${FUNCS}; do
        [ -e "$(sysdev "$f")" ] || continue
        # A rescanned function is new and already has its default reset methods
        case "${gone}" in
            *"$f"*) ;;
            *) [ -z "${RESET_METHOD[$f]:-}" ] || echo "${RESET_METHOD[$f]}" > "$(sysdev "$f")/reset_method" ;;
        esac
        # A function reserved for tests (vfio-gpu-reserve.sh) stays with vfio-pci
        [ "${HOST_DRIVER[$f]}" = vfio-pci ] && continue
        echo > "$(sysdev "$f")/driver_override"
        [ "$(driver_of "$f")" = vfio-pci ] && echo "$f" > /sys/bus/pci/drivers/vfio-pci/unbind
        echo "$f" > /sys/bus/pci/drivers_probe
    done
    sleep 3
    if [ -n "${HP_UNBOUND}" ]; then
        echo "${HP_PORT}" > /sys/bus/pci_express/drivers/pciehp/bind && say "pciehp back on ${HP_PORT}"
    fi
    local bad=""
    for f in ${FUNCS}; do
        [ "$(driver_of "$f")" = "${HOST_DRIVER[$f]}" ] || bad="${bad} $f($(driver_of "$f"))"
    done
    if [ -z "${bad}" ] && [ "${HOST_DRIVER[${GPU}]}" = vfio-pci ]; then
        say "the GPU stays reserved for tests (vfio-pci); the other functions are back"
    elif [ -z "${bad}" ] && [ -n "$(dri_nodes)" ]; then
        say "host drivers are back (${HOST_DRIVER[${GPU}]}: $(dri_nodes | tr '\n' ' '))"
    else
        say "not back:${bad:- no DRM nodes}. SI GPUs often do not reset: reboot to recover"
    fi
    # Without a framebuffer (amdgpu makes none when it finds no monitor) binding the
    # console crashes the kernel: NULL pointer in fbcon_cursor, 2026-12-22
    if [ -n "$(cat /proc/fb 2>/dev/null)" ]; then
        for v in ${VTCONS}; do echo 1 > "$v/bind" 2>/dev/null || true; done
    elif [ -n "${VTCONS}" ]; then
        say "no framebuffer (no monitor found?): the text console stays off"
    fi
    chown -R "${SUDO_UID:-0}:${SUDO_GID:-0}" "${OUT}"
    say "serial log: ${SERIAL}"
    grep -aE 'amdgpu|panicked' "${SERIAL}" | tail -n 100 || true
    local verdict
    if [ "${STAGE}" = cosmic ]; then
        grep -a -F '[wayland.log]' "${SERIAL}" | tail -n 60 || true
        if grep -qa 'M1c2 scanout: tiled framebuffer' "${SERIAL}"; then
            say "cosmic: amdgpud scanned out a tiled (GPU) framebuffer; what was on the monitor decides"
        else
            say "cosmic: no tiled framebuffer was scanned out (see the [wayland.log] lines)"
        fi
        return
    fi
    verdict="$(grep -aoE "${STAGE} RESULT: [A-Z]+.*" "${SERIAL}" | tail -n 1 | tr -d '\r')"
    case "${verdict}" in
        "${STAGE} RESULT: PASS"*) say "PASS: ${verdict}" ;;
        "") say "FAIL: no ${STAGE} RESULT line" ;;
        *) say "FAIL: ${verdict}" ;;
    esac
    say "restart the desktop yourself if you stopped it (e.g. sudo systemctl start display-manager)"
}

[ "$(id -u)" = 0 ] || die "run with sudo"
mkdir -p "${OUT}"
for f in ${FUNCS}; do [ -e "$(sysdev "$f")" ] || die "no PCI device $f"; done
[ "${DURATION}" = 0 ] || [ -e "${IMG}" ] || die "no image ${IMG} (make image CONFIG_NAME=${CONFIG})"
pgrep -f "file=${IMG}" > /dev/null && die "a VM is using ${IMG}; stop it first"
users=$(fuser $(dri_nodes) 2>&1 | tr -s ' ' || true)
[ -z "$(fuser $(dri_nodes) 2>/dev/null)" ] || die "processes use the display GPU ($(dri_nodes | tr '\n' ' ')):${users}. Stop the desktop first (over SSH: sudo systemctl stop display-manager)"

keep_previous_logs
: > "${OUT}/run.log"
: > "${SERIAL}"
previous_run_verdict
for f in ${FUNCS}; do HOST_DRIVER[$f]="$(driver_of "$f")"; done
say "host drivers: ${GPU} ${HOST_DRIVER[${GPU}]:-none}, 0000:06:00.1 ${HOST_DRIVER[0000:06:00.1]:-none}"
say "stage ${STAGE}: taking the host's display GPU ${GPU}: the host screen goes dark until the hand-back"
[ "${DURATION}" = 0 ] || { dump_vbios; guest_vfct; say "VFCT for guest 00:${GUEST_SLOT}.0: ${VFCT}"; }
trap '' HUP
# A signal ends the run through the EXIT trap. (With give_back as the signal's
# own trap the script went on after it and handed back two or three times.)
trap finish EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
klog_start
# The steps below can take the host down with them: nothing unwritten is lost
sync

# No interrupt remapping on the Mac Pro's IOMMU (see vfio-wifi-test.sh)
modprobe vfio_iommu_type1 allow_unsafe_interrupts=1
echo 1 > /sys/module/vfio_iommu_type1/parameters/allow_unsafe_interrupts
modprobe vfio-pci
# QEMU resets the card's bus when it opens the device, whatever the reset
# methods say. pciehp on the slot's port takes the link going down for the
# card being pulled: it marks the functions disconnected and asks QEMU to let
# go (dmesg: "Slot(5-3): Link Down", "Relaying device request to user"). The
# VM keeps running, but the host then drops configuration writes to the card,
# so the MSI the guest enables never reaches it: no interrupt arrives (M3's
# dma-trap step). Take pciehp off the port for the run.
HP_PORT="$(basename "$(dirname "$(readlink -f "$(sysdev "${GPU}")")")"):pcie004"
if [ -e "/sys/bus/pci_express/drivers/pciehp/${HP_PORT}" ]; then
    say "step: taking pciehp off ${HP_PORT}"
    echo "${HP_PORT}" > /sys/bus/pci_express/drivers/pciehp/unbind && HP_UNBOUND=1
    say "pciehp off ${HP_PORT} for the run"
fi
# vfio-pci resets the functions when QEMU opens them. On this slot the bus
# reset makes pciehp see a power fault and remove the card (dmesg: "Slot(3-3):
# Power fault ... Card not present"), so turn resets off for the test.
for f in ${FUNCS}; do
    RESET_METHOD[$f]="$(cat "$(sysdev "$f")/reset_method" 2>/dev/null || true)"
    [ -z "${RESET_METHOD[$f]}" ] || echo > "$(sysdev "$f")/reset_method"
done
# The framebuffer console sits on amdgpu's fbdev: unbind it first
say "step: unbinding the framebuffer console"
for v in /sys/class/vtconsole/vtcon*; do
    grep -qs "frame buffer" "$v/name" && [ "$(cat "$v/bind")" = 1 ] \
        && echo 0 > "$v/bind" && VTCONS="${VTCONS} $v"
done
for f in ${FUNCS}; do
    echo vfio-pci > "$(sysdev "$f")/driver_override"
    if [ -e "$(sysdev "$f")/driver" ]; then
        say "step: unbinding $f from $(driver_of "$f")"
        echo "$f" > "$(sysdev "$f")/driver/unbind"
    fi
    say "step: binding $f to vfio-pci"
    echo "$f" > /sys/bus/pci/drivers_probe
    [ "$(driver_of "$f")" = vfio-pci ] || die "vfio-pci did not bind $f"
done
say "VFIO has ${FUNCS}"

if [ "${STAGE}" = cosmic ] && [ "${WIFI:-1}" != 0 ]; then wifi_take; fi
[ -z "${WIFI_TAKEN}" ] || { wifi_preset_in_image && warp_preset_in_image; } || exit 1   # the EXIT trap hands the cards back

if [ "${DURATION}" = 0 ]; then say "hand-back test: no VM"; sleep 3; exit 0; fi

# The host's keyboards and mice for the guest (stage cosmic): QEMU reads their
# evdev nodes and feeds its emulated USB keyboard and mouse. It grabs them, so
# the host gets no input from them until QEMU exits (both Ctrl keys together
# toggle the grab). INPUT=0 leaves them alone.
host_input() {
    local n=0 dev seen=" " real
    for dev in /dev/input/by-id/*-event-kbd /dev/input/by-id/*-event-mouse; do
        [ -e "${dev}" ] || continue
        real="$(readlink -f "${dev}")"
        case "${seen}" in *" ${real} "*) continue ;; esac
        seen="${seen}${real} "
        case "${dev}" in
            *-event-kbd) INPUT_ARGS+=(-object "input-linux,id=in${n},evdev=${dev},grab_all=on,repeat=on") ;;
            *) INPUT_ARGS+=(-object "input-linux,id=in${n},evdev=${dev}") ;;
        esac
        say "input for the guest: ${dev##*/}"
        n=$((n + 1))
    done
    [ "${n}" != 0 ] || say "no keyboard or mouse under /dev/input/by-id: the guest gets no input"
}
INPUT_ARGS=()
if [ -n "${WANT_INPUT:-}" ] && [ "${INPUT:-1}" != 0 ]; then host_input; fi

# HOLD seconds to look at (or use) the guest; over at once if QEMU exits.
hold() {
    local i
    for i in $(seq "${HOLD}"); do
        kill -0 "${QEMU_PID}" 2>/dev/null || { say "QEMU exited"; return; }
        sleep 1
    done
}

if [ "${STAGE}" = cosmic ] && [ "${SOUND:-1}" != 0 ]; then sound_take; fi

say "step: starting QEMU (it resets the buses of the cards it opens)"
qemu-system-x86_64 -name "redox amdgpu test" -machine q35 -enable-kvm -cpu host ${VM} \
    -bios /usr/share/ovmf/OVMF.fd -serial "file:${SERIAL}" -display none -vga std -nic none \
    -drive "file=${IMG},format=raw,if=none,id=drv0" -device nvme,drive=drv0,serial=NVME_SERIAL \
    -monitor "unix:${OUT}/monitor.sock,server,nowait" \
    -acpitable "file=${VFCT}" \
    -device "vfio-pci,host=${GPU},bus=pcie.0,addr=${GUEST_SLOT}.0,romfile=${ROM}" ${VM_DEV:-} "${INPUT_ARGS[@]}" "${WIFI_ARGS[@]}" "${SOUND_ARGS[@]}" > "${OUT}/qemu.log" 2>&1 &
QEMU_PID=$!
sleep 3
if kill -0 "${QEMU_PID}" 2>/dev/null; then say "QEMU is up and has the cards"; sound_level_up; fi
menu_done=""
for _ in $(seq "${DURATION}"); do
    kill -0 "${QEMU_PID}" 2>/dev/null || break
    # The bootloader's resolution menu has no timeout: take the default
    if [ -z "${menu_done}" ] && grep -qa 'Arrow keys and enter select mode' "${SERIAL}"; then
        sleep 1
        echo "sendkey ret" | socat - "UNIX-CONNECT:${OUT}/monitor.sock" > /dev/null 2>&1
        menu_done=1
        say "bootloader menu: pressed Enter"
    fi
    # Done when amdgpud stops after the stage, or panicked
    if grep -qaE "${DONE}|amdgpu.*panicked" "${SERIAL}"; then
        if [ "${STAGE}" = cosmic ]; then
            say "cosmic: $(grep -aoE "${DONE}" "${SERIAL}" | head -n 1). The desktop is yours for ${HOLD} s (HOLD=seconds for longer)"
            hold
        elif [ "${STAGE}" != M1a ]; then
            say "${STAGE} done: $(grep -aoE "${STAGE} RESULT: [A-Z]+" "${SERIAL}" | tail -n 1). Look at the monitor; handing back in ${HOLD} s"
            sleep "${HOLD}"
        else
            sleep 3
        fi
        break
    fi
    sleep 1
done
if kill -0 "${QEMU_PID}" 2>/dev/null; then
    say "test window over"
else
    rc=0; wait "${QEMU_PID}" || rc=$?; QEMU_PID=""
    say "QEMU exited early (status ${rc}); its output:"
    while IFS= read -r l; do say "  qemu: ${l}"; done < "${OUT}/qemu.log"
fi
