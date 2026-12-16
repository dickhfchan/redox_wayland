#!/usr/bin/env bash
# The COSMIC desktop with amdgpud (config/x86_64/cosmic-amdgpu.toml) on the
# Mac Pro's spare FirePro (0000:02:00.0 and its HDMI audio 02:00.1) over
# VFIO, in a QEMU window; the GPU goes back to Linux when the window closes
# or the time is up. A copy of vfio-gpu-test.sh (same VBIOS/VFCT handling
# and hand-back) with the cosmic-amdgpu image, a window, more CPUs and
# memory, and no stop at amdgpu-info's result: it is only reported.
#
#   sudo tools/vfio-gpu-cosmic.sh [seconds]   (default 900; 0 = hand-back test only)
#
# The screen is QEMU's std VGA (vesad); amdgpud is the render node. Logs:
# build/cosmic-amdgpu/serial.log ("[amdgpu-info] RESULT: PASS|FAIL" comes a
# minute or so after boot). SI GPUs reset badly: if Linux cannot take the
# card back, reboot.
set -euo pipefail

DURATION="${1:-900}"
GPU=0000:02:00.0
FUNCS="0000:02:00.0 0000:02:00.1"
ROOT="$(cd "$(dirname "$0")/../../../../../.." && pwd)"   # redox checkout
IMG="${ROOT}/build/x86_64/cosmic-amdgpu/harddrive.img"
OUT="${ROOT}/build/cosmic-amdgpu"
SERIAL="${OUT}/serial.log"
ROM="${OUT}/vbios.rom"
VFCT="${OUT}/vfct.aml"
GUEST_SLOT=03   # the GPU's device number on the guest's pcie.0 (bus 0, fn 0)
QEMU_PID=""
declare -A HOST_DRIVER RESET_METHOD

say() {
    printf '\033[1;35m[vfio-gpu-cosmic]\033[0m %s\n' "$*" 2>/dev/null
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
    # The headless test's dump is the same card's
    [ -s "${ROM}" ] || [ ! -s "${ROOT}/build/amdgpu-test/vbios.rom" ] \
        || cp "${ROOT}/build/amdgpu-test/vbios.rom" "${ROM}"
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
off = struct.unpack_from("<I", t, 52)[0]          # VBIOSImageOffset
while off + 28 <= len(t):
    b, d, f, ven, did, _, _, _, n = struct.unpack_from("<IIIHHHHII", t, off)
    if n == 0 or off + 28 + n > len(t):
        break
    if (b, d, f, ven) == (bus, dev, fn, 0x1002):
        sys.stdout.buffer.write(t[off + 28:off + 28 + n]); sys.exit(0)
    off += 28 + n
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
    chown -R "${SUDO_UID:-0}:${SUDO_GID:-0}" "${OUT}"
    say "serial log: ${SERIAL}"
    grep -aE 'amdgpu|panicked|cosmic-comp' "${SERIAL}" | tail -n 100 || true
}

[ "$(id -u)" = 0 ] || die "run with sudo"
mkdir -p "${OUT}"
for f in ${FUNCS}; do [ -e "$(sysdev "$f")" ] || die "no PCI device $f"; done
[ "${DURATION}" = 0 ] || [ -e "${IMG}" ] || die "no image ${IMG} (make image CONFIG_NAME=cosmic-amdgpu)"
pgrep -f "file=${IMG}" > /dev/null && die "a VM is using ${IMG}; stop it first"
users=$(fuser $(dri_nodes) 2>&1 | tr -s ' ' || true)
[ -z "$(fuser $(dri_nodes) 2>/dev/null)" ] || die "processes use the GPU ($(dri_nodes | tr '\n' ' ')):${users}. The desktop opens every GPU: reserve this one with 'sudo $(dirname "$0")/vfio-gpu-reserve.sh' and reboot"

mkdir -p "${OUT}"
: > "${OUT}/run.log"
: > "${SERIAL}"
for f in ${FUNCS}; do HOST_DRIVER[$f]="$(driver_of "$f")"; done
say "host drivers: ${GPU} ${HOST_DRIVER[${GPU}]:-none}, 0000:02:00.1 ${HOST_DRIVER[0000:02:00.1]:-none}"
[ "${DURATION}" = 0 ] || { dump_vbios; guest_vfct; say "VFCT for guest 00:${GUEST_SLOT}.0: ${VFCT}"; }
trap '' HUP
trap give_back EXIT INT TERM

# No interrupt remapping on the Mac Pro's IOMMU (see vfio-wifi-test.sh)
modprobe vfio_iommu_type1 allow_unsafe_interrupts=1
echo 1 > /sys/module/vfio_iommu_type1/parameters/allow_unsafe_interrupts
modprobe vfio-pci
# vfio-pci resets the functions when QEMU opens them. On this slot the bus
# reset makes pciehp see a power fault and remove the card (dmesg: "Slot(3-3):
# Power fault ... Card not present"), so turn resets off for the test.
for f in ${FUNCS}; do
    RESET_METHOD[$f]="$(cat "$(sysdev "$f")/reset_method" 2>/dev/null || true)"
    [ -z "${RESET_METHOD[$f]}" ] || echo > "$(sysdev "$f")/reset_method"
done
for f in ${FUNCS}; do
    echo vfio-pci > "$(sysdev "$f")/driver_override"
    [ -e "$(sysdev "$f")/driver" ] && echo "$f" > "$(sysdev "$f")/driver/unbind"
    echo "$f" > /sys/bus/pci/drivers_probe
    [ "$(driver_of "$f")" = vfio-pci ] || die "vfio-pci did not bind $f"
done
say "VFIO has ${FUNCS}"

if [ "${DURATION}" = 0 ]; then say "hand-back test: no VM"; sleep 3; exit 0; fi

# The VM's display is QEMU's std VGA (vesad) in a window; root's X/Wayland
# session needs the caller's display variables (sudo -E, or xhost +local:).
qemu-system-x86_64 -name "redox cosmic amdgpu" -machine q35 -enable-kvm -cpu host -smp 4 -m 8192 \
    -bios /usr/share/ovmf/OVMF.fd -serial "file:${SERIAL}" -display gtk -vga std -nic none \
    -device qemu-xhci -device usb-kbd -device usb-tablet \
    -drive "file=${IMG},format=raw,if=none,id=drv0" -device nvme,drive=drv0,serial=NVME_SERIAL \
    -monitor "unix:${OUT}/monitor.sock,server,nowait" \
    -acpitable "file=${VFCT}" \
    -device "vfio-pci,host=${GPU},bus=pcie.0,addr=${GUEST_SLOT}.0,romfile=${ROM}" > "${OUT}/qemu.log" 2>&1 &
QEMU_PID=$!
menu_done=""
result_done=""
for _ in $(seq "${DURATION}"); do
    kill -0 "${QEMU_PID}" 2>/dev/null || break
    # The bootloader's resolution menu has no timeout: take the default
    if [ -z "${menu_done}" ] && grep -qa 'Arrow keys and enter select mode' "${SERIAL}"; then
        sleep 1
        echo "sendkey ret" | socat - "UNIX-CONNECT:${OUT}/monitor.sock" > /dev/null 2>&1
        menu_done=1
        say "bootloader menu: pressed Enter"
    fi
    # Report the render node checks once; the desktop keeps running
    if [ -z "${result_done}" ] && grep -qa '\[amdgpu-info\] RESULT' "${SERIAL}"; then
        result_done=1
        say "$(grep -a '\[amdgpu-info\] RESULT' "${SERIAL}" | tail -n 1 | tr -d '\r')"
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
