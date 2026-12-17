#!/usr/bin/env bash
# Timed hardware test of wl-kpid: lends the host's Broadcom Wi-Fi card to a
# Redox VM (VFIO) for a fixed time, then gives it back to Linux's wl driver
# and reconnects, whatever happens in between.
#
#   sudo tools/vfio-wifi-test.sh [seconds]      (default 480; 0 = hand-back test only)
#
# The host is offline while the VM has the card. The Wi-Fi network and
# passphrase come from NetworkManager's active connection, are written to
# /etc/wl-kpid/wifi.conf in the Redox image for the test, and are removed
# from the image afterwards. If anything goes wrong, a reboot also gives the
# card back to Linux.
set -euo pipefail

DURATION="${1:-480}"            # 0: only take the card and give it back (no VM); ends early at RESULT
DEV=0000:0d:00.0                 # BCM4360 on the Mac Pro 2013
ROOT="$(cd "$(dirname "$0")/../../../../../.." && pwd)"   # redox checkout
IMG="${ROOT}/build/x86_64/cosmic-dev/harddrive.img"
REDOXFS="${ROOT}/build/fstools/bin/redoxfs"
OUT="${ROOT}/build/wifi-test"
SERIAL="${OUT}/serial.log"
MNT="$(mktemp -d)"
QEMU_PID=""

say() {
    printf '\033[1;36m[vfio-wifi-test]\033[0m %s\n' "$*" 2>/dev/null
    printf '%s %s\n' "$(date +%T)" "$*" >> "${OUT}/run.log" 2>/dev/null
}
die() { say "error: $*"; exit 1; }

[ "$(id -u)" = 0 ] || die "run with sudo"
[ -e "/sys/bus/pci/devices/${DEV}" ] || die "no PCI device ${DEV}"
[ -e "${IMG}" ] || die "no image ${IMG}"
pgrep -f "file=${IMG}" > /dev/null && die "a VM is using ${IMG}; stop it first"
iface=$(ls "/sys/bus/pci/devices/${DEV}/net" 2>/dev/null | head -n 1) || true
[ -n "${iface}" ] || die "${DEV} has no network interface: is wl loaded?"
conn=$(nmcli -t -f NAME,DEVICE connection show --active | sed -n "s/^\(.*\):${iface}\$/\1/p" | head -n 1)
[ -n "${conn}" ] || die "no active connection on ${iface}"
ssid=$(nmcli -s -g 802-11-wireless.ssid connection show "${conn}")
psk=$(nmcli -s -g 802-11-wireless-security.psk connection show "${conn}" 2>/dev/null || true)

image_conf() {   # write (1) or remove (0) the Wi-Fi config in the image
    "${REDOXFS}" "${IMG}" "${MNT}" > /dev/null 2>&1 &
    local fs=$!
    for _ in $(seq 50); do mountpoint -q "${MNT}" && break; sleep 0.2; done
    mountpoint -q "${MNT}" || die "could not mount ${IMG}"
    if [ "$1" = 1 ]; then
        mkdir -p "${MNT}/etc/wl-kpid"
        { echo "ssid=${ssid}"; [ -n "${psk}" ] && echo "psk=${psk}"; } > "${MNT}/etc/wl-kpid/wifi.conf"
        chmod 600 "${MNT}/etc/wl-kpid/wifi.conf"
    else
        rm -f "${MNT}/etc/wl-kpid/wifi.conf"
    fi
    sync
    fusermount3 -u "${MNT}" 2>/dev/null || fusermount -u "${MNT}" || umount "${MNT}"
    wait "${fs}" 2>/dev/null || true
}

wl_rebind() {   # wl cannot re-probe a device it was unbound from: reload it
    modprobe -r wl 2>/dev/null
    modprobe wl
    for _ in $(seq 20); do ls "/sys/bus/pci/devices/${DEV}/net" > /dev/null 2>&1 && return 0; sleep 1; done
    return 1
}

