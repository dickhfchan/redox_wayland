#!/usr/bin/env python3
"""headless-sound-test.py [IMAGE]: sound from Redox, recorded by a headless QEMU.

Runs on the host. The guest gets the sound card that the hardware test gives it, and QEMU
writes what it plays to a file. Played are: the test video in COSMIC Player at volume 100 and
at 50, and silence at volume 0. The Sound page of the settings is opened and photographed.
Fails if the tone (440 Hz) is missing, has gaps or the wrong length, or ignores the volume.
"""
import array
import importlib.util
import math
import os
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("mp4", HERE + "/headless-mp4-test.py")
mp4 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mp4)

CLIP = "/home/root/Videos/test-video.mp4"
RATE = 44100
WINDOW = RATE // 10
SECONDS = 8


def tone(samples):
    """How strong 440 Hz is in these samples (its amplitude)"""
    re = im = 0.0
    for i, s in enumerate(samples):
        a = 2 * math.pi * 440 * i / RATE
        re += s * math.cos(a)
        im += s * math.sin(a)
    return 2 * math.hypot(re, im) / max(len(samples), 1)


def recorded(path, start):
    """The left channel after the first `start` bytes of sound"""
    with open(path, "rb") as f:
        f.seek(44 + start)
        data = f.read()
    samples = array.array("h")
    samples.frombytes(data[:len(data) // 4 * 4])
    return samples[::2]


def play(guest, wav, volume):
    start = (os.path.getsize(wav) - 44) // 4 * 4
    guest.run(f"{mp4.SESSION}; echo -n {volume} > /scheme/audio/volume; cosmic-player {CLIP} "
              "> /tmp/player.log 2>&1 < /dev/null & echo $! > /tmp/player.pid; sleep 1", 15)
    guest.wait(SECONDS + 6)
    guest.run("kill $(cat /tmp/player.pid)", 10)
    guest.wait(2)
    left = recorded(wav, start)
    levels = [tone(left[i:i + WINDOW]) for i in range(0, len(left) - WINDOW, WINDOW)]
    loud = [i for i, level in enumerate(levels) if level > 30]
    if not loud:
        return 0.0, 0.0, 0
    inside = levels[loud[0] + 1:loud[-1]]
    level = sorted(inside)[len(inside) // 2] if inside else 0.0
    return level, len(loud) / 10, sum(1 for x in inside if x < level / 2)


def main():
    image = sys.argv[1] if len(sys.argv) > 1 else mp4.IMAGE
    work = tempfile.mkdtemp(prefix="headless-sound-")
    wav = work + "/sound.wav"
    print("logs:", work, flush=True)
    guest = mp4.Guest(image, work, ("-nic", "none", "-audiodev", f"wav,id=snd,path={wav}",
                                    "-device", "ich9-intel-hda", "-device", "hda-output,audiodev=snd"))
    ok = True

    def check(name, good, text):
        nonlocal ok
        ok = ok and good
        print(f"{name}: {'OK' if good else 'FAIL'}, {text}", flush=True)

    try:
        if not guest.boot():
            return 1
        status, out = guest.run("cat /scheme/audio/volume", 10)
        check("audiod", status == 0 and "\n50" in out, f"exit {status}, starts at volume 50")
        # The session has GStreamer list its plugins, or the first video starts 25 s late
        status, _ = guest.run("for i in {1..60}; do ls /home/root/.cache/gstreamer-1.0/registry* && exit 0; sleep 1; done; exit 1", 70)
        check("plugin list", status == 0, "made by the session")
        levels = {}
        for volume in 100, 50:
            level, seconds, gaps = play(guest, wav, volume)
            levels[volume] = level
            check(f"volume {volume}", level > 0 and seconds >= SECONDS and gaps <= 1,
                  f"level {level:.0f}, {seconds:.1f} s of sound, {gaps} gaps")
        # audiod plays the cube of the volume: a half is an eighth
        ratio = levels[100] / levels[50] if levels[50] else 0
        check("volume steps", 7 < ratio < 9, f"100 is {ratio:.1f} times as strong as 50")
        level, seconds, _ = play(guest, wav, 0)
        check("volume 0", seconds == 0, f"{seconds:.1f} s of sound")
        guest.run(f"{mp4.SESSION}; cosmic-settings sound > /tmp/settings.log 2>&1 < /dev/null & sleep 1", 15)
        guest.wait(12)
        guest.monitor("screendump " + work + "/settings.ppm")
        print("the Sound page:", work + "/settings.ppm", flush=True)
    finally:
        guest.qemu.terminate()
        guest.qemu.wait()
    print("headless-sound:", "OK" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
