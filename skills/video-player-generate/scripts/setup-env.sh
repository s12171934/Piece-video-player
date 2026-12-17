#!/bin/bash
# Video Player 영상 생성 환경 세팅: ffmpeg-full(자막·글자 필터)과 TTS 엔진별 Python 가상환경.
#   setup-env.sh                       설정된 엔진(설정 ttsEngine, 없으면 melotts)을 설치한다. 이미 된 단계는 건너뛴다.
#   setup-env.sh --engine <이름>       그 엔진을 설치한다.
#   setup-env.sh --all                 지원하는 엔진을 모두 설치한다.
#   setup-env.sh --check [--engine <이름>|--all]
#                                      설치 상태만 빠르게 출력한다(설치·모델 로딩 없음).
#                                      대상 엔진(기본: 설정된 엔진)이 모두 준비됐으면 0, 아니면 1.
# 엔진: melotts(MeloTTS 한국어), supertonic(Supertonic 3), kokoro-ko(Kokoro 기반 Canora 한국어), qwen3(Qwen3-TTS, MLX)
# 엔진 폴더: melotts 는 기존과 같은 $DATA/video-env(가상환경 venv, 표식 ready, 모델은 기본 Hugging Face 캐시),
#            나머지는 $DATA/video-env/<엔진>(가상환경 venv, 표식 ready, 모델 models).
# 데이터 폴더: $VIDEO_PLAYER_DATA → 이 스크립트가 <root>/skills/video-player-generate/scripts/ 에 있으면 <root>
#              → ~/Library/Application Support/peace piece/Piece Data/video-player
set -euo pipefail

SCRIPTS="$(cd "$(dirname "$0")" && pwd -P)"
ENGINES=(melotts supertonic kokoro-ko qwen3)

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
ENV_ROOT="$DATA/video-env"
SETTINGS="$DATA/settings/modules/video-player"
MELOTTS_SOURCE="${MELOTTS_SOURCE:-git+https://github.com/myshell-ai/MeloTTS.git}"
# 확인한 버전으로 고정한다(Supertonic 은 공식 저장소가 보관 상태라 더 바뀌지 않는다).
SUPERTONIC_PACKAGE="supertonic==1.3.1"
KOKORO_PACKAGE="kokoro==0.9.4"
MLX_AUDIO_PACKAGE="mlx-audio==0.6.12"
# 피스가 앱에서 실행하면 PATH 가 짧다. Homebrew 경로를 더한다.
export PATH="$PATH:/opt/homebrew/bin:/usr/local/bin"

is_engine() {
  local name
  for name in "${ENGINES[@]}"; do [[ "$name" == "$1" ]] && return 0; done
  return 1
}

engine_label() {
  case "$1" in
    melotts) echo "MeloTTS" ;;
    supertonic) echo "Supertonic" ;;
    kokoro-ko) echo "Kokoro 한국어(Canora)" ;;
    qwen3) echo "Qwen3-TTS (MLX)" ;;
  esac
}

# melotts 는 1차 버전과 같은 경로를 그대로 쓴다(이미 세팅한 환경을 다시 받지 않게).
engine_dir() {
  if [[ "$1" == "melotts" ]]; then echo "$ENV_ROOT"; else echo "$ENV_ROOT/$1"; fi
}
engine_py() { echo "$(engine_dir "$1")/venv/bin/python"; }
engine_ready() { echo "$(engine_dir "$1")/ready"; }

configured_engine() {
  local value=""
  if [[ -f "$SETTINGS/ttsEngine" ]]; then
    value="$(tr -d '[:space:]' < "$SETTINGS/ttsEngine")"
  fi
  if [[ -n "$value" ]] && is_engine "$value"; then echo "$value"; else echo "melotts"; fi
}

is_apple_silicon() {
  [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]]
}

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

# 가상환경에 모듈이 있는지(import 하지 않고 찾기만 해서 빠르다).
has_module() {
  local py="$1"
  shift
  [[ -x "$py" ]] && "$py" -c "import importlib.util as u, sys; sys.exit(0 if all(u.find_spec(m) for m in sys.argv[1:]) else 1)" "$@" >/dev/null 2>&1
}

engine_module() {
  case "$1" in
    melotts) echo "melo" ;;
    supertonic) echo "supertonic" ;;
    kokoro-ko) echo "kokoro" ;;
    qwen3) echo "mlx_audio" ;;
  esac
}

unidic_ready() {
  local py="$1"
  [[ -x "$py" ]] && "$py" -c "import os, sys, unidic; sys.exit(0 if os.path.isfile(os.path.join(unidic.DICDIR, 'mecabrc')) else 1)" >/dev/null 2>&1
}

