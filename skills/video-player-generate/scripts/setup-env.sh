#!/bin/bash
# Video Player 영상 생성 환경 세팅: ffmpeg-full(자막·글자 필터), Python 3.11 가상환경, MeloTTS(한국어).
#   setup-env.sh          설치(이미 된 단계는 건너뜀). 끝에 한국어 한 문장을 합성해 확인한다.
#   setup-env.sh --check  설치 상태만 빠르게 출력한다(설치·모델 로딩 없음). 모두 준비됐으면 0, 아니면 1.
# 데이터 폴더: $VIDEO_PLAYER_DATA → 이 스크립트가 <root>/skills/video-player-generate/scripts/ 에 있으면 <root>
#              → ~/Library/Application Support/peace piece/Piece Data/video-player
set -euo pipefail

SCRIPTS="$(cd "$(dirname "$0")" && pwd -P)"

data_dir() {
  if [[ -n "${VIDEO_PLAYER_DATA:-}" ]]; then
    echo "$VIDEO_PLAYER_DATA"
  elif [[ "$(basename "$SCRIPTS")" == "scripts" \
    && "$(basename "$(dirname "$SCRIPTS")")" == "video-player-generate" \
    && "$(basename "$(dirname "$(dirname "$SCRIPTS")")")" == "skills" ]]; then
    dirname "$(dirname "$(dirname "$SCRIPTS")")"
  else
    echo "$HOME/Library/Application Support/peace piece/Piece Data/video-player"
  fi
}

DATA="$(data_dir)"
ENV_DIR="$DATA/video-env"
VENV="$ENV_DIR/venv"
PY="$VENV/bin/python"
READY="$ENV_DIR/ready"
MELOTTS_SOURCE="${MELOTTS_SOURCE:-git+https://github.com/myshell-ai/MeloTTS.git}"
# 피스가 앱에서 실행하면 PATH 가 짧다. Homebrew 경로를 더한다.
export PATH="$PATH:/opt/homebrew/bin:/usr/local/bin"

has_subtitles() {
  # grep -q 는 ffmpeg 출력을 일찍 끊어 pipefail 에 걸리므로 출력을 먼저 받는다.
  local filters
  filters="$("$1" -hide_banner -filters 2>/dev/null)" || return 1
  grep -q " subtitles " <<<"$filters" && grep -q " drawtext " <<<"$filters"
}

ffmpeg_path() {
  local candidate
  for candidate in "${FFMPEG:-}" /opt/homebrew/opt/ffmpeg-full/bin/ffmpeg /usr/local/opt/ffmpeg-full/bin/ffmpeg "$(command -v ffmpeg || true)"; do
    if [[ -n "$candidate" && -x "$candidate" ]] && has_subtitles "$candidate"; then
      echo "$candidate"
      return 0
    fi
  done
  return 0
}

melo_installed() {
  [[ -x "$PY" ]] && "$PY" -c "import importlib.util as u, sys; sys.exit(0 if u.find_spec('melo') else 1)" >/dev/null 2>&1
}

unidic_ready() {
  [[ -x "$PY" ]] && "$PY" -c "import os, sys, unidic; sys.exit(0 if os.path.isfile(os.path.join(unidic.DICDIR, 'mecabrc')) else 1)" >/dev/null 2>&1
}

check() {
  local ok=0 ffmpeg
  echo "데이터 폴더: $DATA"
  ffmpeg="$(ffmpeg_path)"
  if [[ -n "$ffmpeg" ]]; then echo "ffmpeg: $ffmpeg (자막·글자 필터 있음)"; else echo "ffmpeg: 자막(libass)·글자 필터가 있는 ffmpeg 없음"; ok=1; fi
  if [[ -x "$PY" ]]; then echo "python: $("$PY" --version 2>&1)"; else echo "python: 가상환경 없음 ($VENV)"; ok=1; fi
  if melo_installed; then echo "MeloTTS: 설치됨"; else echo "MeloTTS: 없음"; ok=1; fi
  if unidic_ready; then echo "unidic 사전: 있음"; else echo "unidic 사전: 없음"; ok=1; fi
  if [[ -f "$READY" ]]; then echo "합성 확인: $(cat "$READY")"; else echo "합성 확인: 아직 안 함"; ok=1; fi
  if [[ $ok -eq 0 ]]; then echo "상태: 준비됨"; else echo "상태: 세팅 필요 — 설정 화면의 '환경 세팅' 또는 $SCRIPTS/setup-env.sh"; fi
  return $ok
}

