#!/usr/bin/env bash
# One command for the COSMIC-on-amdgpud test (vfio-gpu-display-test.sh
# --stage cosmic): stops the host desktop, runs the test with the host's
# keyboard and mouse given to the guest, and starts the desktop again.
#
#   tools/cosmic-test.sh [--no-wifi] [--no-vm] [seconds]   (time to use the desktop, default 300)
#
# The guest also gets the host's Wi-Fi card: THE HOST IS OFFLINE for the run
# and reconnects after. The network joined in Settings > Wi-Fi is remembered
# for the next runs (in build/wifi.conf). With --no-wifi the host keeps its
# card and its network, and Redox has none.
# Sound from Redox plays on the host's own sound chip (where the host's desktop
# plays it); its volume is in Settings > Sound. SOUND=0 in vfio-gpu-display-test.sh
# leaves it out.
# With --no-vm the cards are taken from Linux and given straight back, with no
# VM in between (the screen is dark for about 20 seconds, the network away for
# up to two minutes; --no-wifi for the GPU alone): a test of the takeover.
# THE HOST SCREEN GOES TO REDOX for the run, and every program in the host
# desktop session is closed: save your work first. The run goes on as a
# systemd unit, so it survives the terminal it was started from. Both Ctrl
# keys together give the keyboard and mouse back to the host early.
# Logs: build/cosmic-amdgpu/run.log, kernel.log and serial.log; those of the
# run before are kept as *.prev. run.log and kernel.log reach the disk line
# by line: if the host dies, run.log's last line is the step it died in.
set -euo pipefail

UNIT=redox-cosmic-test
TOOLS="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "${TOOLS}/../../../../../.." && pwd)"   # redox checkout
OUT="${ROOT}/build/cosmic-amdgpu"
IMG="${ROOT}/build/x86_64/cosmic-amdgpu/harddrive.img"
WIFI=1
NOVM=0
FLAGS=()
while :; do
    case "${1:-}" in
        --no-wifi) WIFI=0 ;;
        --wifi) WIFI=1 ;;   # the default; was needed once
        --no-vm) NOVM=1 ;;
        *) break ;;
    esac
    FLAGS+=("$1"); shift
done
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
    window=()   # seconds 0: take the cards and hand them back, no VM
    [ "${4:-0}" != 1 ] || window=(0)
    HOLD="$2" WIFI="${3:-1}" "${TOOLS}/vfio-gpu-display-test.sh" --take-host-display --stage cosmic "${window[@]}"
    exit
fi

case "${HOLD}" in ''|*[!0-9]*) sed -n '2,/^set -e/p' "$0" | grep '^#' | sed 's/^# \{0,1\}//' >&2; exit 1 ;; esac
[ -e "${IMG}" ] || { echo "no image ${IMG} (make image CONFIG_NAME=cosmic-amdgpu CI=1)" >&2; exit 1; }
if [ "$(id -u)" != 0 ]; then
    exec sudo "$0" "${FLAGS[@]}" "$@"
fi
systemctl is-active -q "${UNIT}" && { echo "${UNIT} is already running (sudo systemctl stop ${UNIT})" >&2; exit 1; }

mkdir -p "${OUT}"
if [ -s "${OUT}/run.log" ]; then
    for f in run.log kernel.log serial.log qemu.log; do
        [ ! -e "${OUT}/$f" ] || cp -f "${OUT}/$f" "${OUT}/$f.prev"
    done
fi
: > "${OUT}/run.log"
# TimeoutStopSec: a stop must not kill the hand-back (the Wi-Fi card's alone
# can take two minutes) and leave the cards with vfio-pci
systemd-run --quiet --collect --unit "${UNIT}" -p TimeoutStopSec=300 --setenv "PATH=${PATH}" "$0" --in-unit "${HOLD}" "${WIFI}" "${NOVM}"
echo "started ${UNIT}: the screen goes to Redox in a few seconds (stop early: sudo systemctl stop ${UNIT})"
[ "${WIFI}" = 0 ] || echo "this computer is OFFLINE until the run ends: Redox has its Wi-Fi card (--no-wifi to keep it)"
# Follow the run while this terminal lives
tail -n +1 -F "${OUT}/run.log" 2>/dev/null &
TAIL=$!
trap 'kill "${TAIL}" 2>/dev/null' EXIT
sleep 2
while systemctl is-active -q "${UNIT}"; do sleep 1; done
sleep 1
