#!/usr/bin/env python3
"""MeloTTS 로 내레이션 WAV 를 만든다. setup-env.sh 가 만든 가상환경의 python 으로 실행한다.

  tts.py --text "문장" --out a.wav
  tts.py --jobs jobs.json          # [{"text": "...", "out": "/abs/a.wav"}, ...] 모델을 한 번만 올린다

테스트 전용: VIDEO_PLAYER_TTS_STUB=1 이면 MeloTTS 없이 글자 수에 비례한 길이의 약한 톤 WAV 를
ffmpeg($FFMPEG, 없으면 PATH)로 만든다. 실제 영상에는 쓰지 않는다.
"""

import argparse
import json
import os
import re
import subprocess
import sys


def stub_tts(jobs, speed):
    ffmpeg = os.environ.get("FFMPEG") or "ffmpeg"
    for index, job in enumerate(jobs, 1):
        characters = len(re.sub(r"\s", "", job["text"]))
        seconds = max(0.8, characters * 0.11) / speed
        command = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-nostdin", "-f", "lavfi",
                   "-i", "sine=frequency=330:sample_rate=44100:duration={:.3f}".format(seconds),
                   "-af", "volume=0.05", "-ac", "1", job["out"]]
        if subprocess.run(command).returncode != 0:
            print("[tts] 대체 음성 생성 실패: {}".format(job["out"]), file=sys.stderr)
            return 1
        print("[tts] {}/{} {} (테스트용 대체 음성 {:.1f}초)".format(index, len(jobs), job["out"], seconds), file=sys.stderr)
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--text")
    parser.add_argument("--out")
    parser.add_argument("--jobs", help="[{text, out}] JSON 파일")
    parser.add_argument("--language", default="KR", help="MeloTTS 언어 코드(기본 KR)")
    parser.add_argument("--speed", type=float, default=1.0)
    parser.add_argument("--device", default="cpu", help="cpu 또는 mps(기본 cpu, 가장 안정적)")
    args = parser.parse_args()

    if args.jobs:
        with open(args.jobs, encoding="utf-8") as handle:
            jobs = json.load(handle)
    elif args.text and args.out:
        jobs = [{"text": args.text, "out": args.out}]
    else:
        parser.error("--text 와 --out, 또는 --jobs 가 필요합니다")
    if not jobs or any(not str(job.get("text", "")).strip() or not job.get("out") for job in jobs):
        parser.error("모든 작업에 비어 있지 않은 text 와 out 이 필요합니다")
    if not 0.5 <= args.speed <= 2.0:
        parser.error("--speed 는 0.5~2.0 사이여야 합니다")

    if os.environ.get("VIDEO_PLAYER_TTS_STUB") == "1":
        return stub_tts(jobs, args.speed)

    from melo.api import TTS  # 가상환경에서만 있다

    model = TTS(language=args.language, device=args.device)
    speakers = model.hps.data.spk2id
    speaker = speakers[args.language] if args.language in speakers else next(iter(speakers.values()))
    for index, job in enumerate(jobs, 1):
        model.tts_to_file(job["text"], speaker, job["out"], speed=args.speed)
        print(f"[tts] {index}/{len(jobs)} {job['out']}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
