#!/bin/bash
# headless-warp-test.sh [IMAGE]: the VPN end to end, against a MASQUE server of our own.
#
# Runs on the host, without root, and touches no other network: in a network namespace, a VM is
# connected to a DHCP server, web servers "in China" and elsewhere, two name servers, and
# masque-server (examples/). The web servers say which address a request came from: the tunnel's
# or the VM's own. About two minutes.
#
# headless-warp-test.sh IMAGE HYSTERIA: instead, Hysteria2 against HYSTERIA, the official server
# (github.com/apernet/hysteria/releases), over a line that loses 7 % of all packets, both ways.
HERE="$(dirname "$(readlink -f "$0")")"
if [ -z "$INSIDE" ]; then
    export INSIDE=1 IMAGE="$(readlink -f "${1:-$HERE/../../../../../../build/x86_64/cosmic-amdgpu/harddrive.img}")"
    export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HERE/../target/host}"
    export HYSTERIA="${2:+$(readlink -f "$2")}"
    [ -n "$HYSTERIA" ] || cargo build -q --release --manifest-path "$HERE/../Cargo.toml" --example masque-server || exit 1
    export SERVER="$CARGO_TARGET_DIR/release/examples/masque-server"
    exec unshare -Urn "$HERE/$(basename "$0")"
fi
WORK="$(mktemp -d)"; export WORK; echo "logs: $WORK"
ip link set lo up; ip tuntap add t0 mode tap; ip addr add 10.9.0.1/24 dev t0; ip link set t0 up
# Elsewhere; Cloudflare's name server; AliDNS; a web server in China
for address in 198.51.100.1 1.1.1.1 223.5.5.5 1.0.1.1; do ip addr add $address/32 dev lo; done
if [ -n "$HYSTERIA" ]; then
    tc qdisc add dev t0 root netem delay 100ms loss 7% limit 20000
    nft "add table ip lossy; add chain ip lossy in { type filter hook prerouting priority -300; }; add rule ip lossy in iifname t0 numgen random mod 100 < 7 drop" || exit 1
else
    tc qdisc add dev t0 root netem delay 40ms limit 20000
fi
ip tuntap add wt0 mode tun; ip link set wt0 mtu 1280 up; ip route add 172.16.0.2/32 dev wt0
dnsmasq --no-daemon --user=root --conf-file=/dev/null --port=0 --interface=t0 --bind-interfaces \
    --dhcp-option=6,10.9.0.1 --dhcp-range=10.9.0.10,10.9.0.50,1h --dhcp-leasefile="$WORK/leases" > "$WORK/dhcp.log" 2>&1 &
trap 'kill $(jobs -p) 2>/dev/null' EXIT
PYTHONDONTWRITEBYTECODE=1 python3 "$HERE/headless-$([ -n "$HYSTERIA" ] && echo hysteria || echo warp)-test.py"
