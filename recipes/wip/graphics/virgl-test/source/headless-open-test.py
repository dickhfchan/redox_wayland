#!/usr/bin/env python3
"""headless-open-test.py [files|player|firefox|chrominos]... [--image IMAGE]

Runs on the host: opens the test video in headless QEMUs, one for each way named (all of
them without a name), and listens to the sound card for its tone (440 Hz).
  files      Enter on the file in COSMIC Files: the default player must open it
  player     "Open file" in COSMIC Player, and the file in the dialog
  firefox    a page with the video
  chrominos  the same page, and a click to start it
Screenshots, the sound and the console logs stay in the directories that are printed.
"""
import argparse
import http.server
import importlib.util
import os
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("sound", HERE + "/headless-sound-test.py")
sound = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sound)
SESSION = sound.mp4.SESSION

# A click starts it: a page may not start sound by itself. The title tells of errors.
PAGE = """<!doctype html><title>video</title><video src=test-video.mp4 loop width=640></video><script>
const v = document.querySelector("video");
v.onerror = () => { document.title = v.error.message };
document.addEventListener("click", () => { v.muted = false; v.volume = 1; v.play() });
</script>"""


class Site(http.server.SimpleHTTPRequestHandler):
    """The page and the video"""

    def do_GET(self):
        if self.path == "/":
            kind, body = "text/html", PAGE.encode()
        elif self.path == "/test-video.mp4":
            kind = "video/mp4"
            with open(HERE + self.path, "rb") as f:
                body = f.read()
        else:
            return self.send_error(404)
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


