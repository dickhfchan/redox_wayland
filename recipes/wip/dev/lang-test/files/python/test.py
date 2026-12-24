"""numpy, pandas and requests on Redox. Each part checks its results and is timed."""
import datetime
import hashlib
import http.server
import io
import json
import os
import select
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from concurrent.futures import ThreadPoolExecutor


def std_primes():
    n = 5_000_000
    sieve = bytearray([1]) * (n + 1)
    sieve[:2] = b"\0\0"
    for i in range(2, int(n**0.5) + 1):
        if sieve[i]:
            sieve[i * i :: i] = bytes(len(range(i * i, n + 1, i)))
    assert sum(sieve) == 348_513


def std_files_sqlite_json():
    with tempfile.TemporaryDirectory() as d:
        db = sqlite3.connect(os.path.join(d, "a.db"))
        db.execute("create table t (id integer primary key, name text)")
        db.executemany("insert into t values (?, ?)", ((i, f"名{i}") for i in range(20_000)))
        db.commit()
        rows = db.execute("select id, name from t where id % 1000 = 7").fetchall()
        db.close()
        assert len(rows) == 20 and rows[1] == (1007, "名1007")
        assert [tuple(r) for r in json.loads(json.dumps(rows))] == rows


def std_threads_and_child():
    with ThreadPoolExecutor(8) as pool:
        block = b"x" * 1_000_000
        digests = set(pool.map(lambda _: hashlib.sha256(block).hexdigest(), range(64)))
    assert len(digests) == 1
    out = subprocess.run([sys.executable, "-c", "print(6 * 7)"], capture_output=True, text=True, check=True)
    assert out.stdout == "42\n"


def std_dates():
    t = datetime.datetime(2026, 12, 23, 19, 5, 7)
    assert t.strftime("%a %d %b %Y %I:%M:%S %p week %V") == "Wed 23 Dec 2026 07:05:07 PM week 52"
    assert t.strftime("%Y年%m月%d日") == "2026年12月23日"
    assert datetime.datetime.strptime("23 Dec 2026", "%d %b %Y").date() == t.date()


def std_sockets():
    def readable(*socks, wait=0.2):
        return select.select(socks, [], [], wait)[0]

    def pair():
        client = socket.create_connection(listener.getsockname(), timeout=10)
        server, _ = listener.accept()
        server.settimeout(10)
        return client, server

    def read_all(sock):
        size = 0
        while data := sock.recv(65536):
            size += len(data)
        return size

    with socket.create_server(("127.0.0.1", 0)) as listener:
        address = listener.getsockname()
        assert not readable(listener), "idle listener"
        client, server = pair()
        assert not readable(listener, client, server), "idle connection"
        for _ in range(20):  # two small writes in a row: the second waits for a delayed ACK
            client.sendall(b"a")
            client.sendall(b"b")
            data = b""
            while len(data) < 2:
                data += server.recv(2)
            assert data == b"ab"
            server.sendall(b"c")
            assert client.recv(1) == b"c"
        client.close()
        assert readable(server, wait=5) and server.recv(1) == b"", "close by the client"
        server.close()
        for closer in (0, 1):  # all that was written arrives, then the end
            ends = pair()
            with ThreadPoolExecutor(1) as pool:
                size = pool.submit(read_all, ends[1 - closer])
                ends[closer].sendall(b"x" * 1_000_000)
                ends[closer].close()
                assert size.result(20) == 1_000_000
            ends[1 - closer].close()
        # clients that come at the same time all get in
        clients = [socket.socket() for _ in range(40)]
        for client in clients:
            client.setblocking(False)
            client.connect_ex(listener.getsockname())
        servers = []
        for _ in clients:
            assert readable(listener, wait=5), f"{len(servers)} of {len(clients)} waiting clients accepted"
            servers.append(listener.accept()[0])
        for sock in clients + servers:
            sock.close()
        client, server = pair()
        client.sendall(b"x")
        client.shutdown(socket.SHUT_WR)
        assert read_all(server) == 1
        server.close()
        assert read_all(client) == 0 and client.recv(1) == b"", "read after both sides closed"
        client.close()

    client = socket.socket()  # nobody listens there now
    client.setblocking(False)
    client.connect_ex(address)
    assert select.select([], [client], [], 5)[1], "a refused connection is reported"
    client.close()


