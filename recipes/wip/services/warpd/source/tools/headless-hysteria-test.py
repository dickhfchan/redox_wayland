"""Hysteria2 through the official server: run it through headless-warp-test.sh IMAGE HYSTERIA."""
import base64
import datetime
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

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import NameOID

HERE = os.path.dirname(os.path.abspath(__file__))
WORK = os.environ["WORK"]
spec = importlib.util.spec_from_file_location("mp4", HERE + "/../../../../graphics/virgl-test/source/headless-mp4-test.py")
mp4 = importlib.util.module_from_spec(spec)
sys.argv = sys.argv[:1]
spec.loader.exec_module(mp4)

WORLD, CHINA = "198.51.100.1", "1.0.1.1"
# The server asks from the address that it asks, as both are its own
TUNNEL = WORLD
requests, lookups, results = [], [], []
DATA = os.urandom(20_000_000)


class Web(http.server.BaseHTTPRequestHandler):
    """/ip: where the request came from; /trace, as Cloudflare has it; /file; /slow: 100 s long"""
    def do_GET(self):
        client = self.client_address[0]
        requests.append((client, self.connection.getsockname()[0], self.path))
        name = self.path.strip("/")
        if name == "file":
            body = DATA
        elif name == "trace":
            body = f"ip=192.0.2.7\ncolo=TST\nloc=XX\nwarp={'off'}\n".encode()
        elif name in ("vpn07.json",):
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
        try:
            self.wfile.write(body)
        except ConnectionError:
            pass  # curl's time was over

    def do_PUT(self):
        left = int(self.headers["Content-Length"])
        while left > 0:
            left -= len(self.rfile.read(min(left, 65536)))
        body = b"PUT "
        self.send_response(200)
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


def certificate(name, key, issuer, issuer_key, ca):
    now = datetime.datetime.now(datetime.timezone.utc)
    who = lambda text: x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, text)])
    builder = (x509.CertificateBuilder().subject_name(who(name)).issuer_name(who(issuer)).public_key(key.public_key())
               .serial_number(x509.random_serial_number()).not_valid_before(now - datetime.timedelta(days=1))
               .not_valid_after(now + datetime.timedelta(days=9))
               .add_extension(x509.BasicConstraints(ca=ca, path_length=None), critical=True))
    if not ca:
        builder = builder.add_extension(x509.SubjectAlternativeName([x509.DNSName(name)]), critical=False)
    return builder.sign(issuer_key, hashes.SHA256())