case "${1:-}" in
  --check) check; exit $? ;;
  "") ;;
  *) echo "알 수 없는 옵션: $1 (--check 만 지원)" >&2; exit 2 ;;
esac

echo "== Video Player 영상 생성 환경 세팅"
echo "데이터 폴더: $DATA"

if [[ "$(uname -s)" != "Darwin" ]]; then echo "macOS 에서만 지원합니다." >&2; exit 1; fi
if ! command -v brew >/dev/null 2>&1; then
  echo "Homebrew 가 필요합니다: https://brew.sh 를 설치한 뒤 다시 실행하세요." >&2
  exit 1
fi
mkdir -p "$ENV_DIR"

if [[ -z "$(ffmpeg_path)" ]]; then
  echo "== ffmpeg-full 설치(자막·글자 필터 포함, keg-only 라 기존 ffmpeg 와 충돌하지 않음)"
  brew install ffmpeg-full
fi
FFMPEG_BIN="$(ffmpeg_path)"
if [[ -z "$FFMPEG_BIN" ]]; then echo "ffmpeg-full 을 설치했지만 자막 필터를 찾지 못했습니다." >&2; exit 1; fi
echo "ffmpeg: $FFMPEG_BIN"

if ! command -v uv >/dev/null 2>&1; then
  echo "== uv 설치"
  brew install uv
fi

if [[ ! -x "$PY" ]]; then
  echo "== Python 3.11 가상환경 생성"
  uv venv --python 3.11 "$VENV"
fi

if ! melo_installed; then
  echo "== MeloTTS 설치(PyTorch 포함, 수 GB 를 내려받습니다)"
  uv pip install --python "$PY" pip "setuptools<81" wheel
  uv pip install --python "$PY" "melotts @ $MELOTTS_SOURCE"
fi

# librosa 가 pkg_resources 를 쓰는데 setuptools 81 부터 빠졌다. 이미 만든 환경도 고친다.
if ! "$PY" -c "import pkg_resources" >/dev/null 2>&1; then
  echo "== setuptools 81 미만으로 맞추기(pkg_resources)"
  uv pip install --python "$PY" "setuptools<81"
fi

# MeloTTS 는 일본어용 mecab-python3(폴더 MeCab)와 한국어 g2pkk 용 python-mecab-ko(폴더 mecab)를 함께 쓴다.
# macOS 는 대소문자를 구분하지 않아 같은 site-packages 에 두면 한 폴더로 겹쳐 둘 다 깨진다.
# python-mecab-ko 는 따로 설치하고 .pth 로 경로만 더한다(import 는 대소문자를 정확히 비교하므로 경로가 다르면 구분된다).
mecab_ok() {
  "$PY" -c "import MeCab, mecab; MeCab.Tagger; mecab.MeCab" >/dev/null 2>&1
}
if ! mecab_ok; then
  echo "== 한국어·일본어 형태소 분석기 분리 설치(mecab)"
  MECAB_KO="$ENV_DIR/mecab-ko"
  SITE="$("$PY" -c "import sysconfig; print(sysconfig.get_paths()['purelib'])")"
  # 겹친 폴더를 지우고 mecab-python3 를 다시 깐다(먼저 지우지 않으면 python-mecab-ko 제거가 MeCab 파일을 지운다).
  uv pip uninstall --python "$PY" python-mecab-ko >/dev/null 2>&1 || true
  rm -rf "$SITE/MeCab" "$SITE/mecab"
  MECAB3_VER="$("$PY" -c "import importlib.metadata as m; print(m.version('mecab-python3'))" 2>/dev/null || echo "")"
  uv pip install --python "$PY" --reinstall "mecab-python3${MECAB3_VER:+==$MECAB3_VER}" python-mecab-ko-dic
  rm -rf "$MECAB_KO"
  uv pip install --python "$PY" --no-deps --target "$MECAB_KO" python-mecab-ko
  echo "$MECAB_KO" > "$SITE/video_player_mecab_ko.pth"
  if ! mecab_ok; then echo "mecab 설치를 확인하지 못했습니다." >&2; exit 1; fi
fi

if ! unidic_ready; then
  echo "== unidic 사전 내려받기"
  "$PY" -m unidic download
fi

if [[ ! -f "$READY" ]]; then
  echo "== 한국어 합성 확인(처음에는 모델을 내려받습니다)"
  SAMPLE="$ENV_DIR/sample.wav"
  "$PY" "$SCRIPTS/tts.py" --text "영상 생성 환경이 준비되었습니다." --out "$SAMPLE"
  date "+%Y-%m-%d %H:%M:%S MeloTTS KR" > "$READY"
fi
echo
check
