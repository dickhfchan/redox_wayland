#!/usr/bin/env bash
# One command for the COSMIC-on-amdgpud test (vfio-gpu-display-test.sh
# --stage cosmic): stops the host desktop, runs the test with the host's
# keyboard and mouse given to the guest, and starts the desktop again.
#
#   tools/cosmic-test.sh [seconds]   (time to use the desktop, default 300)
#
# THE HOST SCREEN GOES TO REDOX for the run, and every program in the host
# desktop session is closed: save your work first. The run goes on as a
# systemd unit, so it survives the terminal it was started from. Both Ctrl
# keys together give the keyboard and mouse back to the host early.
# Logs: build/cosmic-amdgpu/run.log and serial.log.
set -euo pipefail

UNIT=redox-cosmic-test
TOOLS="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "${TOOLS}/../../../../../.." && pwd)"   # redox checkout
OUT="${ROOT}/build/cosmic-amdgpu"
IMG="${ROOT}/build/x86_64/cosmic-amdgpu/harddrive.img"
HOLD="${1:-300}"

if [ "${1:-}" = --in-unit ]; then   # the part that runs as the systemd unit
    dm=""
    if systemctl is-active -q display-manager; then
        dm=1
        systemctl stop display-manager
    fi
    # Whatever happens, the desktop comes back
    trap '[ -z "${dm}" ] || systemctl start display-manager' EXIT
    # The session's programs need a moment to let go of the GPU
    for _ in $(seq 15); do
        [ -n "$(fuser /dev/dri/by-path/pci-0000:06:00.0-* 2>/dev/null)" ] || break
        sleep 1
    done
    HOLD="$2" "${TOOLS}/vfio-gpu-display-test.sh" --take-host-display --stage cosmic
    exit
fi

case "${HOLD}" in ''|*[!0-9]*) sed -n '2,/^set -e/p' "$0" | grep '^#' | sed 's/^# \{0,1\}//' >&2; exit 1 ;; esac
[ -e "${IMG}" ] || { echo "no image ${IMG} (make image CONFIG_NAME=cosmic-amdgpu CI=1)" >&2; exit 1; }
[ "$(id -u)" = 0 ] || exec sudo "$0" "$@"
systemctl is-active -q "${UNIT}" && { echo "${UNIT} is already running (sudo systemctl stop ${UNIT})" >&2; exit 1; }

mkdir -p "${OUT}"
: > "${OUT}/run.log"
systemd-run --quiet --collect --unit "${UNIT}" --setenv "PATH=${PATH}" "$0" --in-unit "${HOLD}"
echo "started ${UNIT}: the screen goes to Redox in a few seconds (stop early: sudo systemctl stop ${UNIT})"
# Follow the run while this terminal lives
tail -n +1 -F "${OUT}/run.log" 2>/dev/null &
TAIL=$!
trap 'kill "${TAIL}" 2>/dev/null' EXIT
sleep 2
while systemctl is-active -q "${UNIT}"; do sleep 1; done
sleep 1
