"""슬라이드 만들기: 장면의 본문 필드(요점·코드·인용·표·HTML·이미지)로 HTML 슬라이드를 짓고
헤드리스 브라우저(Chrome·Chromium·Edge·Brave)로 PNG 를 찍는다. make_video.py 가 쓴다. 표준 라이브러리만 쓴다.

단계 표시(reveal): 요점·표 행·코드 단계마다 "몇 번째 문장에서 나타나는지"(at)를 정하고, 문장 시작 시각마다
슬라이드 상태(PNG)를 바꿔 말에 맞춰 하나씩 보이거나 강조된다.
"""

import html
import json
import os
import re
import shutil
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

BROWSER_APPS = ["Google Chrome.app/Contents/MacOS/Google Chrome",
                "Chromium.app/Contents/MacOS/Chromium",
                "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                "Brave Browser.app/Contents/MacOS/Brave Browser"]
COLOR = re.compile(r"^#[0-9A-Fa-f]{6}$")
BODY_KINDS = ("bullets", "stats", "code", "quote", "table", "html")
REVEALS = ("none", "build", "highlight")
LAYOUTS = ("auto", "cover")
BULLET_STYLES = ("cards", "list")
THEMES = ("auto", "dark", "light")
MAX_ITEMS = 8
PARALLEL = 4


class SlideError(Exception):
    """사용자에게 그대로 보일 슬라이드 오류."""


# ---------- 브라우저 ----------


def find_browser():
    """VIDEO_PLAYER_BROWSER → /Applications·~/Applications 의 Chrome·Chromium·Edge·Brave. 없으면 None."""
    explicit = os.environ.get("VIDEO_PLAYER_BROWSER")
    if explicit:
        return explicit if os.access(explicit, os.X_OK) else None
    for root in ("/Applications", str(Path.home() / "Applications")):
        for app in BROWSER_APPS:
            path = os.path.join(root, app)
            if os.access(path, os.X_OK):
                return path
    return None


def screenshot(browser, page, out, size, profile):
    width, height = size
    command = [browser, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--mute-audio",
               "--no-first-run", "--no-default-browser-check", "--disable-extensions",
               "--allow-file-access-from-files", "--force-device-scale-factor=1",
               "--user-data-dir={}".format(profile), "--window-size={},{}".format(width, height),
               "--virtual-time-budget=4000", "--screenshot={}".format(out), page.as_uri()]
    result = subprocess.run(command, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=120)
    if result.returncode != 0 or not out.is_file():
        tail = result.stderr.decode("utf-8", "replace").strip().splitlines()[-3:]
        raise SlideError("슬라이드 찍기 실패({}): {}".format(out.name, " / ".join(tail)))


def render_pages(browser, pages, size, work):
    """[(html 문자열, 출력 PNG 경로)] → PNG. 브라우저 프로필은 작업마다 따로(동시 실행)."""
    root = Path(tempfile.mkdtemp(prefix="profiles-", dir=str(work)))

    def one(job):
        number, (markup, out) = job
        page = out.with_suffix(".html")
        page.write_text(markup, encoding="utf-8")
        screenshot(browser, page, out, size, root / str(number % PARALLEL))
        return out

    # 같은 프로필을 두 프로세스가 동시에 쓰지 않도록 프로필 번호마다 차례로 돈다.
    lanes = [[(n, job) for n, job in enumerate(pages) if n % PARALLEL == lane] for lane in range(PARALLEL)]
    try:
        with ThreadPoolExecutor(max_workers=PARALLEL) as pool:
            for future in [pool.submit(lambda lane: [one(job) for job in lane], lane) for lane in lanes if lane]:
                future.result()
    finally:
        shutil.rmtree(str(root), ignore_errors=True)


# ---------- 장면 필드 ----------


def text(value, where, limit=300, required=True, single_line=True):
    if value is None and not required:
        return None
    if not isinstance(value, str) or not value.strip():
        raise SlideError("{} 는 비어 있지 않은 문자열이어야 합니다.".format(where))
    value = value.strip()
    if single_line:
        value = " ".join(value.split())
    if len(value) > limit:
        raise SlideError("{} 가 너무 깁니다({}자 이하).".format(where, limit))
    return value


def at_value(value, where, sentence_count):
    if value is None:
        return None
    if not isinstance(value, int) or isinstance(value, bool) or not 1 <= value <= sentence_count:
        raise SlideError("{}.at 은 1~{}(이 장면의 문장 번호)여야 합니다: {}".format(where, sentence_count, value))
    return value


def line_set(value, where, line_count):
    """코드 단계의 줄: 3, "1-3,5", [1, "4-6"] → 줄 번호 집합(1부터)."""
    parts = value if isinstance(value, list) else [value]
    lines = set()
    for part in parts:
        for piece in (str(part).split(",") if isinstance(part, str) else [part]):
            piece = str(piece).strip()
            match = re.fullmatch(r"(\d+)(?:-(\d+))?", piece)
            if not match:
                raise SlideError("{} 의 줄 지정이 올바르지 않습니다: {}".format(where, part))
            first, last = int(match.group(1)), int(match.group(2) or match.group(1))
            if not 1 <= first <= last <= line_count:
                raise SlideError("{} 의 줄 범위가 코드 줄 수(1~{})를 벗어납니다: {}".format(where, line_count, piece))
            lines.update(range(first, last + 1))
    return sorted(lines)


def parse_deck(spec):
    """최상위 슬라이드 옵션."""
    theme = spec.get("theme", "auto")
    if theme not in THEMES:
        raise SlideError("theme 은 {} 중 하나여야 합니다: {}".format("·".join(THEMES), theme))
    accent = spec.get("accent")
    if accent is not None and (not isinstance(accent, str) or not COLOR.match(accent)):
        raise SlideError("accent 는 #RRGGBB 형식이어야 합니다: {}".format(accent))
    css = spec.get("css")
    if css is not None and not isinstance(css, str):
        raise SlideError("css 는 문자열이어야 합니다.")
    style = spec.get("bulletStyle", "cards")
    if style not in BULLET_STYLES:
        raise SlideError("bulletStyle 은 {} 중 하나여야 합니다: {}".format("·".join(BULLET_STYLES), style))
    flags = {}
    for key in ("pageNumbers", "progress"):
        value = spec.get(key, True)
        if not isinstance(value, bool):
            raise SlideError("{} 는 true·false 여야 합니다.".format(key))
        flags[key] = value
    return {"theme": theme, "accent": accent, "css": css or "", "bulletStyle": style, "pageNumbers": flags["pageNumbers"],
            "progress": flags["progress"], "fancy": any(k in spec for k in ("theme", "accent", "css"))}


def parse_layout(raw, where, sentence_count):
    """장면의 슬라이드 필드를 검사해 layout 사전으로. 본문(bullets·code·quote·table·html)은 하나만."""
    kinds = [k for k in BODY_KINDS if raw.get(k) is not None]
    if len(kinds) > 1:
        raise SlideError("{} 에는 {} 중 하나만 쓸 수 있습니다(지금: {}).".format(where, "·".join(BODY_KINDS), ", ".join(kinds)))
    layout = raw.get("layout", "auto")
    if layout not in LAYOUTS:
        raise SlideError("{}.layout 은 {} 중 하나여야 합니다: {}".format(where, "·".join(LAYOUTS), layout))
    reveal = raw.get("reveal", "none")
    if reveal not in REVEALS:
        raise SlideError("{}.reveal 은 {} 중 하나여야 합니다: {}".format(where, "·".join(REVEALS), reveal))
    style = raw.get("bulletStyle")
    if style is not None and style not in BULLET_STYLES:
        raise SlideError("{}.bulletStyle 은 {} 중 하나여야 합니다: {}".format(where, "·".join(BULLET_STYLES), style))
    result = {"kind": kinds[0] if kinds else None, "layout": layout, "reveal": reveal, "items": [], "bulletStyle": style,
              "subtitle": text(raw.get("subtitle"), where + ".subtitle", 120, required=False),
              "kicker": text(raw.get("kicker"), where + ".kicker", 60, required=False),
              "caption": text(raw.get("caption"), where + ".caption", 120, required=False)}
    kind = result["kind"]
    ats = []
    if kind == "bullets":
        bullets = raw["bullets"]
        if not isinstance(bullets, list) or not 1 <= len(bullets) <= MAX_ITEMS:
            raise SlideError("{}.bullets 는 요점 1~{}개 배열이어야 합니다.".format(where, MAX_ITEMS))
        for number, item in enumerate(bullets):
            spot = "{}.bullets[{}]".format(where, number)
            if isinstance(item, str):
                item = {"text": item}
            if not isinstance(item, dict):
                raise SlideError("{} 는 문자열 또는 {{text, sub, at}} 객체여야 합니다.".format(spot))
            sub = item.get("sub") or []
            if not isinstance(sub, list) or len(sub) > 4:
                raise SlideError("{}.sub 는 하위 요점 4개 이하 배열이어야 합니다.".format(spot))
            result["items"].append({"text": text(item.get("text"), spot + ".text", 120),
                                    "icon": text(item.get("icon"), spot + ".icon", 4, required=False),
                                    "sub": [text(s, "{}.sub[{}]".format(spot, n), 100) for n, s in enumerate(sub)]})
            ats.append(at_value(item.get("at"), spot, sentence_count))
    elif kind == "stats":
        stats = raw["stats"]
        if not isinstance(stats, list) or not 1 <= len(stats) <= 4:
            raise SlideError("{}.stats 는 숫자 타일 1~4개 배열이어야 합니다.".format(where))
        for number, item in enumerate(stats):
            spot = "{}.stats[{}]".format(where, number)
            if not isinstance(item, dict):
                raise SlideError("{} 는 {{value, label, note, at}} 객체여야 합니다.".format(spot))
            result["items"].append({"value": text(item.get("value"), spot + ".value", 12),
                                    "label": text(item.get("label"), spot + ".label", 40),
                                    "note": text(item.get("note"), spot + ".note", 60, required=False)})
            ats.append(at_value(item.get("at"), spot, sentence_count))
    elif kind == "code":
        code = raw["code"]
        if isinstance(code, str):
            code = {"text": code}
        if not isinstance(code, dict) or not isinstance(code.get("text"), str) or not code["text"].strip():
            raise SlideError("{}.code 는 문자열 또는 {{text, lang, title, steps}} 객체여야 합니다.".format(where))
        lines = code["text"].strip("\n").expandtabs(4).split("\n")
        if len(lines) > 30:
            raise SlideError("{}.code 는 30줄 이하로 씁니다(지금 {}줄).".format(where, len(lines)))
        steps = code.get("steps") or []
        if not isinstance(steps, list) or len(steps) > MAX_ITEMS:
            raise SlideError("{}.code.steps 는 단계 {}개 이하 배열이어야 합니다.".format(where, MAX_ITEMS))
        for number, step in enumerate(steps):
            spot = "{}.code.steps[{}]".format(where, number)
            at = None
            if isinstance(step, dict):
                at = at_value(step.get("at"), spot, sentence_count)
                step = step.get("lines")
            if step is None:
                raise SlideError("{} 에 lines 가 필요합니다.".format(spot))
            result["items"].append({"lines": line_set(step, spot, len(lines))})
            ats.append(at)
        result["code"] = {"lines": lines,
                          "lang": text(code.get("lang"), where + ".code.lang", 20, required=False),
                          "title": text(code.get("title"), where + ".code.title", 60, required=False)}
        if steps:
            result["reveal"] = "highlight"  # 코드 단계는 늘 줄 강조
    elif kind == "quote":
        result["quote"] = text(raw["quote"], where + ".quote", 200)
        result["cite"] = text(raw.get("cite"), where + ".cite", 80, required=False)
    elif kind == "table":
        table = raw["table"]
        if not isinstance(table, dict) or not isinstance(table.get("rows"), list) or not table["rows"]:
            raise SlideError("{}.table 은 {{columns, rows}} 객체여야 합니다(rows 는 비어 있지 않은 배열).".format(where))
        columns = table.get("columns") or []
        if not isinstance(columns, list):
            raise SlideError("{}.table.columns 는 배열이어야 합니다.".format(where))
        first = table["rows"][0]
        width = len(columns) or (len(first) if isinstance(first, list) else 0)
        if not 1 <= width <= 6 or len(table["rows"]) > MAX_ITEMS:
            raise SlideError("{}.table 은 열 1~6개, 행 {}개 이하여야 합니다.".format(where, MAX_ITEMS))
        rows = []
        for number, row in enumerate(table["rows"]):
            if not isinstance(row, list) or len(row) != width:
                raise SlideError("{}.table.rows[{}] 는 칸 {}개 배열이어야 합니다.".format(where, number, width))
            rows.append([text(str(cell), "{}.table.rows[{}]".format(where, number), 80) for cell in row])
            result["items"].append({"row": number})
            ats.append(None)
        result["table"] = {"columns": [text(str(c), where + ".table.columns", 40) for c in columns], "rows": rows}
    elif kind == "html":
        result["html"] = text(raw["html"], where + ".html", 20000, single_line=False)
    if result["reveal"] != "none" and not result["items"]:
        raise SlideError("{}.reveal 은 bullets·stats·table·code.steps 가 있을 때만 씁니다.".format(where))
    if result["items"]:
        result["at"] = assign_at(ats, sentence_count)
    return result


def assign_at(ats, sentence_count):
    """at 이 없는 항목은 장면의 마지막 문장들에 하나씩 맞춘다(문장이 더 많으면 앞 문장은 도입).
    항목이 문장보다 많으면 남는 항목은 마지막 문장에 함께 나온다."""
    offset = max(0, sentence_count - len(ats))
    return [at if at is not None else min(sentence_count, offset + number + 1) for number, at in enumerate(ats)]


def uses_slides(deck, layouts):
    """브라우저 렌더러가 꼭 있어야 하는 장면 JSON 인가(새 필드를 썼는가)."""
    return deck["fancy"] or any(l["kind"] or l["subtitle"] or l["caption"] or l.get("kicker") or l["layout"] != "auto"
                                for l in layouts)


# ---------- 단계 ----------


def states(layout, sentence_count):
    """[(문장 번호, 상태)] — 상태가 바뀌는 문장마다 하나. 첫 항목은 장면 시작(문장 1 이전 포함)."""
    if not layout["items"] or layout["reveal"] == "none":
        return [(1, {"visible": None, "current": set()})]
    at = layout["at"]
    result = []
    for sentence in range(1, sentence_count + 1):
        shown = [n for n, a in enumerate(at) if a <= sentence]
        latest = max((at[n] for n in shown), default=None)
        current = {n for n in shown if at[n] == latest} if latest is not None else set()
        visible = set(shown) if layout["reveal"] == "build" else None
        state = {"visible": visible, "current": current}
        if not result or result[-1][1] != state:
            result.append((sentence, state))
    return result


# ---------- HTML ----------


def luminance(color):
    r, g, b = (int(color[i:i + 2], 16) / 255.0 for i in (1, 3, 5))
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def palette(deck, background):
    light = deck["theme"] == "light" or (deck["theme"] == "auto" and luminance(background) > 0.55)
    if light:
        return {"bg": background, "fg": "#1C1F26", "muted": "rgba(28,31,38,0.62)", "panel": "rgba(0,0,0,0.045)",
                "line": "rgba(0,0,0,0.10)", "accent": deck["accent"] or "#2F6FEB", "codebg": "#1E2430",
                "glow": "0.10", "card": "rgba(255,255,255,0.72)", "shadow": "rgba(20,30,60,0.10)"}
    return {"bg": background, "fg": "#FFFFFF", "muted": "rgba(255,255,255,0.66)", "panel": "rgba(255,255,255,0.07)",
            "line": "rgba(255,255,255,0.14)", "accent": deck["accent"] or "#6CB4FF", "codebg": "rgba(0,0,0,0.32)",
            "glow": "0.30", "card": "rgba(255,255,255,0.06)", "shadow": "rgba(0,0,0,0.35)"}


def inline(value):
    """이스케이프 뒤 **굵게** 와 `코드` 만 꾸민다."""
    value = html.escape(value)
    value = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", value)
    return re.sub(r"`(.+?)`", r"<code>\1</code>", value)


CSS = """
*{box-sizing:border-box;margin:0;padding:0}
html,body{width:100vw;height:100vh;overflow:hidden}
body{background:var(--bg);color:var(--fg);word-break:keep-all;font-family:"Apple SD Gothic Neo","Pretendard","Noto Sans KR",sans-serif;-webkit-font-smoothing:antialiased}
/* 배경: 강조색·보라·청록 오로라와 옅은 점 격자 */
.aurora{position:absolute;inset:0;overflow:hidden;z-index:-1}
.aurora i{position:absolute;border-radius:50%;filter:blur(9vmin);opacity:var(--glow)}
.aurora i:nth-child(1){width:70vmin;height:70vmin;left:-14vmin;top:-26vmin;background:var(--accent)}
.aurora i:nth-child(2){width:80vmin;height:60vmin;right:-18vmin;bottom:-20vmin;background:#A78BFA}
.aurora i:nth-child(3){width:55vmin;height:45vmin;left:38vw;bottom:-24vmin;background:#2DD4BF;opacity:calc(var(--glow)*.7)}
.aurora b{position:absolute;inset:0;background-image:radial-gradient(color-mix(in srgb, var(--fg) 12%, transparent) 1px, transparent 1.3px);
 background-size:4.4vmin 4.4vmin;-webkit-mask-image:linear-gradient(180deg,transparent,#000 30%,#000 70%,transparent)}
.top{position:absolute;left:5vw;right:5vw;top:3.6vh;display:flex;justify-content:space-between;align-items:center;
 font-size:2.6vmin;color:var(--muted);letter-spacing:.02em}
.top .section{display:flex;align-items:center;gap:1vmin}
.top .section:before{content:"";width:1.1vmin;height:1.1vmin;border-radius:50%;background:var(--accent)}
.page{font-variant-numeric:tabular-nums}
.head{position:absolute;left:5vw;right:5vw;top:10vh}
h1{font-size:calc(var(--hfit,1)*7vmin);font-weight:800;line-height:1.2;white-space:nowrap;overflow:hidden;letter-spacing:-.02em;
 background:linear-gradient(180deg,var(--fg) 30%,color-mix(in srgb, var(--accent) 55%, var(--fg)));-webkit-background-clip:text;color:transparent}
.head h1:after{content:"";display:block;width:7vmin;height:.7vmin;border-radius:.35vmin;margin-top:1.4vh;
 background:linear-gradient(90deg,var(--accent),#A78BFA)}
.sub{margin-top:1.2vh;font-size:3.4vmin;color:var(--muted)}
.body{position:absolute;left:5vw;right:5vw;top:calc(10vh + var(--headh));bottom:20vh;display:flex;gap:4vw;align-items:stretch;
 font-size:calc(var(--fit,1)*4.6vmin)}
.body{--codearea:90vw}.body.split{--codearea:49vw}
.main{flex:1 1 0;min-width:0;display:flex;flex-direction:column;justify-content:center;overflow:hidden}
.side{flex:0 0 46%;display:flex;flex-direction:column;justify-content:center;align-items:center;min-height:0}
.side img,.only img{max-width:100%;max-height:100%;object-fit:contain;border-radius:1.6vmin;border:.25vmin solid var(--line);
 box-shadow:0 2vmin 6vmin var(--shadow),0 0 0 .6vmin color-mix(in srgb, var(--accent) 10%, transparent)}
.only{flex:1;display:flex;flex-direction:column;align-items:center;justify-content:center;min-height:0}
.only img{flex:1 1 auto;min-height:0}
.caption{margin-top:1.4vh;font-size:.62em;color:var(--muted);text-align:center}
ul.points{list-style:none;display:flex;flex-direction:column;gap:.9em}
ul.points>li{display:flex;gap:.7em;align-items:baseline;line-height:1.35;transition:none}
ul.points>li:before{content:"";flex:0 0 .42em;height:.42em;border-radius:.12em;background:var(--accent);transform:translateY(-.12em)}
ul.points li ul{list-style:none;margin-top:.35em;font-size:.78em;color:var(--muted);display:flex;flex-direction:column;gap:.25em}
ul.points li ul li:before{content:"– "}
/* 요점 카드: 화면 폭을 나눠 채운다 */
.cards{display:grid;grid-template-columns:repeat(var(--cols),minmax(0,1fr));grid-auto-rows:minmax(min-content,var(--rowmax,24vh));
 gap:2.4vmin;align-content:center;height:100%}
.cards>.card{position:relative;background:linear-gradient(160deg,color-mix(in srgb, var(--accent) 9%, var(--card)),var(--card));
 border:.2vmin solid var(--line);border-radius:2.2vmin;padding:1em 1.3em;line-height:1.35;word-break:keep-all;
 box-shadow:0 1.6vmin 4vmin var(--shadow),inset 0 .2vmin 0 rgba(255,255,255,.06);overflow:hidden;display:flex;gap:.9em;align-items:center}
.cards>.card .no{flex:0 0 auto;width:1.9em;height:1.9em;border-radius:.55em;display:flex;align-items:center;justify-content:center;
 font-size:.8em;font-weight:800;color:var(--bg);background:linear-gradient(135deg,var(--accent),#A78BFA)}
.cards>.card .ico{flex:0 0 auto;width:2.3em;height:2.3em;border-radius:.65em;display:flex;align-items:center;justify-content:center;
 font-size:1.25em;background:color-mix(in srgb, var(--accent) 16%, transparent);border:.15vmin solid color-mix(in srgb, var(--accent) 35%, transparent)}
.cards>.card .txt{min-width:0;font-weight:600}
.cards.col1>.card{padding:.8em 1.3em}
.stat.dim{opacity:.5}
.stats{display:grid;grid-template-columns:repeat(var(--cols),minmax(0,1fr));gap:2.4vmin;align-content:center;height:100%;
 grid-auto-rows:minmax(min-content,34vh)}
.stat{position:relative;background:linear-gradient(160deg,color-mix(in srgb, var(--accent) 10%, var(--card)),var(--card));
 border:.2vmin solid var(--line);border-radius:2.4vmin;padding:1em 1.2em;display:flex;flex-direction:column;justify-content:center;
 box-shadow:0 1.6vmin 4vmin var(--shadow);word-break:keep-all;overflow:hidden}
.stat .v{font-size:2.5em;font-weight:900;line-height:1.05;letter-spacing:-.02em;white-space:nowrap;
 background:linear-gradient(180deg,#FFE08A,var(--accent));-webkit-background-clip:text;color:transparent}
.stat .l{margin-top:.45em;font-size:.82em;font-weight:700}
.stat .n{margin-top:.3em;font-size:.6em;color:var(--muted)}
.stat.current{border-color:var(--accent);box-shadow:0 0 0 .35vmin color-mix(in srgb, var(--accent) 45%, transparent),0 2vmin 6vmin color-mix(in srgb, var(--accent) 22%, transparent)}
.cards>.card ul{list-style:none;margin-top:.4em;font-size:.76em;color:var(--muted);display:flex;flex-direction:column;gap:.2em}
.cards>.card ul li:before{content:none}
.cards.col3>.card{flex-direction:column;align-items:flex-start;justify-content:center;gap:.6em}
.cards.col3>.card .txt{font-size:1.08em}
.cards>.dim{opacity:.5}
.cards>.card.current{border-color:var(--accent);font-weight:700;
 box-shadow:0 0 0 .35vmin color-mix(in srgb, var(--accent) 45%, transparent),0 2vmin 6vmin color-mix(in srgb, var(--accent) 22%, transparent)}
.cards>.card.current:after{content:"";position:absolute;left:0;top:0;bottom:0;width:.6vmin;background:var(--accent)}
.dim{opacity:.38}
.hidden{visibility:hidden}
.current{color:var(--fg)}
ul.points>li.current{font-weight:700}
ul.points>li.current:before{box-shadow:0 0 0 .22em color-mix(in srgb, var(--accent) 35%, transparent)}
strong{color:var(--accent);font-weight:700}
code{font-family:"SF Mono",Menlo,monospace;font-size:.88em;background:var(--panel);padding:.05em .3em;border-radius:.25em}
.codebox{background:var(--codebg);border:1px solid var(--line);border-radius:1.2vmin;overflow:hidden;display:flex;flex-direction:column;min-height:0}
.codebar{display:flex;justify-content:space-between;padding:.55em 1.1em;font-size:.6em;color:rgba(255,255,255,.6);border-bottom:1px solid rgba(255,255,255,.08)}
pre{font-family:"SF Mono",Menlo,monospace;font-size:.74em;line-height:1.5;padding:.8em 0;color:#E6EAF2;overflow:hidden}
pre .ln{display:block;padding:0 1.2em;white-space:pre}
pre .ln i{display:inline-block;width:2.4em;color:rgba(255,255,255,.3);font-style:normal;text-align:right;margin-right:1.2em;user-select:none}
pre .ln.current{color:#FFFFFF;background:color-mix(in srgb, var(--accent) 26%, transparent);box-shadow:inset .25em 0 0 var(--accent)}
pre .ln.dim{opacity:.4}
.quotebox{background:var(--card);border:.2vmin solid var(--line);border-radius:2.4vmin;padding:2.4em 3vw;
 box-shadow:0 2vmin 6vmin var(--shadow);position:relative}
.quotebox:before{content:"“";position:absolute;left:2vw;top:-.25em;font-size:3.4em;font-weight:900;color:var(--accent);opacity:.5}
blockquote{border-left:.5vmin solid var(--accent);padding-left:3vw;font-size:1.3em;line-height:1.45;font-weight:600}
.cite{margin-top:1em;padding-left:3vw;font-size:.7em;color:var(--muted)}
.tablebox{background:var(--card);border:.2vmin solid var(--line);border-radius:2vmin;padding:.6em 1em;box-shadow:0 2vmin 6vmin var(--shadow)}
table{border-collapse:collapse;width:100%;font-size:.9em}
th{text-align:left;color:var(--muted);font-weight:600;font-size:.82em;padding:.5em .8em;border-bottom:2px solid var(--accent)}
td{padding:.55em .8em;border-bottom:1px solid var(--line)}
tr.current td{background:color-mix(in srgb, var(--accent) 18%, transparent);font-weight:700}
.cover{position:absolute;left:8vw;right:8vw;top:0;bottom:16vh;display:flex;flex-direction:column;justify-content:center}
.head .kicker{font-size:2.4vmin;color:#FFC857;font-weight:800;letter-spacing:.04em;margin-bottom:1vh}
.cover .kicker{font-size:2.8vmin;color:#FFC857;font-weight:800;letter-spacing:.04em;margin-bottom:2vh}
.cover h1{font-size:calc(var(--hfit,1)*12vmin);font-weight:900;background:linear-gradient(180deg,var(--fg) 35%,color-mix(in srgb, var(--accent) 60%, var(--fg)));-webkit-background-clip:text;color:transparent}
.cover.withimg h1{font-size:calc(var(--hfit,1)*10vmin)}
.cover .sub{font-size:4.2vmin;margin-top:2.2vh}
.cover .rule{width:10vmin;height:.8vmin;border-radius:.4vmin;background:linear-gradient(90deg,var(--accent),#A78BFA);margin-top:4vh}
.cover.withimg{right:auto;width:42vw}
.coverimg{position:absolute;right:5vw;top:12vh;bottom:20vh;width:46vw;display:flex;flex-direction:column;align-items:center;justify-content:center}
.coverimg img{max-width:100%;max-height:100%;object-fit:contain;border-radius:1.6vmin;border:.25vmin solid var(--line);
 box-shadow:0 2vmin 6vmin var(--shadow),0 0 0 .6vmin color-mix(in srgb, var(--accent) 10%, transparent)}
.progress{position:absolute;left:0;bottom:0;height:.7vh;background:var(--accent);opacity:.85}
@media (orientation:portrait){
 .top{top:3vh}.head{top:8vh}h1{white-space:normal}
 .body{flex-direction:column-reverse;top:calc(8vh + var(--headh));bottom:17vh;font-size:calc(var(--fit,1)*5vmin)}
 .side{flex:0 0 38%;margin-bottom:2vh}.body.split{--codearea:90vw}
 .cards,.stats{grid-template-columns:minmax(0,1fr)}
 .cover.withimg{right:8vw;width:auto;bottom:50vh}.coverimg{left:8vw;right:8vw;width:auto;top:52vh;bottom:14vh}
 .cover h1{font-size:calc(var(--hfit,1)*10vmin)}
}
"""

FIT = """
<script>
// 글꼴(SF Mono 등)이 늦게 적용되면 폭이 달라지므로 글꼴 준비 뒤에 다시 맞춘다.
function pieceFit(){
  document.documentElement.style.setProperty('--hfit',1);document.documentElement.style.setProperty('--fit',1);
  var head=document.querySelector('.head'), h1=document.querySelector('h1'), body=document.querySelector('.body');
  if(h1){var s=1;while(h1.scrollWidth>h1.clientWidth+1&&s>0.45){s-=0.03;document.documentElement.style.setProperty('--hfit',s);}}
  if(head){document.documentElement.style.setProperty('--headh',(head.offsetHeight+window.innerHeight*0.035)+'px');}
  if(body){var main=body.querySelector('.main')||body, f=1;
    var inner=[].slice.call(body.querySelectorAll('pre,pre .ln,table,.custom'));
    function over(){return main.scrollHeight>main.clientHeight+1||main.scrollWidth>main.clientWidth+1||body.scrollHeight>body.clientHeight+1
      ||inner.some(function(e){return e.scrollWidth>e.clientWidth+1;});}
    while(over()&&f>0.4){f-=0.03;document.documentElement.style.setProperty('--fit',f);}}
}
pieceFit();
if(document.fonts){document.fonts.ready.then(pieceFit);}
window.addEventListener('load',pieceFit);
</script>
"""


def item_class(number, state, extra=""):
    classes = [extra] if extra else []
    if state["visible"] is not None and number not in state["visible"]:
        classes.append("hidden")
    elif number in state["current"]:
        classes.append("current")
    elif state["current"] and state["visible"] is None:
        classes.append("dim")
    return ' class="{}"'.format(" ".join(classes)) if classes else ""


def card_columns(items, split):
    """카드 열 수. 이미지 옆이거나 1개면 1열. 3개는 짧으면(16자 이하) 3열, 그 밖에는 요점이 짧으면(28자 이하) 2열,
    길면 1열(좁은 카드에서 줄이 여러 번 꺾이지 않게)."""
    count = len(items)
    longest = max(len(re.sub(r"\*\*|`", "", item["text"])) for item in items)
    if split or count == 1:
        return 1
    if count == 3 and longest <= 16:
        return 3
    return 2 if longest <= 28 else 1


def body_markup(scene, layout, state, style="cards", split=False):
    kind = layout["kind"]
    if kind == "bullets" and style == "cards":
        parts = []
        for number, item in enumerate(layout["items"]):
            sub = "".join("<li>{}</li>".format(inline(s)) for s in item["sub"])
            mark = '<span class="ico">{}</span>'.format(html.escape(item["icon"])) if item.get("icon") \
                else '<span class="no">{}</span>'.format(number + 1)
            parts.append('<div{}>{}<div class="txt">{}{}</div></div>'.format(
                item_class(number, state, "card"), mark, inline(item["text"]), "<ul>{}</ul>".format(sub) if sub else ""))
        cols = card_columns(layout["items"], split)
        rows = -(-len(parts) // cols)
        # 줄이 많으면 카드 높이 상한을 낮춰 본문 안에 들어가게 한다.
        rowmax = {1: 30, 2: 24, 3: 18, 4: 14}.get(rows, 10)
        return '<div class="cards col{}" style="--cols:{};--rowmax:{}vh">{}</div>'.format(
            cols, cols, rowmax + (8 if cols == 3 else 0), "".join(parts))
    if kind == "stats":
        tiles = []
        for number, item in enumerate(layout["items"]):
            note = '<div class="n">{}</div>'.format(inline(item["note"])) if item["note"] else ""
            tiles.append('<div{}><div class="v">{}</div><div class="l">{}</div>{}</div>'.format(
                item_class(number, state, "stat"), html.escape(item["value"]), inline(item["label"]), note))
        cols = 1 if split else min(len(tiles), 4 if len(tiles) == 4 else 3)
        if len(tiles) == 4 and not split:
            cols = 2
        return '<div class="stats" style="--cols:{}">{}</div>'.format(cols, "".join(tiles))
    if kind == "bullets":
        parts = []
        for number, item in enumerate(layout["items"]):
            sub = "".join("<li>{}</li>".format(inline(s)) for s in item["sub"])
            parts.append("<li{}><div>{}{}</div></li>".format(item_class(number, state), inline(item["text"]),
                                                              "<ul>{}</ul>".format(sub) if sub else ""))
        return '<ul class="points">{}</ul>'.format("".join(parts))
    if kind == "code":
        code = layout["code"]
        highlighted = set()
        for number in state["current"]:
            highlighted.update(layout["items"][number]["lines"])
        lines = []
        for number, line in enumerate(code["lines"], 1):
            cls = " current" if number in highlighted else (" dim" if highlighted else "")
            lines.append('<span class="ln{}"><i>{}</i>{}</span>'.format(cls, number, html.escape(line) or " "))
        bar = ""
        if code["title"] or code["lang"]:
            bar = '<div class="codebar"><span>{}</span><span>{}</span></div>'.format(
                html.escape(code["title"] or ""), html.escape(code["lang"] or ""))
        # 고정폭 글자 폭(약 0.61em)으로 가장 긴 줄이 상자에 들어가는 크기를 정한다(줄번호·여백 약 6em).
        longest = max(len(line) for line in code["lines"]) * 0.61 + 6.5
        return '<div class="codebox">{}<pre style="font-size:min(.74em, calc(var(--codearea) / {:.2f}))">{}</pre></div>'.format(
            bar, longest, "".join(lines))
    if kind == "quote":
        cite = '<div class="cite">— {}</div>'.format(inline(layout["cite"])) if layout["cite"] else ""
        return '<div class="quotebox"><blockquote>{}</blockquote>{}</div>'.format(inline(layout["quote"]), cite)
    if kind == "table":
        table = layout["table"]
        head = "".join("<th>{}</th>".format(inline(c)) for c in table["columns"])
        rows = "".join("<tr{}>{}</tr>".format(item_class(n, state), "".join("<td>{}</td>".format(inline(c)) for c in row))
                       for n, row in enumerate(table["rows"]))
        return '<div class="tablebox"><table>{}<tbody>{}</tbody></table></div>'.format("<thead><tr>{}</tr></thead>".format(head) if head else "", rows)
    if kind == "html":
        return '<div class="custom">{}</div>'.format(layout["html"])
    return ""


def slide_html(deck, scene, layout, state, total):
    colors = palette(deck, scene["background"])
    variables = ";".join("--{}:{}".format(k, v) for k, v in colors.items())
    top = '<div class="top"><div class="{}">{}</div><div class="page">{}</div></div>'.format(
        "section" if scene["section"] else "", html.escape(scene["section"] or ""),
        "{} / {}".format(scene["index"], total) if deck["pageNumbers"] else "")
    progress = '<div class="progress" style="width:{:.2f}%"></div>'.format(100.0 * scene["index"] / total) \
        if deck["progress"] else ""
    image = '<img src="{}">'.format(scene["image"].as_uri()) if scene["image"] else ""
    caption = '<div class="caption">{}</div>'.format(inline(layout["caption"])) if layout["caption"] else ""
    subtitle = '<div class="sub">{}</div>'.format(inline(layout["subtitle"])) if layout["subtitle"] else ""
    style = layout.get("bulletStyle") or deck.get("bulletStyle") or "cards"
    body = body_markup(scene, layout, state, style, split=bool(image))
    if layout["layout"] == "cover" or (not body and not image):
        label = layout.get("kicker") or scene["section"]
        kicker = '<div class="kicker">{}</div>'.format(html.escape(label)) if label else ""
        top = '<div class="top"><div></div><div class="page">{}</div></div>'.format(
            "{} / {}".format(scene["index"], total) if deck["pageNumbers"] else "")
        # 표지에 이미지가 있으면 제목은 왼쪽, 사진은 오른쪽(세로 영상은 아래).
        content = '<div class="cover{}">{}<h1>{}</h1>{}<div class="rule"></div></div>'.format(
            " withimg" if image else "", kicker, html.escape(scene["heading"]), subtitle)
        if image:
            content += '<div class="coverimg">{}{}</div>'.format(image, caption)
    else:
        split = False
        if body and image:
            inner = '<div class="main">{}</div><div class="side">{}{}</div>'.format(body, image, caption)
            split = True
        elif image:
            inner = '<div class="only">{}{}</div>'.format(image, caption)
        else:
            inner = '<div class="main">{}</div>'.format(body)
        kick = '<div class="kicker">{}</div>'.format(html.escape(layout["kicker"])) if layout.get("kicker") else ""
        content = '<div class="head">{}<h1>{}</h1>{}</div><div class="body{}">{}</div>'.format(
            kick, html.escape(scene["heading"]), subtitle, " split" if split else "", inner)
    return ('<!doctype html><html lang="ko"><head><meta charset="utf-8"><style>:root{{{}}}{}{}</style></head>'
            '<body><div class="aurora"><i></i><i></i><i></i><b></b></div>{}{}{}{}</body></html>').format(
                variables, CSS, deck["css"], top, content, progress, FIT)


# ---------- 프레임 렌더링(움직이는 슬라이드) ----------

ENTER = 1.0  # 장면이 열릴 때 제목·본문이 들어오는 구간(초). 항목이 많으면 조금 늘어난다
STEP = 0.7  # 단계(요점 등장·강조)가 바뀐 뒤 움직이는 구간(초)
COUNT = 1.0  # 숫자 타일 값이 올라가는 구간(초)

MOTION = """
<script>
// 시각 t(초)의 화면을 결정적으로 그린다. 같은 t 면 늘 같은 화면이다(전환 효과는 CSS transition 을 쓰지 않는다).
(function(){
var D = window.MOTION;
function clamp(p){return p<0?0:p>1?1:p;}
function ease(p){p=clamp(p);return 1-Math.pow(1-p,3);}
function back(p){p=clamp(p);var c=1.5;return 1+(c+1)*Math.pow(p-1,3)+c*Math.pow(p-1,2);}
function q(s){return [].slice.call(document.querySelectorAll(s));}
var items=q(D.selector), heads=q('.head .kicker,.head h1,.cover .kicker,.cover h1'), subs=q('.head .sub,.cover .sub,.cover .rule'),
    imgs=q('.side img,.only img,.coverimg img'), caps=q('.caption'), lines=q('pre .ln'), bar=document.querySelector('.progress'),
    box=q('.codebox,.quotebox,.tablebox');
var values=items.map(function(el){var v=el.querySelector('.v');if(!v)return null;var m=v.textContent.match(/^([0-9][0-9,]*)(\\.[0-9]+)?(.*)$/);
  return m?{el:v,n:parseFloat((m[1]+(m[2]||'')).replace(/,/g,'')),dec:(m[2]||'').length-1,comma:m[1].indexOf(',')>=0,rest:m[3]}:null;});
function sentenceAt(t){var s=0;for(var i=0;i<D.starts.length;i++){if(D.starts[i]<=t+1e-6)s=i+1;}return s;}
// 항목이 '지금' 인 구간: 자기 문장 시작부터 다음 항목이 나오는 문장 시작까지.
function curWeight(i,t){
  if(D.reveal==='none')return 0;
  var a=D.at[i], on=D.starts[a-1], later=D.at.filter(function(x){return x>a;}), off=later.length?D.starts[Math.min.apply(null,later)-1]:1e9;
  if(t<on)return 0; if(t<off)return ease((t-on)/0.35); return 1-ease((t-off)/0.35);
}
function appear(i){return D.reveal==='build'?D.starts[D.at[i]-1]:0.35+i*0.12;}
function fmt(v,x){var s=x.dec>0?v.toFixed(x.dec):String(Math.round(v));if(x.comma)s=s.replace(/\\B(?=(\\d{3})+(?!\\d))/g,',');return s+x.rest;}
window.render=function(t){
  heads.forEach(function(el,k){var p=ease((t-k*0.08)/0.6);el.style.opacity=p;el.style.transform='translateY('+((1-p)*3.2)+'vh)';});
  subs.forEach(function(el,k){var p=ease((t-0.15-k*0.08)/0.6);el.style.opacity=p;el.style.transform='translateY('+((1-p)*2)+'vh)';});
  imgs.forEach(function(el){var p=ease((t-0.25)/0.8);el.style.opacity=p;el.style.transform='scale('+(0.94+0.06*p)+')';});
  caps.forEach(function(el){el.style.opacity=ease((t-0.6)/0.5);});
  box.forEach(function(el){var p=ease((t-0.3)/0.7);el.style.opacity=p;el.style.transform='translateY('+((1-p)*3)+'vh)';});
  var any=0, w=items.map(function(_,i){var c=curWeight(i,t);if(c>any)any=c;return c;});
  items.forEach(function(el,i){
    var a=appear(i), p=ease((t-a)/0.55), b=back((t-a)/0.6);
    el.style.opacity=(D.reveal==='highlight'?(1-0.5*any*(1-w[i])):1)*p;
    el.style.transform='translateY('+((1-p)*3)+'vh) scale('+(0.96+0.04*b)+')';
    var c=w[i];
    if(D.card){el.style.borderColor='color-mix(in srgb, var(--accent) '+(c*100)+'%, var(--line))';
      el.style.boxShadow='0 0 0 '+(c*.35)+'vmin color-mix(in srgb, var(--accent) 45%, transparent),0 2vmin 6vmin color-mix(in srgb, var(--accent) '+(c*22)+'%, var(--shadow))';}
    else{el.style.fontWeight=c>0.5?'700':'';}
    var x=values[i]; if(x){var k=ease((t-a)/1.0);x.el.textContent=fmt(x.n*k,x);}
  });
  if(lines.length&&D.steps.length){
    var s=sentenceAt(t), cur=-1; D.at.forEach(function(a,i){if(a<=s)cur=i;});
    var hot=cur>=0?D.steps[cur]:[], tOn=cur>=0?D.starts[D.at[cur]-1]:0, k=ease((t-tOn)/0.35);
    lines.forEach(function(el,n){var on=hot.indexOf(n+1)>=0;
      el.style.background=on?'color-mix(in srgb, var(--accent) '+(26*k)+'%, transparent)':'';
      el.style.boxShadow=on?'inset '+(.25*k)+'em 0 0 var(--accent)':'';
      el.style.opacity=hot.length&&!on?1-0.6*k:1;});
  }
  if(bar){var p=ease((t-0.1)/0.9);bar.style.width=(D.prog0+(D.prog1-D.prog0)*p)+'%';}
  return 1;
};
})();
</script>
"""


def motion_html(deck, scene, layout, total, starts):
    """프레임 렌더링용 장면 HTML: 모든 항목을 그려 두고 render(t) 가 시각에 맞춰 움직인다.
    starts 는 장면 안 문장 시작 시각(초)."""
    page = slide_html(deck, scene, layout, {"visible": None, "current": set()}, total)
    kind = layout["kind"]
    style = layout.get("bulletStyle") or deck.get("bulletStyle") or "cards"
    selector = {"bullets": ".cards>.card" if style == "cards" else "ul.points>li", "stats": ".stats>.stat",
                "table": "tbody>tr"}.get(kind, ".__none")
    data = {"starts": [round(s, 3) for s in starts], "at": layout.get("at", []),
            "reveal": "highlight" if kind == "code" and layout["items"] else layout["reveal"],
            "selector": selector, "card": kind in ("bullets", "stats") and (style == "cards" or kind == "stats"),
            "steps": [item["lines"] for item in layout["items"]] if kind == "code" else [],
            "prog0": 100.0 * (scene["index"] - 1) / total, "prog1": 100.0 * scene["index"] / total}
    script = "<script>window.MOTION={};</script>".format(json.dumps(data)) + MOTION
    return page.replace("</body></html>", script + "</body></html>")


def motion_windows(layout, starts, length):
    """움직임이 있는 구간 [(시작, 끝)]. 이 구간만 30fps 로 찍고, 나머지는 정지 화면을 늘려 쓴다."""
    count = len(layout["items"])
    windows = [(0.0, ENTER + (0.12 * count if layout["reveal"] == "none" else 0) + (COUNT if layout["kind"] == "stats" else 0))]
    if layout["items"] and layout["reveal"] != "none" or layout["kind"] == "code" and layout["items"]:
        extra = COUNT if layout["kind"] == "stats" else 0
        for sentence in sorted(set(layout["at"])):
            begin = starts[sentence - 1]
            windows.append((begin, begin + STEP + extra))
            # 강조가 꺼지는 시점(다음 항목 문장)은 위에서 함께 다룬다.
    merged = []
    for begin, end in sorted(windows):
        begin, end = max(0.0, begin), min(length, end)
        if merged and begin <= merged[-1][1] + 0.1:
            merged[-1] = (merged[-1][0], max(merged[-1][1], end))
        elif end > begin:
            merged.append((begin, end))
    return merged
