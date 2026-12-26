#!/usr/bin/env python3
"""warp-register.py [FILE]: registers a new device with Cloudflare WARP.

Runs on the host. This accepts Cloudflare's terms (https://www.cloudflare.com/application/terms/).
Writes the keys and addresses to FILE (default: build/warp.json, mode 600), in the format of
usque's config.json, so one from `usque register` works as well. FILE holds a private key: keep
it out of git. What is sent: random keys and ids, the time (UTC) and the model name "PC".
"""
import base64
import datetime
import json
import os
import secrets
import sys
import urllib.error
import urllib.request

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric import ec

API = "https://api.cloudflareclient.com/v0a4471/reg"
HEADERS = {
    "User-Agent": "WARP for Android",
    "CF-Client-Version": "a-6.35-4471",
    "Content-Type": "application/json; charset=UTF-8",
}


def call(method, url, body, token=None):
    headers = dict(HEADERS)
    if token:
        headers["Authorization"] = f"Bearer {token}"
    request = urllib.request.Request(url, json.dumps(body).encode(), headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        sys.exit(f"{method} failed: {error.code} {error.read(300).decode(errors='replace')}")
    except OSError as error:
        sys.exit(f"{method} failed: {error}")


def main():
    root = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../../../..")
    path = sys.argv[1] if len(sys.argv) > 1 else os.path.normpath(os.path.join(root, "build/warp.json"))
    if os.path.exists(path):
        sys.exit(f"{path} is there already: move it away for a new registration")

    now = datetime.datetime.now(datetime.timezone.utc)
    account = call("POST", API, {
        # WireGuard's key is asked for, but not used
        "key": base64.b64encode(secrets.token_bytes(32)).decode(),
        "install_id": "", "fcm_token": "", "tos": now.strftime("%Y-%m-%dT%H:%M:%S.000+00:00"),
        "model": "PC", "serial_number": secrets.token_hex(8), "os_version": "",
        "key_type": "curve25519", "tunnel_type": "wireguard", "locale": "en_US",
    })
    key = ec.generate_private_key(ec.SECP256R1())
    public = key.public_key().public_bytes(serialization.Encoding.DER,
                                           serialization.PublicFormat.SubjectPublicKeyInfo)
    device = call("PATCH", f"{API}/{account['id']}", {
        "key": base64.b64encode(public).decode(), "key_type": "secp256r1", "tunnel_type": "masque",
    }, account["token"])
    peer, addresses = device["config"]["peers"][0], device["config"]["interface"]["addresses"]
    private = key.private_bytes(serialization.Encoding.DER, serialization.PrivateFormat.TraditionalOpenSSL,
                                serialization.NoEncryption())
    config = {
        "private_key": base64.b64encode(private).decode(),
        "endpoint_v4": peer["endpoint"]["v4"].rsplit(":", 1)[0],
        "endpoint_v6": peer["endpoint"]["v6"].rsplit(":", 1)[0].strip("[]"),
        "endpoint_pub_key": peer["public_key"],
        "id": device["id"], "access_token": account["token"],
        "ipv4": addresses["v4"], "ipv6": addresses["v6"],
    }
    with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as file:
        json.dump(config, file, indent=2)
        file.write("\n")
    print(f"registered; saved to {path}")


main()
