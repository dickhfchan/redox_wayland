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

say() {
    printf '\033[1;35m[vfio-gpu-display-test]\033[0m %s\n' "$*" 2>/dev/null
    [ -d "${OUT}" ] && printf '%s %s\n' "$(date +%T)" "$*" >> "${OUT}/run.log"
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

give_back() {
    set +e
    say "giving ${FUNCS} back to Linux"
    [ -n "${QEMU_PID}" ] && kill "${QEMU_PID}" 2>/dev/null && sleep 2 && kill -9 "${QEMU_PID}" 2>/dev/null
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
    for v in ${VTCONS}; do echo 1 > "$v/bind" 2>/dev/null || true; done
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

mkdir -p "${OUT}"
: > "${OUT}/run.log"
: > "${SERIAL}"
for f in ${FUNCS}; do HOST_DRIVER[$f]="$(driver_of "$f")"; done
say "host drivers: ${GPU} ${HOST_DRIVER[${GPU}]:-none}, 0000:06:00.1 ${HOST_DRIVER[0000:06:00.1]:-none}"
say "stage ${STAGE}: taking the host's display GPU ${GPU}: the host screen goes dark until the hand-back"
[ "${DURATION}" = 0 ] || { dump_vbios; guest_vfct; say "VFCT for guest 00:${GUEST_SLOT}.0: ${VFCT}"; }
trap '' HUP
trap give_back EXIT INT TERM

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
for v in /sys/class/vtconsole/vtcon*; do
    grep -qs "frame buffer" "$v/name" && [ "$(cat "$v/bind")" = 1 ] \
        && echo 0 > "$v/bind" && VTCONS="${VTCONS} $v"
done
for f in ${FUNCS}; do
    echo vfio-pci > "$(sysdev "$f")/driver_override"
    [ -e "$(sysdev "$f")/driver" ] && echo "$f" > "$(sysdev "$f")/driver/unbind"
    echo "$f" > /sys/bus/pci/drivers_probe
    [ "$(driver_of "$f")" = vfio-pci ] || die "vfio-pci did not bind $f"
done
say "VFIO has ${FUNCS}"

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

qemu-system-x86_64 -name "redox amdgpu test" -machine q35 -enable-kvm -cpu host ${VM} \
    -bios /usr/share/ovmf/OVMF.fd -serial "file:${SERIAL}" -display none -vga std -nic none \
    -drive "file=${IMG},format=raw,if=none,id=drv0" -device nvme,drive=drv0,serial=NVME_SERIAL \
    -monitor "unix:${OUT}/monitor.sock,server,nowait" \
    -acpitable "file=${VFCT}" \
    -device "vfio-pci,host=${GPU},bus=pcie.0,addr=${GUEST_SLOT}.0,romfile=${ROM}" ${VM_DEV:-} "${INPUT_ARGS[@]}" > "${OUT}/qemu.log" 2>&1 &
QEMU_PID=$!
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