def numpy():
    import numpy as np

    rng = np.random.default_rng(1)
    a = rng.random((400, 400)) + 400 * np.eye(400)
    assert np.allclose(a @ np.linalg.inv(a), np.eye(400))
    b = rng.random(400)
    assert np.allclose(a @ np.linalg.solve(a, b), b)
    x = rng.random(1_000_000)
    order = np.sort(x)
    assert (order[1:] >= order[:-1]).all() and order[0] == x.min()
    assert np.allclose(np.fft.irfft(np.fft.rfft(x), len(x)), x)
    ints = rng.integers(0, 1000, 1_000_000)
    assert np.bincount(ints).sum() == 1_000_000 and (np.sort(ints)[::-1] == -np.sort(-ints)).all()
    values, vectors = np.linalg.eigh(a + a.T)
    assert np.allclose((vectors * values) @ vectors.T, a + a.T)


def pandas():
    import numpy as np
    import pandas as pd

    n = 200_000
    df = pd.DataFrame({
        "time": pd.date_range("2026-01-01", periods=n, freq="min"),
        "host": np.arange(n) % 5,
        "value": np.arange(n, dtype="float64"),
    })
    means = df.groupby("host")["value"].mean()
    assert means.tolist() == [n / 2 - 2.5 + i for i in range(5)]
    daily = df.set_index("time")["value"].resample("D").count()
    assert daily.iloc[0] == 1440 and daily.sum() == n
    names = pd.DataFrame({"host": range(5), "name": list("abcde")})
    merged = df.merge(names, on="host")
    assert (merged["name"] == "c").sum() == n // 5
    part = merged.head(20_000)
    back = pd.read_csv(io.StringIO(part.to_csv(index=False)), parse_dates=["time"])
    pd.testing.assert_frame_equal(back, part, check_dtype=False)
    pivot = merged.pivot_table(index=merged["time"].dt.month, columns="name", values="value", aggfunc="max")
    assert pivot.shape == (5, 5) and pivot.max().max() == n - 1
    assert df["time"].dt.strftime("%d %b %Y").iloc[-1] == "19 May 2026"
    assert pd.Series([1.0, None, 3.0]).interpolate().tolist() == [1, 2, 3]


class Handler(http.server.BaseHTTPRequestHandler):
    def reply(self, status, value):
        body = json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.reply(404 if self.path == "/none" else 200, {"path": self.path})

    def do_POST(self):
        self.reply(200, {"sum": sum(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))})

    def log_message(self, *args):
        pass


def requests():
    import requests as rq

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        for i in range(100):
            assert rq.get(f"{base}/item/{i}", timeout=30).json() == {"path": f"/item/{i}"}
        assert rq.post(f"{base}/sum", json=[1, 2, 39], timeout=30).json() == {"sum": 42}
        assert rq.get(f"{base}/none", timeout=30).status_code == 404
    finally:
        server.shutdown()
        server.server_close()


def requests_https():
    import requests as rq

    reply = rq.get("https://example.com/", timeout=30)
    assert reply.status_code == 200 and "Example Domain" in reply.text


failed = 0
for test in (std_primes, std_files_sqlite_json, std_threads_and_child, std_dates,
             std_sockets, numpy, pandas, requests, requests_https):
    name = test.__name__.replace("_", "-")
    start = time.monotonic()
    try:
        test()
        print(f"PASS python {name} {(time.monotonic() - start) * 1000:.0f} ms", flush=True)
    except Exception as e:
        failed += 1
        where = " | ".join(traceback.format_exc().strip().splitlines()[-4:])
        print(f"FAIL python {name} {(time.monotonic() - start) * 1000:.0f} ms: {where}", flush=True)
print("python:", "FAILED" if failed else "OK")
sys.exit(failed != 0)
