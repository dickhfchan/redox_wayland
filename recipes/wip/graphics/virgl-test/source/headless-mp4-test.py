#!/usr/bin/env python3
"""headless-mp4-test.py [IMAGE]: plays an MP4 in COSMIC Player in a headless QEMU.

Runs on the host. Boots the image with a snapshot (the image is not written to), runs
mp4-test (FFmpeg and GStreamer) in the guest, then plays the clip on the desktop and
looks at the screen: red, green and blue must appear in order, green for its 10 s.
The console log and a screenshot of the video stay in the directory printed first.
"""
import os
import re
import socket
import subprocess
import sys
import tempfile
import time

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../../../../.."))
IMAGE = sys.argv[1] if len(sys.argv) > 1 else ROOT + "/build/x86_64/cosmic-amdgpu/harddrive.img"
CLIP = "/usr/share/mp4-test/mp4-test.mp4"
SESSION = ("export XDG_RUNTIME_DIR=/tmp/run/user/0 WAYLAND_DISPLAY=wayland-1 HOME=/home/root "
           "DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/run/user/0/bus")
GREEN_SECONDS = 10


class Guest:
    def __init__(self, image, work, devices=("-nic", "none")):
        self.work = work
        self.log = open(work + "/qemu.log", "w")
        self.qemu = subprocess.Popen(
            ["qemu-system-x86_64", "-machine", "q35", "-enable-kvm", "-cpu", "host", "-smp", "4",
             "-m", "4096", "-bios", "/usr/share/ovmf/OVMF.fd", "-display", "none", "-vga", "std",
             "-snapshot", *devices,
             "-drive", f"file={image},format=raw,if=none,id=drv0",
             "-device", "nvme,drive=drv0,serial=NVME_SERIAL",
             "-chardev", f"socket,id=ser,path={work}/ser,server=on,wait=off,logfile={work}/serial.log",
             "-serial", "chardev:ser", "-monitor", f"unix:{work}/mon,server,nowait",
             "-device", "qemu-xhci", "-device", "usb-kbd", "-device", "usb-mouse"],
            stdout=self.log, stderr=self.log, env=dict(os.environ, TMPDIR=work))
        for _ in range(50):
            if os.path.exists(work + "/ser") and os.path.exists(work + "/mon"):
                break
            time.sleep(0.1)
        self.console = socket.socket(socket.AF_UNIX)
        self.console.connect(work + "/ser")
        self.console.settimeout(0.5)
        self.seen = b""
        self.runs = 0

    def boot(self):
        """Gets through the bootloader, logs in and waits for the desktop"""
        # Enter in the bootloader menu, until the kernel writes to the console
        for _ in range(30):
            self.wait(2)
            if os.path.getsize(self.work + "/serial.log") > 2000:
                break
            self.monitor("sendkey ret")
        if not self.login(120):
            print("boot: FAIL, no login prompt")
            return False
        # The desktop's socket comes up a little after the login prompt
        status, _ = self.run("for i in {1..60}; do test -S /tmp/run/user/0/wayland-1 && exit 0; sleep 1; done; exit 1", 70)
        print("desktop:", "OK" if status == 0 else "FAIL", flush=True)
        return status == 0

    def monitor(self, command):
        with socket.socket(socket.AF_UNIX) as mon:
            mon.connect(self.work + "/mon")
            mon.settimeout(5)
            data = b""
            while b"(qemu)" not in data:
                data += mon.recv(4096)
            mon.sendall(command.encode() + b"\n")
            data = b""
            while b"(qemu)" not in data:  # the command is done
                data += mon.recv(4096)

    def expect(self, pattern, timeout):
        end = time.time() + timeout
        while time.time() < end:
            match = re.search(pattern, self.seen)
            if match:
                return match
            try:
                self.seen += self.console.recv(65536)
            except socket.timeout:
                pass
        return None

    def wait(self, seconds):
        """Sleep, but read the console: when its buffer is full, writes to the serial port
        fail in the guest, and the bootloader panics"""
        self.expect(rb"(?!)", seconds)

    def type(self, text):
        self.seen = b""
        self.console.sendall(text.encode() + b"\n")

    def login(self, timeout):
        end = time.time() + timeout
        while time.time() < end:
            self.type("")
            if self.expect(rb"login:", 3):
                self.type("root")
                self.expect(rb"assword", 8)
                self.type("password")
                self.wait(2)
                self.type('echo LOGG""EDIN')
                if self.expect(rb"LOGGEDIN", 6):
                    return True
        return False

    def run(self, command, timeout):
        """The exit status (None: timeout) and the console output of a bash command"""
        self.runs += 1
        self.type(f"bash -c '({command}); echo RUN{self.runs}\"\"END=$?'")
        match = self.expect(rb"RUN%dEND=(\d+)" % self.runs, timeout)
        text = re.sub(rb"\x1b\[[0-9;?]*[a-zA-Z]", b"", self.seen).decode(errors="replace")
        return int(match[1]) if match else None, text.replace("\r", "")

    def screen_colour(self):
        """0, 1, 2 when over a tenth of the screen is pure red, green, blue; else None"""
        shot = self.work + "/shot.ppm"
        self.monitor("screendump " + shot)
        with open(shot, "rb") as f:
            pixels = f.read().split(b"\n", 3)[3]
        count = [0, 0, 0]
        total = 0
        for i in range(0, len(pixels) - 2, 3 * 97):
            p = pixels[i:i + 3]
            total += 1
            for c in range(3):
                if p[c] > 200 and max(p[c - 1], p[c - 2]) < 50:
                    count[c] += 1
        best = max(range(3), key=lambda c: count[c])
        if count[best] < total / 10:
            return None
        os.replace(shot, self.work + "/video.ppm")
        return best


def play(guest):
    status, out = guest.run(
        f"{SESSION}; test -S $XDG_RUNTIME_DIR/$WAYLAND_DISPLAY || exit 1; "
        f"cosmic-player {CLIP} > /tmp/player.log 2>&1 < /dev/null & sleep 1", 15)
    if status != 0:
        return False, "the player was not started"
    seen = []  # [colour, first time, last time]
    end = time.time() + 60
    while time.time() < end and not (seen and seen[-1][0] == 2):
        now, colour = time.time(), guest.screen_colour()
        if colour is not None:
            if not seen or seen[-1][0] != colour:
                seen.append([colour, now, now])
            seen[-1][2] = now
        guest.wait(0.2)
    names = ["red", "green", "blue"]
    text = ", ".join(f"{names[c]} {b - a:.1f} s" for c, a, b in seen) or "no video on the screen"
    in_order = [s[0] for s in seen] == [0, 1, 2]
    in_time = in_order and abs(seen[2][1] - seen[1][1] - GREEN_SECONDS) < 1.5
    return in_time, text


def main():
    work = tempfile.mkdtemp(prefix="headless-mp4-")
    print("logs:", work, flush=True)
    guest = Guest(IMAGE, work)
    ok = True
    try:
        ok = guest.boot()
        status, out = guest.run("mp4-test", 90)
        for line in re.findall(r"mp4-test \w+ \w+: (?:OK|FAIL).*", out):
            print(line)
        print("decode:", "OK" if status == 0 else f"FAIL (exit {status})", flush=True)
        ok = ok and status == 0
        played, text = play(guest)
        print("playback:", "OK," if played else "FAIL,", text, flush=True)
        ok = ok and played
    finally:
        guest.qemu.terminate()
        guest.qemu.wait()
    print("headless-mp4:", "OK" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
