#!/usr/bin/env python3
"""MeloTTS 로 내레이션 WAV 를 만든다. setup-env.sh 가 만든 가상환경의 python 으로 실행한다.

  tts.py --text "문장" --out a.wav
  tts.py --jobs jobs.json          # [{"text": "...", "out": "/abs/a.wav"}, ...] 모델을 한 번만 올린다
"""

import argparse
import json
import sys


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