class Desktop:
    """A guest with a sound card that is recorded"""

    def __init__(self, image, name):
        self.name = name
        self.work = tempfile.mkdtemp(prefix=f"headless-open-{name}-")
        self.wav = self.work + "/sound.wav"
        self.guest = sound.mp4.Guest(image, self.work, (
            "-nic", "user,model=e1000", "-audiodev", f"wav,id=snd,path={self.wav}",
            "-device", "ich9-intel-hda", "-device", "hda-output,audiodev=snd"))
        self.shots = 0

    def screen(self, step=16):
        """Every `step`th pixel in both directions"""
        path = self.work + "/now.ppm"
        self.guest.monitor("screendump " + path)
        with open(path, "rb") as f:
            _, size, _, pixels = f.read().split(b"\n", 3)
        self.width, height = map(int, size.split())
        return [pixels[at:at + 3] for y in range(0, height, step)
                for at in range(3 * y * self.width, 3 * (y + 1) * self.width, 3 * step)]

    def move(self, x, y):
        self.guest.monitor(f"mouse_move {x} {y}")
        time.sleep(0.03)

    def click(self, x, y, times=1):
        """Clicks there. The pointer goes down along the left edge, where it can be seen, which
        tells how far a step goes, and then to the right: some windows hide it."""
        for _ in range(20):
            self.move(-100, -100)
        self.guest.wait(1)
        corner = self.screen(2)
        steps = 40
        for _ in range(steps):
            self.move(0, 5)
        self.guest.wait(1)
        row = self.width // 2
        moved = [i // row * 2 for i, (a, b) in enumerate(zip(self.screen(2), corner))
                 if a != b and i % row < 12 and i // row > 16]
        if not moved:
            print(f"{self.name}: the pointer is not to be seen", flush=True)
            return
        step = min(moved) / steps
        down = round((y - min(moved)) / step)
        for _ in range(abs(down)):
            self.move(0, 5 if down > 0 else -5)
        for _ in range(round(x / step)):
            self.move(5, 0)
        self.guest.wait(1)
        for _ in range(times):
            for button in 1, 0:
                self.guest.monitor(f"mouse_button {button}")
                self.guest.wait(0.1)

    def settled(self, timeout=90, unlike=None):
        """The screen once it stays the same for 4 s and, with `unlike`, a tenth of it differs from that"""
        end = time.time() + timeout
        same, last = 0, None
        while time.time() < end:
            self.guest.wait(1)
            now = self.screen()
            different = unlike is None or sum(a != b for a, b in zip(now, unlike)) > len(now) / 10
            same = same + 1 if last and different and sum(a != b for a, b in zip(now, last)) < 10 else 0
            last = now
            if same == 4:
                return now
        print(f"{self.name}: the screen did not settle", flush=True)
        return last

    def open(self, command):
        """Starts a program and waits for its window; the screen with it"""
        # The panel, dark grey at the top of the blue wallpaper, comes some time after the desktop
        for _ in range(90):
            red, green, blue = self.screen()[25]
            if red > 20 and blue < 45:
                break
            self.guest.wait(1)
        before = self.settled()
        self.guest.run(f"{SESSION}; {command} > /tmp/app.log 2>&1 < /dev/null & sleep 1", 15)
        after = self.settled(unlike=before)
        self.shot()
        return after

    def shot(self):
        self.shots += 1
        self.guest.monitor(f"screendump {self.work}/{self.shots}.ppm")

    def key(self, *keys):
        for key in keys:
            self.guest.monitor("sendkey " + key)
            self.guest.wait(1)

    def tone(self, timeout):
        """Seconds with the tone out of five, from when it is first heard; its level"""
        start = max(os.path.getsize(self.wav) // 4 * 4 - 44, 0)
        end = time.time() + timeout
        heard = []
        while time.time() < end and len(heard) < 50:
            self.guest.wait(1)
            left = sound.recorded(self.wav, start)
            for i in range(0, len(left) - sound.WINDOW, sound.WINDOW):
                level = sound.tone(left[i:i + sound.WINDOW])
                if heard or level > 30:
                    heard.append(level)
                start += 4 * sound.WINDOW
        return sum(level > 30 for level in heard[:50]) / 10, max(heard, default=0.0)


def files(desktop):
    desktop.open("cosmic-files /home/root/Videos")
    desktop.key("down", "ret")
    return desktop.tone(40)


def player(desktop):
    empty = desktop.open("cosmic-player")
    # "Open file" is the last button
    desktop.key("shift-tab", "ret")
    desktop.settled(unlike=empty)
    desktop.shot()
    desktop.key("down", "ret")
    return desktop.tone(40)


def browser(desktop, command):
    site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    try:
        # QEMU's address for this computer
        desktop.open(f"{command} http://10.0.2.2:{site.server_port}/")
        desktop.click(700, 400)
        return desktop.tone(60)
    finally:
        site.shutdown()


def firefox(desktop):
    return browser(desktop, "firefox-wayland")


def chrominos(desktop):
    return browser(desktop, "chrominos")


WAYS = {"files": files, "player": player, "firefox": firefox, "chrominos": chrominos}


def test(image, name, results):
    desktop = Desktop(image, name)
    try:
        if not desktop.guest.boot():
            return
        seconds, level = WAYS[name](desktop)
        desktop.shot()
        _, log = desktop.guest.run("tail -n 15 /tmp/app.log", 10)
        ok = seconds >= 4.5
        results[name] = ok
        print(f"{name}: {'OK' if ok else 'FAIL'}, the tone for {seconds:.1f} s of 5, level {level:.0f} "
              f"({desktop.work})", flush=True)
        if not ok:
            print("\n".join(line[:200] for line in log.splitlines()[-12:]), flush=True)
    finally:
        desktop.guest.qemu.terminate()
        desktop.guest.qemu.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("ways", nargs="*", metavar="WAY", help=", ".join(WAYS))
    parser.add_argument("--image", default=sound.mp4.ROOT + "/build/x86_64/cosmic-amdgpu/harddrive.img")
    args = parser.parse_args()
    ways = args.ways or list(WAYS)
    for way in ways:
        if way not in WAYS:
            parser.error(f"unknown way {way}")
    results = {}
    threads = [threading.Thread(target=test, args=(args.image, way, results)) for way in ways]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    ok = all(results.get(way) for way in ways)
    print("headless-open:", "OK" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
