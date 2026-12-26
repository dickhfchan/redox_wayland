#!/usr/bin/env python3
"""vpn07-servers.py [OUT]: takes the Hysteria2 servers of the user's vpn07 account from the vpn07
app on this computer, for warpd. The file has the account's password: mode 600, outside git
(build/vpn07.json, unless given). Prints how many there are, never what is in it."""
import json
import os
import sys

APP = os.path.expanduser("~/.local/share/com.vpn07.app/config.json")
ROOT = os.path.abspath(os.path.dirname(os.path.abspath(__file__)) + "/../../../../../..")
out = sys.argv[1] if len(sys.argv) > 1 else ROOT + "/build/vpn07.json"
with open(APP, encoding="utf-8") as f:
    proxies = [p for p in json.load(f)["proxies"] if p["type"] == "hysteria2"]
# The others only tell something: how much data is left, until when it is paid
proxies = [p for p in proxies if p["name"].startswith("[")]
passwords = {p["password"] for p in proxies}
if len(passwords) != 1:
    sys.exit(f"expected one password for all servers, found {len(passwords)}")
servers = [{key: p[key] for key in ("name", "server", "port", "sni") if key in p} for p in proxies]
with open(os.open(out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w", encoding="utf-8") as f:
    json.dump({"password": passwords.pop(), "servers": servers}, f, ensure_ascii=False)
os.chmod(out, 0o600)
print(f"{len(servers)} servers -> {out}")