give_back() {
    set +e
    say "giving ${DEV} back to Linux"
    [ -n "${QEMU_PID}" ] && kill "${QEMU_PID}" 2>/dev/null && sleep 2 && kill -9 "${QEMU_PID}" 2>/dev/null
    image_conf 0   # first, so the passphrase is gone even if the rest hangs
    say "Wi-Fi config removed from the image"
    echo > "/sys/bus/pci/devices/${DEV}/driver_override"
    [ -e "/sys/bus/pci/devices/${DEV}/driver" ] && echo "${DEV}" > "/sys/bus/pci/devices/${DEV}/driver/unbind"
    if ! wl_rebind; then
        say "wl did not bind: removing and rescanning ${DEV}"
        modprobe -r wl 2>/dev/null
        echo 1 > "/sys/bus/pci/devices/${DEV}/remove"
        sleep 1
        echo 1 > /sys/bus/pci/rescan
        wl_rebind || say "wl still not bound"
    fi
    for _ in $(seq 30); do ip link show "${iface}" > /dev/null 2>&1 && break; sleep 1; done
    nmcli connection up "${conn}" > /dev/null 2>&1
    for _ in $(seq 30); do ping -c 1 -W 2 1.1.1.1 > /dev/null 2>&1 && break; sleep 1; done
    if ping -c 1 -W 2 1.1.1.1 > /dev/null 2>&1; then say "host is back online"; else say "host still offline: reboot to recover"; fi
    chown -R "${SUDO_UID:-0}:${SUDO_GID:-0}" "${OUT}"
    rmdir "${MNT}" 2>/dev/null
    say "serial log: ${SERIAL}"
    grep -E 'wl-kpid|_wl|wifi-test|\[kpi ' "${SERIAL}" | tail -n 60 || true
}

mkdir -p "${OUT}"
: > "${SERIAL}"
: > "${OUT}/run.log"
trap '' HUP   # a dropped terminal (the host goes offline) must not stop the hand-back
say "network \"${ssid}\" ($([ -n "${psk}" ] && echo WPA2-PSK || echo open)); test runs ${DURATION} s"
[ "${DURATION}" = 0 ] || image_conf 1
trap give_back EXIT INT TERM

# The Mac Pro's IOMMU has no interrupt remapping; without this VFIO refuses
# the device ("Failed to set iommu for container: Operation not permitted").
modprobe vfio_iommu_type1 allow_unsafe_interrupts=1
echo 1 > /sys/module/vfio_iommu_type1/parameters/allow_unsafe_interrupts
modprobe vfio-pci
say "taking ${DEV} from ${iface}: the host goes offline now"
echo vfio-pci > "/sys/bus/pci/devices/${DEV}/driver_override"
echo "${DEV}" > "/sys/bus/pci/devices/${DEV}/driver/unbind"
echo "${DEV}" > /sys/bus/pci/drivers_probe
[ "$(basename "$(readlink "/sys/bus/pci/devices/${DEV}/driver")")" = vfio-pci ] || die "vfio-pci did not bind"

if [ "${DURATION}" = 0 ]; then say "hand-back test: no VM"; sleep 3; exit 0; fi

qemu-system-x86_64 -name "redox wifi test" -machine q35 -enable-kvm -cpu host -smp 2 -m 8192 \
    -bios /usr/share/ovmf/OVMF.fd -serial "file:${SERIAL}" -display none -vga std -nic none \
    -device qemu-xhci \
    -drive "file=${IMG},format=raw,if=none,id=drv0" -device nvme,drive=drv0,serial=NVME_SERIAL \
    -monitor "unix:${OUT}/monitor.sock,server,nowait" \
    -device "vfio-pci,host=${DEV}" > "${OUT}/qemu.log" 2>&1 &
QEMU_PID=$!
menu_done=""
for _ in $(seq "${DURATION}"); do
    kill -0 "${QEMU_PID}" 2>/dev/null || break
    # The bootloader's resolution menu waits for a key with no timeout:
    # press Enter through the QEMU monitor to take the default mode.
    if [ -z "${menu_done}" ] && grep -q 'Arrow keys and enter select mode' "${SERIAL}"; then
        sleep 1
        echo "sendkey ret" | socat - "UNIX-CONNECT:${OUT}/monitor.sock" > /dev/null 2>&1
        menu_done=1
        say "bootloader menu: pressed Enter"
    fi
    grep -q 'wifi-test\] RESULT' "${SERIAL}" && { sleep 3; break; }
    sleep 1
done
if kill -0 "${QEMU_PID}" 2>/dev/null; then
    say "test window over"
else
    rc=0; wait "${QEMU_PID}" || rc=$?; QEMU_PID=""
    say "QEMU exited early (status ${rc}); its output:"
    while IFS= read -r l; do say "  qemu: ${l}"; done < "${OUT}/qemu.log"
fi
