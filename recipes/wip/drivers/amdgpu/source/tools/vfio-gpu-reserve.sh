#!/usr/bin/env bash
# Keeps Linux's amdgpu off the Mac Pro's headless FirePro (0000:02:00.0, no
# monitor) from boot on, so the desktop never opens it and vfio-gpu-test.sh can
# lend it to a VM at any time. The desktop renders on the display GPU (06:00.0).
#
#   sudo tools/vfio-gpu-reserve.sh          reserve (takes effect after a reboot)
#   sudo tools/vfio-gpu-reserve.sh --undo   give it back to amdgpu (after a reboot)
#
# Both FirePros have the same PCI ids, so vfio-pci.ids cannot pick one. A udev
# rule sets driver_override on 02:00.0 when the device is added: udev applies
# ATTR{} as the rule is read, before 80-drivers.rules loads any module for it.
# (An `install amdgpu` modprobe hook did not work here: amdgpu still bound it.)
set -euo pipefail
GPU=0000:02:00.0
RULE=/etc/udev/rules.d/70-redox-gpu-test.rules
OLD_CONF=/etc/modprobe.d/redox-gpu-test.conf   # the earlier modprobe hook
[ "$(id -u)" = 0 ] || { echo "run with sudo" >&2; exit 1; }
[ -e "/sys/bus/pci/devices/${GPU}" ] || { echo "no PCI device ${GPU}" >&2; exit 1; }

# Never take the GPU that drives a monitor
for c in /sys/bus/pci/devices/${GPU}/drm/card*/card*-*; do
    [ -r "$c/status" ] && [ "$(cat "$c/status")" = connected ] \
        && { echo "${GPU} has a monitor on $(basename "$c"): not reserving it" >&2; exit 1; }
done

if [ -e "${OLD_CONF}" ]; then
    rm -f "${OLD_CONF}"
    echo "removed ${OLD_CONF}"
    update-initramfs -u
fi

if [ "${1:-}" = --undo ]; then
    rm -f "${RULE}"
    echo > "/sys/bus/pci/devices/${GPU}/driver_override"
    echo "removed ${RULE}"
else
    cat > "${RULE}" <<RULE
# Written by redox_wayland vfio-gpu-reserve.sh: ${GPU} is kept for Redox VFIO
# tests (vfio-gpu-reserve.sh --undo removes this file)
ACTION=="add", SUBSYSTEM=="pci", KERNEL=="${GPU}", ATTR{driver_override}="vfio-pci", RUN{builtin}+="kmod load vfio-pci"
RULE
    echo "wrote ${RULE}"
fi
udevadm control --reload
echo "reboot to apply, then check: lspci -k -s ${GPU#0000:} (driver in use: vfio-pci)"
