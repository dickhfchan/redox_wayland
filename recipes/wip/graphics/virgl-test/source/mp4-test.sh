#!/usr/bin/env bash
# mp4-test: FFmpeg and GStreamer each decode an MP4 (H.264 and AAC) to the right pictures.
# The clip is 12 s of red, 10 s of green and 4 s of blue at 25 frames/s, with a tone.
clip="${1:-/usr/share/mp4-test/mp4-test.mp4}"
out="/tmp/mp4-test.$$"
trap 'rm -f "$out".*' EXIT
failed=0
check() {
    python3 - "$1" "$2" <<'P' || failed=1
import sys
name, data = sys.argv[1], open(sys.argv[2], "rb").read()
frame = 4 * 4 * 3
n = len(data) // frame
want = [(5, 0), (290, 0), (310, 1), (540, 1), (560, 2), (645, 2)]
ok = n == 650
for i, colour in want:
    p = data[i * frame:i * frame + 3]
    ok = ok and len(p) == 3 and all((v > 200) if c == colour else (v < 50) for c, v in enumerate(p))
print(f"mp4-test {name}: {'OK' if ok else 'FAIL'}, {n} of 650 frames")
sys.exit(not ok)
P
}
ffmpeg -v error -i "$clip" -map 0:v -vf scale=4:4 -pix_fmt rgb24 -f rawvideo -y "$out.ff"
check "ffmpeg video" "$out.ff"
ffmpeg -v error -i "$clip" -map 0:a -f s16le -y "$out.pcm"
# 26 s of 44.1 kHz stereo, 16 bit
size=$(wc -c < "$out.pcm")
if [ "$size" -gt 4500000 ]; then echo "mp4-test ffmpeg audio: OK, $size bytes"
else echo "mp4-test ffmpeg audio: FAIL, $size bytes"; failed=1; fi
gst-launch-1.0 -q filesrc location="$clip" ! decodebin ! videoconvert ! videoscale \
    ! video/x-raw,format=RGB,width=4,height=4 ! filesink location="$out.gst"
check "gstreamer video" "$out.gst"
exit $failed
