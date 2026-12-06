#!/usr/bin/env python3
# AUDIO WAV TEST – what audiod played in QEMU, checked on the host.
#
#   python3 tests/audio-wav.py logs/test-audio.wav [HZ] [MS]      (default 1000 Hz, 1000 ms)
#
# tests/test.sh records the HD Audio output of its first start with QEMU's wav backend; AUDIO TEST
# plays `tone 1000 1000` once and silence otherwise.  This script finds the loud part (the tone),
# and checks: its frequency within ±1 % (counted from the rising zero crossings), its length
# within ±5 % of MS, both channels the same, and no gap inside it (no run of near-silent samples
# longer than 1 ms, 2 ms from its ends – a sine passes zero in a few samples, an underrun leaves
# a hole).
# Prints one "[AUDIO WAV TEST] ... PASS" or "[AUDIO WAV TEST] FAIL: ..." line; exit 0 / 1.
import struct
import sys


def fail(msg):
    print(f"[AUDIO WAV TEST] FAIL: {msg}")
    sys.exit(1)


def read_wav(path):
    try:
        data = open(path, "rb").read()
    except OSError as e:
        fail(f"{path}: {e}")
    if len(data) < 12 or data[0:4] != b"RIFF" or data[8:12] != b"WAVE":
        fail(f"{path}: not a WAV file ({len(data)} bytes)")
    pos, fmt, pcm = 12, None, None
    while pos + 8 <= len(data):
        cid, size = data[pos:pos + 4], struct.unpack_from("<I", data, pos + 4)[0]
        body = data[pos + 8:pos + 8 + size]
        if cid == b"fmt ":
            fmt = struct.unpack_from("<HHIIHH", body, 0)
        elif cid == b"data":
            # QEMU writes the sizes when it exits; a killed QEMU leaves 0 – take the rest.
            pcm = body if size else data[pos + 8:]
            break
        pos += 8 + size + (size & 1)
    if fmt is None or pcm is None:
        fail(f"{path}: no fmt / data chunk")
    tag, ch, rate, _, _, bits = fmt
    if tag != 1 or ch != 2 or bits != 16:
        fail(f"{path}: {ch} channel(s), {bits} bits, format {tag} - expected PCM 16-bit stereo")
    n = len(pcm) // 4
    frames = struct.unpack_from(f"<{2 * n}h", pcm, 0)
    return rate, frames[0::2], frames[1::2]


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else "logs/test-audio.wav"
    want_hz = float(sys.argv[2]) if len(sys.argv) > 2 else 1000.0
    want_ms = float(sys.argv[3]) if len(sys.argv) > 3 else 1000.0
    rate, left, right = read_wav(path)
    if not left:
        fail(f"{path}: no samples (did AUDIO TEST run?)")
    # The loud part: from the first to the last sample above 1/8 of the tone's amplitude, in
    # blocks of 1 ms so that the zero crossings inside the sine do not split it.
    loud = 2000
    block = max(1, rate // 1000)
    blocks = [max(abs(x) for x in left[i:i + block]) >= loud for i in range(0, len(left), block)]
    if not any(blocks):
        fail(f"{path}: {len(left)} frames at {rate} Hz, nothing louder than {loud} (no tone)")
    # The longest run of loud blocks, allowing no gap (a gap is checked below anyway).
    best, start, cur_start = (0, 0), 0, None
    for i, b in enumerate(blocks + [False]):
        if b and cur_start is None:
            cur_start = i
        elif not b and cur_start is not None:
            if i - cur_start > best[0]:
                best = (i - cur_start, cur_start)
            cur_start = None
    first = best[1] * block
    last = min(len(left), (best[1] + best[0]) * block)
    seg_l, seg_r = left[first:last], right[first:last]
    ms = len(seg_l) * 1000.0 / rate
    # Frequency: rising zero crossings over the whole segment.
    ups = [i for i in range(1, len(seg_l)) if seg_l[i - 1] < 0 <= seg_l[i]]
    if len(ups) < 2:
        fail(f"tone of {ms:.0f} ms has no zero crossings")
    hz = (len(ups) - 1) * rate / (ups[-1] - ups[0])
    dev = (hz - want_hz) / want_hz * 100.0
    # Gaps: runs of near-silent samples inside the segment.
    quiet, longest = 0, 0
    edge = 2 * block
    for x in seg_l[edge:len(seg_l) - edge]:
        quiet = quiet + 1 if abs(x) < 64 else 0
        longest = max(longest, quiet)
    gap_ms = longest * 1000.0 / rate
    same = sum(1 for a, b in zip(seg_l, seg_r) if a != b)
    peak = max(abs(x) for x in seg_l)
    what = f"{want_hz:.0f} Hz tone in {path}: {ms:.0f} ms at {rate} Hz, {hz:.2f} Hz ({dev:+.2f} %), peak {peak}, longest quiet run {gap_ms:.2f} ms"
    if abs(dev) > 1.0:
        fail(f"{what} - frequency off by more than 1 %")
    if abs(ms - want_ms) > want_ms * 0.05:
        fail(f"{what} - length not within 5 % of {want_ms:.0f} ms (a gap or a cut)")
    if gap_ms > 1.0:
        fail(f"{what} - a gap inside the tone")
    if same:
        fail(f"{what} - {same} samples differ between the channels")
    print(f"[AUDIO WAV TEST] {what}, both channels equal PASS")


main()