# 엔진 한 줄 상태. 준비됐으면 0.
engine_status() {
  local engine="$1" py ready
  py="$(engine_py "$engine")"
  ready="$(engine_ready "$engine")"
  local line="엔진 $engine ($(engine_label "$engine")):"
  if [[ "$engine" == "qwen3" ]] && ! is_apple_silicon; then
    echo "$line 미지원 — Apple Silicon Mac 에서만 동작"
    return 1
  fi
  if [[ ! -x "$py" ]]; then echo "$line 설치 안 됨"; return 1; fi
  if ! has_module "$py" "$(engine_module "$engine")"; then echo "$line 패키지 없음 ($(engine_dir "$engine")/venv)"; return 1; fi
  if [[ "$engine" == "melotts" ]] && ! unidic_ready "$py"; then echo "$line unidic 사전 없음"; return 1; fi
  if [[ ! -f "$ready" ]]; then echo "$line 설치됨, 합성 확인 안 함"; return 1; fi
  echo "$line 준비됨 — $("$py" --version 2>&1), 합성 확인 $(head -n 1 "$ready")"
  return 0
}

check() {
  local ok=0 ffmpeg engine configured
  configured="$(configured_engine)"
  echo "데이터 폴더: $DATA"
  ffmpeg="$(ffmpeg_path)"
  if [[ -n "$ffmpeg" ]]; then echo "ffmpeg: $ffmpeg (자막·글자 필터 있음)"; else echo "ffmpeg: 자막(libass)·글자 필터가 있는 ffmpeg 없음"; ok=1; fi
  # 슬라이드 렌더러(slides.py 와 같은 순서). 없어도 단순 슬라이드(제목·이미지)는 만들 수 있다.
  local browser
  browser="$(python3 -c 'import sys; sys.path.insert(0, sys.argv[1]); import slides; print(slides.find_browser() or "")' "$SCRIPTS" 2>/dev/null || true)"
  if [[ -n "$browser" ]]; then echo "슬라이드: $browser (본문·단계 슬라이드)"; else echo "슬라이드: 브라우저 없음 — 제목·이미지 슬라이드만(본문 슬라이드는 Google Chrome 필요)"; fi
  echo "설정된 엔진: $configured"
  for engine in "${ENGINES[@]}"; do
    if engine_status "$engine"; then :; else
      for target in "${TARGETS[@]}"; do [[ "$target" == "$engine" ]] && ok=1; done
    fi
  done
  if [[ $ok -eq 0 ]]; then
    echo "상태: 준비됨 (${TARGETS[*]})"
  else
    local how="\"$SCRIPTS/setup-env.sh\" --engine ${TARGETS[0]}"
    [[ ${#TARGETS[@]} -gt 1 ]] && how="\"$SCRIPTS/setup-env.sh\" --all"
    echo "상태: 세팅 필요 (${TARGETS[*]}) — 설정 화면의 '환경 세팅'(설정된 엔진) 또는 터미널에서 $how"
  fi
  return $ok
}

# ---------- 인자 ----------

MODE="install"
TARGETS=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --check) MODE="check" ;;
    --all) TARGETS=("${ENGINES[@]}") ;;
    --engine)
      [[ $# -ge 2 ]] || { echo "--engine 뒤에 엔진 이름이 필요합니다(${ENGINES[*]})" >&2; exit 2; }
      is_engine "$2" || { echo "알 수 없는 엔진: $2 (${ENGINES[*]} 중 하나)" >&2; exit 2; }
      TARGETS=("$2")
      shift
      ;;
    -h|--help) sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "알 수 없는 옵션: $1 (--engine <이름>, --all, --check)" >&2; exit 2 ;;
  esac
  shift
done
if [[ ${#TARGETS[@]} -eq 0 ]]; then TARGETS=("$(configured_engine)"); fi

if [[ "$MODE" == "check" ]]; then
  check
  exit $?
fi

# ---------- 설치 ----------

echo "== Video Player 영상 생성 환경 세팅: ${TARGETS[*]}"
echo "데이터 폴더: $DATA"

if [[ "$(uname -s)" != "Darwin" ]]; then echo "macOS 에서만 지원합니다." >&2; exit 1; fi
if ! command -v brew >/dev/null 2>&1; then
  echo "Homebrew 가 필요합니다: https://brew.sh 를 설치한 뒤 다시 실행하세요." >&2
  exit 1
fi
mkdir -p "$ENV_ROOT"

if [[ -z "$(ffmpeg_path)" ]]; then
  echo "== ffmpeg-full 설치(자막·글자 필터 포함, keg-only 라 기존 ffmpeg 와 충돌하지 않음)"
  brew install ffmpeg-full
fi
FFMPEG_BIN="$(ffmpeg_path)"
if [[ -z "$FFMPEG_BIN" ]]; then echo "ffmpeg-full 을 설치했지만 자막 필터를 찾지 못했습니다." >&2; exit 1; fi
echo "ffmpeg: $FFMPEG_BIN"
export FFMPEG="$FFMPEG_BIN"

if ! command -v uv >/dev/null 2>&1; then
  echo "== uv 설치"
  brew install uv
fi

make_venv() {
  local engine="$1" py
  py="$(engine_py "$engine")"
  if [[ ! -x "$py" ]]; then
    echo "== [$engine] Python 3.11 가상환경 생성"
    mkdir -p "$(engine_dir "$engine")"
    uv venv --python 3.11 "$(engine_dir "$engine")/venv"
  fi
}

install_melotts() {
  local PY ENV_DIR
  PY="$(engine_py melotts)"
  ENV_DIR="$(engine_dir melotts)"
  make_venv melotts
  if ! has_module "$PY" melo; then
    echo "== [melotts] MeloTTS 설치(PyTorch 포함, 수 GB 를 내려받습니다)"
    uv pip install --python "$PY" pip "setuptools<81" wheel
    uv pip install --python "$PY" "melotts @ $MELOTTS_SOURCE"
  fi

  # librosa 가 pkg_resources 를 쓰는데 setuptools 81 부터 빠졌다. 이미 만든 환경도 고친다.
  if ! "$PY" -c "import pkg_resources" >/dev/null 2>&1; then
    echo "== [melotts] setuptools 81 미만으로 맞추기(pkg_resources)"
    uv pip install --python "$PY" "setuptools<81"
  fi

  # MeloTTS 는 일본어용 mecab-python3(폴더 MeCab)와 한국어 g2pkk 용 python-mecab-ko(폴더 mecab)를 함께 쓴다.
  # macOS 는 대소문자를 구분하지 않아 같은 site-packages 에 두면 한 폴더로 겹쳐 둘 다 깨진다.
  # python-mecab-ko 는 따로 설치하고 .pth 로 경로만 더한다(import 는 대소문자를 정확히 비교하므로 경로가 다르면 구분된다).
  if ! "$PY" -c "import MeCab, mecab; MeCab.Tagger; mecab.MeCab" >/dev/null 2>&1; then
    echo "== [melotts] 한국어·일본어 형태소 분석기 분리 설치(mecab)"
    local MECAB_KO="$ENV_DIR/mecab-ko" SITE MECAB3_VER
    SITE="$("$PY" -c "import sysconfig; print(sysconfig.get_paths()['purelib'])")"
    # 겹친 폴더를 지우고 mecab-python3 를 다시 깐다(먼저 지우지 않으면 python-mecab-ko 제거가 MeCab 파일을 지운다).
    uv pip uninstall --python "$PY" python-mecab-ko >/dev/null 2>&1 || true
    rm -rf "$SITE/MeCab" "$SITE/mecab"
    MECAB3_VER="$("$PY" -c "import importlib.metadata as m; print(m.version('mecab-python3'))" 2>/dev/null || echo "")"
    uv pip install --python "$PY" --reinstall "mecab-python3${MECAB3_VER:+==$MECAB3_VER}" python-mecab-ko-dic
    rm -rf "$MECAB_KO"
    uv pip install --python "$PY" --no-deps --target "$MECAB_KO" python-mecab-ko
    echo "$MECAB_KO" > "$SITE/video_player_mecab_ko.pth"
    if ! "$PY" -c "import MeCab, mecab; MeCab.Tagger; mecab.MeCab" >/dev/null 2>&1; then
      echo "mecab 설치를 확인하지 못했습니다." >&2
      exit 1
    fi
  fi

  if ! unidic_ready "$PY"; then
    echo "== [melotts] unidic 사전 내려받기"
    "$PY" -m unidic download
  fi
}

install_supertonic() {
  make_venv supertonic
  if ! has_module "$(engine_py supertonic)" supertonic; then
    echo "== [supertonic] Supertonic 설치(ONNX Runtime, 수백 MB)"
    uv pip install --python "$(engine_py supertonic)" "$SUPERTONIC_PACKAGE"
  fi
}

install_kokoro() {
  make_venv kokoro-ko
  if ! has_module "$(engine_py kokoro-ko)" kokoro huggingface_hub; then
    echo "== [kokoro-ko] Kokoro 설치(PyTorch 포함, 1 GB 이상을 내려받습니다)"
    uv pip install --python "$(engine_py kokoro-ko)" "$KOKORO_PACKAGE" huggingface_hub
  fi
}

install_qwen3() {
  if ! is_apple_silicon; then
    echo "qwen3 엔진은 Apple Silicon Mac 에서만 동작합니다(MLX)." >&2
    exit 1
  fi
  make_venv qwen3
  if ! has_module "$(engine_py qwen3)" mlx_audio; then
    echo "== [qwen3] mlx-audio 설치(MLX, 수백 MB)"
    uv pip install --python "$(engine_py qwen3)" "$MLX_AUDIO_PACKAGE"
  fi
}

verify_engine() {
  local engine="$1" ready sample
  ready="$(engine_ready "$engine")"
  if [[ -f "$ready" ]]; then return 0; fi
  echo "== [$engine] 한국어 합성 확인(처음에는 모델을 내려받습니다)"
  sample="$(engine_dir "$engine")/sample.wav"
  "$(engine_py "$engine")" "$SCRIPTS/tts.py" --engine "$engine" --text "영상 생성 환경이 준비되었습니다." --out "$sample"
  date "+%Y-%m-%d %H:%M:%S $(engine_label "$engine")" > "$ready"
}

for engine in "${TARGETS[@]}"; do
  case "$engine" in
    melotts) install_melotts ;;
    supertonic) install_supertonic ;;
    kokoro-ko) install_kokoro ;;
    qwen3) install_qwen3 ;;
  esac
  verify_engine "$engine"
done
echo
check
