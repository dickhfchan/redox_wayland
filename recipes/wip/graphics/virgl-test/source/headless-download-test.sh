#!/bin/bash
# headless-download-test.sh [IMAGE] [DELAY_MS] [LOSS_PERCENT]: how fast Redox downloads from a
# server that is far away.
#
# Runs on the host, without root: in a network namespace of its own, a VM is connected to a web
# server over a link with a delay (default 200 ms). Fails below 20 Mbit/s. A connection gets at
# most one receive buffer per round trip; with 64 KB that was 2.5 Mbit/s, on any network.
# Then it downloads for 75 s: longer than the network stack trusts the server's address (60 s).
# It must not stop for more than 1.5 s when that is confirmed, also if the first requests are
# lost, as broadcasts are on Wi-Fi: the server ignores them for 3 s.
if [ -z "$INSIDE" ]; then
    export INSIDE=1 IMAGE="${1:-$(dirname "$0")/../../../../../build/x86_64/cosmic-amdgpu/harddrive.img}"
    export DELAY="${2:-200}" LOSS="${3:-0}" HERE="$(dirname "$(readlink -f "$0")")"
    IMAGE="$(readlink -f "$IMAGE")"
    exec unshare -Urn "$HERE/$(basename "$0")"
fi
WORK="$(mktemp -d)"; echo "logs: $WORK"
mkdir "$WORK/www"; head -c 30000000 /dev/urandom > "$WORK/www/file"
ip link set lo up; ip tuntap add t0 mode tap; ip addr add 10.9.0.1/24 dev t0; ip link set t0 up
tc qdisc add dev t0 root netem delay "${DELAY}ms" loss "${LOSS}%" limit 20000
dnsmasq --no-daemon --user=root --conf-file=/dev/null --port=0 --interface=t0 --bind-interfaces \
    --dhcp-range=10.9.0.10,10.9.0.50,1h --dhcp-leasefile="$WORK/leases" > "$WORK/dhcp.log" 2>&1 &
python3 - "$WORK/www/file" > "$WORK/http.log" 2>&1 <<'P' &
import http.server, sys

class Handler(http.server.BaseHTTPRequestHandler):
    """/file, and /endless: the same over and over"""
    def do_GET(self):
        with open(sys.argv[1], "rb") as f:
            data = f.read()
        self.send_response(200)
        if self.path == "/file":
            self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        while self.path == "/endless":
            self.wfile.write(data)

http.server.ThreadingHTTPServer(("10.9.0.1", 8765), Handler).serve_forever()
P
trap 'kill $(jobs -p); rm -r "$WORK/www"' EXIT
python3 - "$WORK" <<'P'
import importlib.util, os, re, socket, subprocess, sys, threading, time
spec = importlib.util.spec_from_file_location("mp4", os.environ["HERE"] + "/headless-mp4-test.py")
mp4 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mp4)
guest = mp4.Guest(os.environ["IMAGE"], sys.argv[1],
                  ("-netdev", "tap,id=n0,ifname=t0,script=no,downscript=no", "-device", "e1000,netdev=n0"))
speeds = []
arrived, stop = [], threading.Event()

def watch():
    """When the guest was last heard: it acknowledges all the time while it downloads"""
    last = None
    while not stop.wait(0.05):
        with open("/proc/net/dev") as f:
            count = next(line.split()[2] for line in f if line.strip().startswith("t0:"))
        if count != last:
            arrived.append(time.time())
        last = count

def answer_late():
    """Has the server ignore the guest's ARP requests until 3 s after the first one"""
    def ignore(value):
        with open("/proc/sys/net/ipv4/conf/t0/arp_ignore", "w") as f:
            f.write(value)
    ignore("8")
    with socket.socket(socket.AF_PACKET, socket.SOCK_RAW, socket.htons(0x0806)) as arp:
        arp.bind(("t0", 0x0806))
        arp.settimeout(1)
        while not stop.is_set():
            try:
                if arp.recv(100)[20:22] == b"\0\1":
                    asked.append(time.time())
                    break
            except TimeoutError:
                pass
    stop.wait(3)
    ignore("0")

asked = []
try:
    if guest.boot():
        for _ in range(3):
            _, out = guest.run('curl -s -o /dev/null -m 20 -w "GOT %{size_download} %{time_total} " http://10.9.0.1:8765/file', 40)
            got = re.findall(r"GOT (\d+) ([\d.]+)", out)
            if got:
                size, seconds = map(float, got[-1])
                speeds.append(size * 8 / seconds / 1e6)
        # The server does not ask for the guest's address: that would tell the guest its own again
        with open(sys.argv[1] + "/leases") as f:
            _, mac, address = f.read().split()[:3]
        subprocess.run(["ip", "neigh", "replace", address, "lladdr", mac, "dev", "t0", "nud", "permanent"], check=True)
        threads = [threading.Thread(target=watch), threading.Thread(target=answer_late)]
        for thread in threads:
            thread.start()
        guest.run("curl -s -o /dev/null -m 75 http://10.9.0.1:8765/endless", 90)
        stop.set()
        for thread in threads:
            thread.join()
finally:
    guest.qemu.terminate()
    guest.qemu.wait()
pause = max((b - a for a, b in zip(arrived, arrived[1:])), default=999)
ok = len(speeds) == 3 and min(speeds) >= 20 and arrived[-1] - arrived[0] > 65 and asked and pause <= 1.5
print(f"headless-download: {'OK' if ok else 'FAIL'}, {os.environ['DELAY']} ms, {os.environ['LOSS']} % lost:",
      ", ".join(f"{s:.1f}" for s in speeds), f"Mbit/s, longest pause in {arrived[-1] - arrived[0]:.0f} s: {pause:.1f} s")
if not asked:
    print("the guest never asked for the server's address: nothing was tested")
sys.exit(not ok)
P
