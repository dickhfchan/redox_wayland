"""The test itself: run it through headless-warp-test.sh, which sets up the network."""
import base64
import http.server
import importlib.util
import json
import os
import re
import socket
import subprocess
import sys
import threading
import time

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric import ec

HERE = os.path.dirname(os.path.abspath(__file__))
WORK = os.environ["WORK"]
spec = importlib.util.spec_from_file_location("mp4", HERE + "/../../../../graphics/virgl-test/source/headless-mp4-test.py")
mp4 = importlib.util.module_from_spec(spec)
sys.argv = sys.argv[:1]
spec.loader.exec_module(mp4)

TUNNEL = "172.16.0.2"
WORLD, CHINA = "198.51.100.1", "1.0.1.1"
requests, lookups, results = [], [], []
DATA = os.urandom(30_000_000)


class Web(http.server.BaseHTTPRequestHandler):
    """/ip: where the request came from; /trace, as Cloudflare has it; /file; /slow: 100 s long"""
    def do_GET(self):
        client = self.client_address[0]
        requests.append((client, self.connection.getsockname()[0], self.path))
        name = self.path.strip("/")
        if name == "file":
            body = DATA
        elif name == "trace":
            body = f"ip=192.0.2.7\ncolo=TST\nloc=XX\nwarp={'on' if client == TUNNEL else 'off'}\n".encode()
        elif name in ("warp.json",):
            with open(f"{WORK}/{name}", "rb") as f:
                body = f.read()
        else:
            body = f"FROM {client} ".encode()
        self.send_response(200)
        if name == "slow":
            self.end_headers()
            for _ in range(100):
                self.wfile.write(b"x")
                self.wfile.flush()
                time.sleep(1)
            return
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def name_server(address, answer):
    server = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    server.bind((address, 53))
    while True:
        question, client = server.recvfrom(1500)
        end = question.index(b"\0", 12) + 5
        name = re.sub(rb"[\x01-\x1f]", b".", question[12:end - 5]).decode()[1:]
        lookups.append((client[0], address, name))
        is_a = question[end - 4:end - 2] == b"\0\1"
        reply = question[:2] + b"\x81\x80\0\1" + (b"\0\1" if is_a else b"\0\0") + b"\0\0\0\0" + question[12:end]
        if is_a:
            reply += b"\xc0\x0c\0\1\0\1\0\0\0\0\0\4" + socket.inet_aton(answer)
        server.sendto(reply, client)


def registration(path, own, other, **fields):
    private = own.private_bytes(serialization.Encoding.DER, serialization.PrivateFormat.TraditionalOpenSSL,
                                serialization.NoEncryption())
    public = other.public_key().public_bytes(serialization.Encoding.PEM,
                                             serialization.PublicFormat.SubjectPublicKeyInfo)
    with open(f"{WORK}/{path}", "w") as f:
        json.dump(dict(private_key=base64.b64encode(private).decode(), endpoint_pub_key=public.decode(),
                       endpoint_v4="10.9.0.1", ipv4=TUNNEL), f)


def start_server():
    log = open(WORK + "/masque.log", "a")
    return subprocess.Popen([os.environ["SERVER"], WORK + "/server.json", "4433", "wt0"], stdout=log, stderr=log)


def check(what, ok, seen=""):
    results.append(bool(ok))
    print(f"{'OK  ' if ok else 'FAIL'} {what}{'' if ok else f': {seen!r}'}", flush=True)


