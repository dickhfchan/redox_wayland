#!/usr/bin/env python3
"""headless-warp-real-test.py [IMAGE] [SERVER]: the VPN with real servers: `warp` (the default),
`auto` or the name of one of the vpn07 account's.

Runs on the host: a VM (snapshot, so the image is not written to) uses the host's network and the
registration in build/warp.json or the account in build/vpn07.json. Leaves a screenshot of the VPN page (vpn.ppm) in the directory
printed first. About a minute and a half.
"""
import http.server
import importlib.util
import os
import re
import secrets
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(HERE + "/../../../../../..")
spec = importlib.util.spec_from_file_location("mp4", ROOT + "/recipes/wip/graphics/virgl-test/source/headless-mp4-test.py")
mp4 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mp4)

SECRET = "/" + secrets.token_hex(16)  # the files are secrets: only for who knows this
SERVER = sys.argv[2] if len(sys.argv) > 2 else "warp"
FILES = {f"{SECRET}/{name}": f"{ROOT}/build/{name}" for name in ("warp.json", "vpn07.json")}
results = []


class Registration(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200 if self.path in FILES else 404)
        self.end_headers()
        if self.path in FILES:
            with open(FILES[self.path], "rb") as f:
                self.wfile.write(f.read())

    def log_message(self, *_):
        pass


def check(what, ok, seen=""):
    results.append(bool(ok))
    print(f"{'OK  ' if ok else 'FAIL'} {what}{'' if ok else f': {seen[-400:]!r}'}", flush=True)


def main():
    work = tempfile.mkdtemp(prefix="headless-warp-real-")
    print("logs:", work, flush=True)
    server = http.server.HTTPServer(("127.0.0.1", 0), Registration)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    guest = mp4.Guest(mp4.IMAGE, work, ("-nic", "user,model=e1000"))

    def run(command, timeout=40):
        text = guest.run(f'echo BEG""IN; {command}', timeout)[1]
        return text.rpartition("BEGIN\n")[2].rpartition("RUN")[0]

    def trace(url="https://www.cloudflare.com/cdn-cgi/trace"):
        return dict(re.findall(r"^(warp|loc|colo|ip)=(.*)$", run(f"curl -s -m 20 {url}"), re.M))

    def speed():
        text = run('curl -s -o /dev/null -m 15 -w "GOT %{size_download} %{time_total} " "https://speed.cloudflare.com/__down?bytes=20000000"')
        size, seconds = map(float, re.findall(r"GOT (\d+) ([\d.]+)", text)[-1])
        return size * 8 / seconds / 1e6

    try:
        if not guest.boot():
            return 1
        run("for i in {1..40}; do grep -q ^default /scheme/netcfg/route/list && break; sleep 1; done", 50)
        for path in FILES:
            run(f"curl -s -o /etc/warpd/{os.path.basename(path)} --create-dirs http://10.0.2.2:{server.server_port}{path}")
        run(f"echo {SERVER} > /etc/warpd/server; pkill -9 warpd; sleep 1; (warpd > /tmp/warpd.log 2>&1 &); sleep 1")
        server.shutdown()
        before = trace()
        check("before: not through WARP", before.get("warp") == "off", str(before))
        plain = speed()
        run(mp4.SESSION + "; (cosmic-settings vpn > /tmp/vpn-page.log 2>&1 &); sleep 5; echo on > /run/warpd/switch")
        text = run("for i in {1..100}; do grep -q ^colo= /run/warpd/status && break; sleep 0.3; done; cat /run/warpd/status", 60)
        name = (re.findall(r"^server=(.*)$", text, re.M) or [""])[-1]
        check(f"connected to {name}", "state=on" in text and "colo=" in text and (SERVER != "warp" or "warp=on" in text), text)
        after = trace()
        check(f"requests go through it ({before.get('loc')} {before.get('colo')} -> {after.get('loc')} {after.get('colo')})",
              (SERVER != "warp" or after.get("warp") == "on") and after.get("ip") not in (None, before.get("ip")), str(after))
        for site in ("https://www.google.com", "https://github.com", "https://www.baidu.com"):
            text = run(f'curl -s -o /dev/null -m 35 -w "HTTP %{{http_code}} in %{{time_total}} s from %{{remote_ip}} " {site}', 45)
            found = re.findall(r"HTTP \d+ in .*", text)
            seen = found[-1].strip() if found else text
            if "from 198.18." in seen or (site.endswith("baidu.com") and "HTTP 000" in seen):
                # A VPN on the host answers AliDNS's place with addresses that only it knows
                print(f"--   {site}: not testable, the host's own VPN answers for the name server")
                continue
            check(f"{site}: {seen}", re.search(r"HTTP [23]\d\d", seen), seen)
        now = speed()
        check(f"download: {now:.2f} Mbit/s, without the VPN {plain:.2f}", now > 0.1, str(now))  # the line decides how fast
        time.sleep(1.5)
        guest.monitor(f"screendump {work}/vpn.ppm")
        run("echo off > /run/warpd/switch; for i in {1..30}; do grep -q ^state=off /run/warpd/status && break; sleep 0.2; done")
        again = trace()
        check("switched off: as before", again.get("ip") == before.get("ip"), str(again))
    finally:
        guest.qemu.terminate()
        guest.qemu.wait()
    print("headless-warp-real:", "OK" if all(results) else "FAIL")
    return 0 if all(results) else 1


sys.exit(main())