def set_up():
    """The server's files, and the account for Redox: two servers, of which the second works"""
    ca_key, key = (ec.generate_private_key(ec.SECP256R1()) for _ in range(2))
    ca = certificate("test CA", ca_key, "test CA", ca_key, True)
    leaf = certificate("vpn.test", key, "test CA", ca_key, False)
    with open(WORK + "/cert.pem", "wb") as f:
        f.write(leaf.public_bytes(serialization.Encoding.PEM))
    with open(WORK + "/key.pem", "wb") as f:
        f.write(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
    with open(WORK + "/server.yaml", "w") as f:
        f.write(f"listen: 10.9.0.1:4433\ntls:\n  cert: {WORK}/cert.pem\n  key: {WORK}/key.pem\n"
                "auth:\n  type: password\n  password: right\n")
    servers = [dict(name=name, server="10.9.0.1", port=port, sni="vpn.test") for name, port in (("[X] dead", 9), ("[Y] 东京", 4433))]
    with open(WORK + "/vpn07.json", "w") as f:
        json.dump(dict(password="right", servers=servers,
                       test_ca=base64.b64encode(ca.public_bytes(serialization.Encoding.DER)).decode()), f)


def start_server():
    log = open(WORK + "/hysteria.log", "a")
    return subprocess.Popen([os.environ["HYSTERIA"], "server", "-c", WORK + "/server.yaml", "--disable-update-check"], stdout=log, stderr=log)


def check(what, ok, seen=""):
    results.append(bool(ok))
    print(f"{'OK  ' if ok else 'FAIL'} {what}{'' if ok else f': {seen!r}'}", flush=True)


def main():
    set_up()
    http.server.ThreadingHTTPServer.daemon_threads = True
    http.server.ThreadingHTTPServer.request_queue_size = 100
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

    def source(url, seconds=10):
        """The address a request came from, as the server saw it"""
        found = re.findall(r"FROM ([\d.]+)", run(f"curl -s -m {seconds} http://{url}/ip", seconds + 10))
        return found[-1] if found else None

    def switch(on):
        state = "on" if on else "off"
        text = run(f"echo {state} > /run/warpd/switch; for i in {{1..80}}; do grep -q ^state={state} "
                   "/run/warpd/status && break; sleep 0.2; done; cat /run/warpd/status", 30)
        return f"state={state}" in text, text

    def speed(what):
        text = run(f'curl -s -o /dev/null -m 15 -w "GOT %{{size_download}} %{{size_upload}} %{{time_total}} " {what}', 25)
        down, up, seconds = map(float, re.findall(r"GOT (\d+) (\d+) ([\d.]+)", text)[-1])
        return (down + up) * 8 / seconds / 1e6

    try:
        if not guest.boot():
            return 1
        run("for i in {1..40}; do grep -q ^default /scheme/netcfg/route/list && break; sleep 1; done", 50)
        own = source(WORLD)
        check("without the VPN, requests come from the computer's own address", own and own.startswith("10.9."), own)
        run("mkdir -p /etc/warpd; for i in 1 2 3; do curl -s -m 9 -o /etc/warpd/vpn07.json http://10.9.0.1/vpn07.json && break; done; "
            f"echo 4433 http://{WORLD}/trace > /etc/warpd/test; head -c 4000000 /dev/zero > /tmp/up")
        run("pkill -9 warpd; sleep 1; (warpd > /tmp/warpd2.log 2>&1 &); sleep 2")
        names = run("cat /run/warpd/servers")
        check("the settings can list the servers", "[X] dead" in names and "[Y] 东京" in names, names)
        start = time.time()
        ok, text = switch(True)
        check(f"switched on ({time.time() - start:.1f} s), with the server that answers", ok and "server=[Y]" in text, text)
        address = source(WORLD)
        check("requests go through the server", address == TUNNEL, address)
        lookups.clear()
        address = source("example.com")
        check("names are looked up through it", address == TUNNEL and ("1.1.1.1", "1.1.1.1", "example.com") in lookups
              and not any(who == own for who, _, _ in lookups), lookups)
        text = run("for i in 1 2 3 4 5 6; do curl -s -o /dev/null -m 9 -w 'DNS %{time_namelookup} ' http://n$i.example.com/ip; done".replace("'", '"'), 60)
        times = sorted(map(float, re.findall(r"DNS ([\d.]+)", text)))
        check(f"half of all lookups need no second try ({times})", len(times) == 6 and times[2] < 1, times)
        lookups.clear()
        address = source("www.site.cn")
        check("sites in China are looked up in China and reached directly",
              address == own and (own, "223.5.5.5", "www.site.cn") in lookups, (address, lookups))
        text = run("sleep 1; cat /run/warpd/status")
        check("it knows from where", "colo=TST" in text and "ip=192.0.2.7" in text, text)
        through, without = speed(f"http://{WORLD}/file"), speed(f"http://{CHINA}/file")
        check(f"20 MB: {through:.1f} Mbit/s through the server, {without:.1f} without", through > 10, (through, without))
        up = speed(f"-T /tmp/up http://{WORLD}/up")
        check(f"4 MB sent: {up:.1f} Mbit/s", up > 2, up)
        text = run(f"curl -s -m 15 -o /tmp/got http://{WORLD}/file; cksum /tmp/got", 25)
        with open(WORK + "/data", "wb") as f:
            f.write(DATA)
        wanted = subprocess.run(["cksum", WORK + "/data"], capture_output=True, text=True).stdout.split()[0]
        check("what arrives is whole", wanted in text, (wanted, text))
        text = run(f"for i in {{1..60}}; do (curl -s -m 20 http://{WORLD}/ip >> /tmp/many &); done; sleep 12; grep -o FROM /tmp/many | wc -l", 40)
        check("60 connections at once", re.search(r"\b60\b", text), text)
        address = run("curl -s -m 9 http://198.51.100.1:81/; echo code=$?", 20)
        check("a port that nobody listens at ends at once", re.search(r"code=(52|56|7)\b", address), address)

        server.kill()
        server.wait()
        requests.clear()
        address = source(WORLD, 4)
        check("nothing goes around it when the server is gone", address is None and not requests, (address, requests))
        server = start_server()
        start, address = time.time(), None
        while address is None and time.time() - start < 70:
            address = source(WORLD, 4)
        check(f"it connects again by itself ({time.time() - start:.0f} s)", address == TUNNEL, address)

        text = run("echo [X] dead > /etc/warpd/server; sleep 13; cat /run/warpd/status")
        check("another server can be chosen while it is on", "state=on" not in text and "not answer" in text, text)
        text = run("echo [Y] 东京 > /etc/warpd/server; for i in {1..40}; do grep -q ^state=on /run/warpd/status && break; sleep 0.3; done; cat /run/warpd/status")
        check("and the one that works again", "state=on" in text and source(WORLD) == TUNNEL, text)
        ok, text = switch(False)
        address = source("example.com")
        check("switched off: requests are as before", ok and address == own, (address, text))
        text = run("cat /tmp/warpd2.log")
        check("the service did not crash", "panicked" not in text, text)
    finally:
        guest.qemu.terminate()
        guest.qemu.wait()
        server.kill()
    with open(WORK + "/serial.log", "rb") as f:
        crashes = len(re.findall(rb"CRASH DUMP|KERNEL PANIC|panicked", f.read()))
    check("no crashes", crashes == 0, crashes)
    print("headless-hysteria:", "OK" if all(results) else "FAIL")
    return 0 if all(results) else 1


sys.exit(main())