def main():
    client_key, server_key = (ec.generate_private_key(ec.SECP256R1()) for _ in range(2))
    registration("warp.json", client_key, server_key)
    registration("server.json", server_key, client_key)
    http.server.ThreadingHTTPServer.daemon_threads = True
    web = http.server.ThreadingHTTPServer(("0.0.0.0", 80), Web)
    threading.Thread(target=web.serve_forever, daemon=True).start()
    for address, answer in (("10.9.0.1", WORLD), ("1.1.1.1", WORLD), ("223.5.5.5", CHINA)):
        threading.Thread(target=name_server, args=(address, answer), daemon=True).start()
    server = start_server()
    guest = mp4.Guest(os.environ["IMAGE"], WORK,
                      ("-netdev", "tap,id=n0,ifname=t0,script=no,downscript=no", "-device", "e1000,netdev=n0"))

    def run(command, timeout=30):
        """What the command wrote, without the shell's own output around it"""
        text = guest.run(f'echo BEG""IN; {command}', timeout)[1]
        return text.rpartition("BEGIN\n")[2].rpartition("RUN")[0]

    def source(url, seconds=8):
        """The address a request came from, as the server saw it"""
        found = re.findall(r"FROM ([\d.]+)", run(f"curl -s -m {seconds} http://{url}/ip", seconds + 10))
        return found[-1] if found else None

    def switch(on):
        state = "on" if on else "off"
        text = run(f"echo {state} > /run/warpd/switch; for i in {{1..60}}; do grep -q ^state={state} "
                   "/run/warpd/status && break; sleep 0.2; done; cat /run/warpd/status", 25)
        return f"state={state}" in text, text

    try:
        if not guest.boot():
            return 1
        run("for i in {1..40}; do grep -q ^default /scheme/netcfg/route/list && break; sleep 1; done", 50)
        own = source(WORLD)
        check("without the VPN, requests come from the computer's own address", own and own.startswith("10.9."), own)
        dns = run("cat /etc/net/dns").split()[-1]
        ok, text = switch(True)
        time.sleep(1)
        text = run("cat /run/warpd/status /run/warpd/switch")
        check("without a registration it says so, and is off again",
              "no registration" in text and "state=off" in text and "\noff" in text, text)
        run("mkdir -p /etc/warpd; curl -s -o /etc/warpd/warp.json http://10.9.0.1/warp.json; "
            f"echo 4433 http://{WORLD}/trace > /etc/warpd/test")

        # A connection from before
        run(f"(curl -s -m 60 -o /dev/null http://{WORLD}/slow; echo old=$? at $SECONDS > /tmp/old) & sleep 2")
        start = time.time()
        ok, text = switch(True)
        check(f"switched on ({time.time() - start:.1f} s)", ok, text)
        address = source(WORLD)
        check("requests go through the tunnel", address == TUNNEL, address)
        text = run("sleep 1; cat /tmp/old")
        check("a connection from before ends at once", re.search(r"old=[1-9]", text), text)
        text = run("sleep 2; cat /run/warpd/status")
        check("it knows that they do, and from where", "warp=on" in text and "colo=TST" in text, text)

        lookups.clear()
        address = source("example.com")
        check("names are looked up through the tunnel", address == TUNNEL and (TUNNEL, "1.1.1.1", "example.com") in lookups
              and not any(who != TUNNEL for who, _, _ in lookups), lookups)
        address = source("www.site.cn")
        check("sites in China are looked up in China and reached directly",
              address == own and (own, "223.5.5.5", "www.site.cn") in lookups, (address, lookups))
        text = run("ping -c 3 198.51.100.1", 20)
        check("ping goes through it", re.search(r"[1-9]\d* packets received|[1-9] received", text), text[-300:])

        speeds = []
        for direction in (WORLD, CHINA):
            text = run(f'curl -s -o /dev/null -m 30 -w "GOT %{{size_download}} %{{time_total}} " http://{direction}/file', 40)
            size, seconds = map(float, re.findall(r"GOT (\d+) ([\d.]+)", text)[-1])
            speeds.append(size * 8 / seconds / 1e6)
        check(f"30 MB arrive: {speeds[0]:.0f} Mbit/s through the tunnel, {speeds[1]:.0f} without", min(speeds) > 20, speeds)

        run("echo off > /etc/warpd/china-direct; sleep 1")
        lookups.clear()
        address = source(CHINA)
        source("other.cn")
        check("with China direct off, these go through it too",
              address == TUNNEL and lookups and all(who == TUNNEL for who, _, _ in lookups), (address, lookups))
        run("echo on > /etc/warpd/china-direct; sleep 1")
        address = source(CHINA)
        check("and on again, directly", address == own, address)

        server.kill()
        server.wait()
        requests.clear()
        address = source(WORLD, 4)
        check("nothing goes around the tunnel when the server is gone", address is None and not requests, (address, requests))
        server = start_server()
        start, address = time.time(), None
        while address is None and time.time() - start < 60:
            address = source(WORLD, 4)
        check(f"it connects again by itself ({time.time() - start:.0f} s)", address == TUNNEL, address)

        # The server stays, but nothing gets through any more
        subprocess.run(["ip", "link", "set", "wt0", "down"], check=True)
        text = run("for i in {1..75}; do grep -q ^state=connecting /run/warpd/status && break; sleep 1; done; "
                   "cat /run/warpd/status", 90)
        check("it notices that nothing gets through", "nothing got through" in text, text)
        subprocess.run("ip link set wt0 up; ip route replace 172.16.0.2/32 dev wt0", shell=True, check=True)

        run("pkill -9 warpd; sleep 1")
        address = source(WORLD)
        check("if warpd is killed, the tunnel is gone", address == own, address)
        run("(warpd > /tmp/warpd2.log 2>&1 &); sleep 2")
        check("and at its next start the name server is back", run("cat /etc/net/dns").split()[-1] == dns != "127.0.0.1", dns)
        ok, text = switch(True)
        check("on again", ok and source(WORLD) == TUNNEL, text)
        ok, text = switch(False)
        address = source("example.com")
        check("switched off: requests and lookups are as before", ok and address == own, (address, text))
    finally:
        guest.qemu.terminate()
        guest.qemu.wait()
        server.kill()
    with open(WORK + "/serial.log", "rb") as f:
        crashes = len(re.findall(rb"CRASH DUMP|KERNEL PANIC|panicked", f.read()))
    with open(WORK + "/masque.log") as f:
        names = re.findall(r"asked for the name (.*)", f.read())
    check("the server's name was never sent", names and set(names) == {"None"}, names)
    check("no crashes", crashes == 0, crashes)
    print("headless-warp:", "OK" if all(results) else "FAIL")
    return 0 if all(results) else 1


sys.exit(main())
