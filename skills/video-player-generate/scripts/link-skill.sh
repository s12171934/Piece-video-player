#!/bin/bash
# 영상 생성 스킬을 에이전트 스킬 폴더에 링크한다.
#   link-skill.sh            ~/.claude/skills, ~/.agents/skills 에 이 스킬 폴더 링크를 만든다.
#   link-skill.sh --check    링크 상태만 출력한다. 둘 다 연결됐으면 0, 아니면 1.
#   link-skill.sh --unlink   이 스킬 폴더를 가리키는 링크만 지운다.
# 다른 곳을 가리키는 링크나 링크가 아닌 항목은 건드리지 않고 실패로 알린다.
set -euo pipefail

NAME="video-player-generate"
SKILL_DIR="$(cd "$(dirname "$0")/.." && pwd -P)"
TARGETS=("$HOME/.claude/skills/$NAME" "$HOME/.agents/skills/$NAME")

# 링크가 이 스킬 폴더를 가리키면 0.
points_here() {
  local link="$1" value resolved
  value="$(readlink "$link")" || return 1
  [[ "$value" == "$SKILL_DIR" ]] && return 0
  resolved="$(cd "$link" 2>/dev/null && pwd -P)" || return 1
  [[ "$resolved" == "$SKILL_DIR" ]]
}

mode="link"
case "${1:-}" in
  "") ;;
  --check) mode="check" ;;
  --unlink) mode="unlink" ;;
  -h|--help) sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
  *) echo "알 수 없는 옵션: $1 (--check, --unlink 중 하나)" >&2; exit 2 ;;
esac

status=0
linked=0
for target in "${TARGETS[@]}"; do
  case "$mode" in
    check)
      if [[ -L "$target" ]] && points_here "$target"; then
        echo "스킬 링크: 연결됨 — $target"
        linked=$((linked + 1))
      elif [[ -L "$target" ]]; then
        echo "스킬 링크: 다른 곳을 가리킴 — $target -> $(readlink "$target")"
        status=1
      elif [[ -e "$target" ]]; then
        echo "스킬 링크: 링크가 아닌 항목이 있음 — $target"
        status=1
      else
        echo "스킬 링크: 없음 — $target"
        status=1
      fi
      ;;
    link)
      if [[ -L "$target" ]] && points_here "$target"; then
        echo "그대로 둠(이미 연결됨): $target"
      elif [[ -L "$target" ]]; then
        echo "실패: 다른 곳을 가리키는 링크가 있어 건드리지 않음 — $target -> $(readlink "$target")" >&2
        status=1
      elif [[ -e "$target" ]]; then
        echo "실패: 링크가 아닌 항목이 있어 건드리지 않음 — $target" >&2
        status=1
      elif mkdir -p "$(dirname "$target")" && ln -s "$SKILL_DIR" "$target"; then
        echo "연결함: $target -> $SKILL_DIR"
      else
        echo "실패: 링크를 만들 수 없음 — $target" >&2
        status=1
      fi
      ;;
    unlink)
      if [[ -L "$target" ]] && points_here "$target"; then
        if rm "$target"; then
          echo "해제함: $target"
        else
          echo "실패: 링크를 지울 수 없음 — $target" >&2
          status=1
        fi
      elif [[ -L "$target" || -e "$target" ]]; then
        echo "건드리지 않음(이 스킬의 링크가 아님): $target"
      else
        echo "없음: $target"
      fi
      ;;
  esac
done

if [[ "$mode" == "check" ]]; then
  if [[ $status -eq 0 ]]; then
    echo "스킬 링크 상태: 연결됨($linked/${#TARGETS[@]}) — $SKILL_DIR"
  else
    echo "스킬 링크 상태: 연결 필요($linked/${#TARGETS[@]})"
  fi
fi
exit $status
