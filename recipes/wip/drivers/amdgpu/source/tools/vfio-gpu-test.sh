#!/usr/bin/env bash
# Timed hardware test of amdgpud: lends the Mac Pro's headless FirePro
# (Pitcairn, 0000:02:00.0, and its HDMI audio 02:00.1: one IOMMU group) to a
# headless Redox VM over VFIO, then gives both back to Linux.
#
#   sudo tools/vfio-gpu-test.sh [seconds]     (default 120; 0 = hand-back test only)
#
# The host keeps its display (06:00.0) and network. The VBIOS the host's
# amdgpu loaded (from ACPI VFCT; QEMU has no VFCT) is dumped once to
# build/amdgpu-test/vbios.rom and given to the VM as the card's option ROM.
# SI GPUs reset badly: if Linux cannot take the card back, reboot.
set -euo pipefail

DURATION="${1:-120}"
GPU=0000:02:00.0
FUNCS="0000:02:00.0 0000:02:00.1"
ROOT="$(cd "$(dirname "$0")/../../../../../.." && pwd)"   # redox checkout
IMG="${ROOT}/build/x86_64/amdgpu-test/harddrive.img"
OUT="${ROOT}/build/amdgpu-test"
SERIAL="${OUT}/serial.log"
ROM="${OUT}/vbios.rom"
QEMU_PID=""
declare -A HOST_DRIVER

say() {
    printf '\033[1;35m[vfio-gpu-test]\033[0m %s\n' "$*" 2>/dev/null
    printf '%s %s\n' "$(date +%T)" "$*" >> "${OUT}/run.log" 2>/dev/null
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
    if [ ! -s "${ROM}" ]; then
        echo 1 > "$(sysdev "${GPU}")/rom"
        cat "$(sysdev "${GPU}")/rom" > "${ROM}" 2>/dev/null || true
        echo 0 > "$(sysdev "${GPU}")/rom"
    fi
    [ "$(head -c 2 "${ROM}" | od -An -tx1 | tr -d ' ')" = 55aa ] || { rm -f "${ROM}"; die "no VBIOS (debugfs amdgpu_vbios, PCI ROM)"; }
    say "VBIOS: dumped $(stat -c %s "${ROM}") bytes to ${ROM}"
}

give_back() {
    set +e
    say "giving ${FUNCS} back to Linux"
    [ -n "${QEMU_PID}" ] && kill "${QEMU_PID}" 2>/dev/null && sleep 2 && kill -9 "${QEMU_PID}" 2>/dev/null
    local f
    for f in ${FUNCS}; do
        echo > "$(sysdev "$f")/driver_override"
        [ "$(driver_of "$f")" = vfio-pci ] && echo "$f" > /sys/bus/pci/drivers/vfio-pci/unbind
        echo "$f" > /sys/bus/pci/drivers_probe
    done
    sleep 3
    local bad=""
    for f in ${FUNCS}; do
        [ "$(driver_of "$f")" = "${HOST_DRIVER[$f]}" ] || bad="${bad} $f($(driver_of "$f"))"
    done
    if [ -z "${bad}" ] && [ -n "$(dri_nodes)" ]; then
        say "host drivers are back (${HOST_DRIVER[${GPU}]}: $(dri_nodes | tr '\n' ' '))"
    else
        say "not back:${bad:- no DRM nodes}. SI GPUs often do not reset: reboot to recover"
    fi
    chown -R "${SUDO_UID:-0}:${SUDO_GID:-0}" "${OUT}"
    say "serial log: ${SERIAL}"
    grep -aE 'amdgpu|panicked' "${SERIAL}" | tail -n 100 || true
}

[ "$(id -u)" = 0 ] || die "run with sudo"
for f in ${FUNCS}; do [ -e "$(sysdev "$f")" ] || die "no PCI device $f"; done
[ "${DURATION}" = 0 ] || [ -e "${IMG}" ] || die "no image ${IMG} (make image CONFIG_NAME=amdgpu-test)"
pgrep -f "file=${IMG}" > /dev/null && die "a VM is using ${IMG}; stop it first"
users=$(fuser $(dri_nodes) 2>&1 | tr -s ' ' || true)
[ -z "$(fuser $(dri_nodes) 2>/dev/null)" ] || die "processes use the GPU ($(dri_nodes | tr '\n' ' ')):${users}; close them first"

mkdir -p "${OUT}"
: > "${OUT}/run.log"
: > "${SERIAL}"
for f in ${FUNCS}; do HOST_DRIVER[$f]="$(driver_of "$f")"; done
say "host drivers: ${GPU} ${HOST_DRIVER[${GPU}]:-none}, 0000:02:00.1 ${HOST_DRIVER[0000:02:00.1]:-none}"
[ "${DURATION}" = 0 ] || dump_vbios
trap '' HUP
trap give_back EXIT INT TERM

# No interrupt remapping on the Mac Pro's IOMMU (see vfio-wifi-test.sh)
modprobe vfio_iommu_type1 allow_unsafe_interrupts=1
echo 1 > /sys/module/vfio_iommu_type1/parameters/allow_unsafe_interrupts
modprobe vfio-pci
for f in ${FUNCS}; do
    echo vfio-pci > "$(sysdev "$f")/driver_override"
    [ -e "$(sysdev "$f")/driver" ] && echo "$f" > "$(sysdev "$f")/driver/unbind"
    echo "$f" > /sys/bus/pci/drivers_probe
    [ "$(driver_of "$f")" = vfio-pci ] || die "vfio-pci did not bind $f"
done
say "VFIO has ${FUNCS}"

if [ "${DURATION}" = 0 ]; then say "hand-back test: no VM"; sleep 3; exit 0; fi

qemu-system-x86_64 -name "redox amdgpu test" -machine q35 -enable-kvm -cpu host -smp 4 -m 4096 \
    -bios /usr/share/ovmf/OVMF.fd -serial "file:${SERIAL}" -display none -vga std -nic none \
    -drive "file=${IMG},format=raw,if=none,id=drv0" -device nvme,drive=drv0,serial=NVME_SERIAL \
    -monitor "unix:${OUT}/monitor.sock,server,nowait" \
    -device "vfio-pci,host=${GPU},romfile=${ROM}" > "${OUT}/qemu.log" 2>&1 &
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
    # amdgpud ends M0+M2 by exiting: done, failed, or panicked
    grep -qaE 'amdgpud: M0\+M2 complete|ERROR\].*amdgpud|amdgpu.*panicked' "${SERIAL}" && { sleep 3; break; }
    sleep 1
done
if kill -0 "${QEMU_PID}" 2>/dev/null; then
    say "test window over"
else
    rc=0; wait "${QEMU_PID}" || rc=$?; QEMU_PID=""
    say "QEMU exited early (status ${rc}); its output:"
    while IFS= read -r l; do say "  qemu: ${l}"; done < "${OUT}/qemu.log"
fi
