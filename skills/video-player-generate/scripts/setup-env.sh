#!/bin/bash
# Video Player 영상 생성 환경 세팅: ffmpeg-full(자막·글자 필터), Python 3.11 가상환경, MeloTTS(한국어).
#   setup-env.sh          설치(이미 된 단계는 건너뜀). 끝에 한국어 한 문장을 합성해 확인한다.
#   setup-env.sh --check  설치 상태만 출력한다. 모두 준비됐으면 0, 아니면 1.
# 데이터 위치: $VIDEO_PLAYER_DATA, 없으면 보드의 피스 데이터 폴더.
set -euo pipefail

DATA="${VIDEO_PLAYER_DATA:-$HOME/Library/Application Support/peace piece/Piece Data/video-player}"
ENV_DIR="$DATA/video-env"
VENV="$ENV_DIR/venv"
READY="$ENV_DIR/ready"
MELOTTS_SOURCE="${MELOTTS_SOURCE:-git+https://github.com/myshell-ai/MeloTTS.git}"
SCRIPTS="$(cd "$(dirname "$0")" && pwd -P)"

ffmpeg_path() {
  if [[ -n "${FFMPEG:-}" && -x "$FFMPEG" ]]; then echo "$FFMPEG"; return; fi
  for candidate in /opt/homebrew/opt/ffmpeg-full/bin/ffmpeg /usr/local/opt/ffmpeg-full/bin/ffmpeg "$(command -v ffmpeg || true)"; do
    if [[ -n "$candidate" && -x "$candidate" ]] && "$candidate" -hide_banner -filters 2>/dev/null | grep -q " subtitles "; then
      echo "$candidate"; return
    fi
  done
}

check() {
  local ok=0 ffmpeg
  ffmpeg="$(ffmpeg_path)"
  if [[ -n "$ffmpeg" ]]; then echo "ffmpeg: $ffmpeg (자막 필터 있음)"; else echo "ffmpeg: 자막(libass) 필터가 있는 ffmpeg 없음"; ok=1; fi
  if [[ -x "$VENV/bin/python" ]]; then echo "python: $("$VENV/bin/python" --version 2>&1)"; else echo "python: 가상환경 없음 ($VENV)"; ok=1; fi
  if [[ -x "$VENV/bin/python" ]] && "$VENV/bin/python" -c "import melo.api" >/dev/null 2>&1; then echo "MeloTTS: 설치됨"; else echo "MeloTTS: 없음"; ok=1; fi
  if [[ -f "$READY" ]]; then echo "합성 확인: $(cat "$READY")"; else echo "합성 확인: 아직 안 함"; ok=1; fi
  if [[ $ok -eq 0 ]]; then echo "상태: 준비됨"; else echo "상태: 세팅 필요 — $SCRIPTS/setup-env.sh"; fi
  return $ok
}

if [[ "${1:-}" == "--check" ]]; then
  check
  exit $?
fi

echo "== Video Player 영상 생성 환경 세팅"
echo "데이터 폴더: $DATA"
mkdir -p "$ENV_DIR"

if [[ "$(uname -s)" != "Darwin" ]]; then echo "macOS 에서만 지원합니다." >&2; exit 1; fi
if ! command -v brew >/dev/null 2>&1; then
  echo "Homebrew 가 필요합니다: https://brew.sh 를 설치한 뒤 다시 실행하세요." >&2
  exit 1
fi

if [[ -z "$(ffmpeg_path)" ]]; then
  echo "== ffmpeg-full 설치(자막·글자 필터 포함, keg-only 라 기존 ffmpeg 와 충돌하지 않음)"
  brew install ffmpeg-full
fi
echo "ffmpeg: $(ffmpeg_path)"

if ! command -v uv >/dev/null 2>&1; then
  echo "== uv 설치"
  brew install uv
fi

if [[ ! -x "$VENV/bin/python" ]]; then
  echo "== Python 3.11 가상환경 생성"
  uv venv --python 3.11 "$VENV"
fi

if ! "$VENV/bin/python" -c "import melo.api" >/dev/null 2>&1; then
  echo "== MeloTTS 설치(PyTorch 포함, 수 GB 를 내려받습니다)"
  uv pip install --python "$VENV/bin/python" pip setuptools wheel
  uv pip install --python "$VENV/bin/python" "melotts @ $MELOTTS_SOURCE"
  "$VENV/bin/python" -m unidic download
fi

echo "== 한국어 합성 확인(처음에는 모델을 내려받습니다)"
SAMPLE="$ENV_DIR/sample.wav"
"$VENV/bin/python" "$SCRIPTS/tts.py" --text "영상 생성 환경이 준비되었습니다." --out "$SAMPLE"
date "+%Y-%m-%d %H:%M:%S MeloTTS KR" > "$READY"
echo
check
