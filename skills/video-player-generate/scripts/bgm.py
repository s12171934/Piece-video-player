#!/usr/bin/env python3
"""저작권 걱정 없는 배경음악: 직접 합성한 잔잔한 앰비언트 4마디 루프(약 12.6초)를 WAV 로 쓴다.
  bgm.py <출력.wav>
make_video.py 가 이 루프를 영상 길이만큼 반복하고 앞뒤 페이드·내레이션 덕킹을 건다.
시스템 python3 표준 라이브러리만 쓴다. Cmaj9-Am9-Fmaj7-G6, 76BPM. 끝과 처음이 이어지도록 감싸 그린다."""
import math
import random
import struct
import sys
import wave

SR = 32000
BPM = 76
BEAT = 60.0 / BPM
BAR = BEAT * 4
CHORDS = [[48, 55, 59, 62, 64], [45, 52, 55, 59, 64], [41, 48, 52, 57, 60], [43, 50, 52, 55, 59]]
LOOP = BAR * 4


def hz(m):
    return 440.0 * 2 ** ((m - 69) / 12.0)


def main(out):
    n = int(SR * LOOP)
    mix = [0.0] * n
    rnd = random.Random(7)

    def add(start, length, fn):
        """start(초)부터 length 동안 fn(t)를 더한다. 루프 끝을 넘으면 앞으로 감싼다."""
        s0 = int(start * SR)
        for i in range(int(length * SR)):
            mix[(s0 + i) % n] += fn(i / SR)

    # 패드: 마디마다 화음을 교차 페이드
    for ci, chord in enumerate(CHORDS):
        L = BAR + 1.6
        freqs = [hz(m) * (1 + rnd.uniform(-0.002, 0.002)) for m in chord]
        def pad(t, freqs=freqs, L=L):
            env = max(0.0, min(1.0, min(t / 1.2, (L - t) / 1.2))) ** 1.5
            return 0.055 * env * sum(math.sin(2 * math.pi * f * t) + 0.15 * math.sin(6 * math.pi * f * t) for f in freqs)
        add(ci * BAR - 0.8, L, pad)
    # 플럭(8분음표 아르페지오)
    pattern = [0, 2, 3, 4, 3, 2, 1, 2]
    step = BEAT / 2
    for k in range(int(LOOP / step)):
        if rnd.random() < 0.18:
            continue
        f = hz(CHORDS[int(k * step / BAR) % 4][pattern[k % 8]] + 12)
        add(k * step, 1.4, lambda t, f=f: 0.05 * math.exp(-t * 3.2) * min(1.0, t / 0.005)
            * (math.sin(2 * math.pi * f * t) + 0.3 * math.sin(4 * math.pi * f * t)))
    # 베이스: 마디 첫 박
    for ci, chord in enumerate(CHORDS):
        f = hz(chord[0] - 12)
        add(ci * BAR, BAR, lambda t, f=f: 0.09 * math.exp(-t * 0.9) * min(1.0, t / 0.02) * math.sin(2 * math.pi * f * t))
    # 1차 저역 통과(두 바퀴 돌려 시작 상태를 맞춤) + 짧은 에코
    a, y, smooth = 0.25, 0.0, [0.0] * n
    for _ in range(2):
        for i in range(n):
            y += a * (mix[i] - y)
            smooth[i] = y
    d = int(0.34 * SR)
    final = [smooth[i] + 0.3 * smooth[(i - d) % n] for i in range(n)]
    peak = max(abs(v) for v in final) or 1.0
    shift = int(0.012 * SR)
    frames = bytearray()
    for i in range(n):
        frames += struct.pack("<hh", int(final[i] / peak * 0.8 * 32767), int(final[(i - shift) % n] / peak * 0.8 * 32767))
    with wave.open(out, "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes(bytes(frames))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
