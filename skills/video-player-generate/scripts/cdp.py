"""헤드리스 Chrome 을 DevTools 프로토콜(--remote-debugging-pipe)로 다룬다. 표준 라이브러리만 쓴다.
프레임 렌더링(slides.motion_html 의 render(t))에서 시각마다 화면을 JPEG 로 찍는 데 쓴다."""

import base64
import json
import os
import shutil
import subprocess
import tempfile


class CdpError(Exception):
    """브라우저 조작 실패."""


class Browser:
    def __init__(self, executable, size):
        self.profile = tempfile.mkdtemp(prefix="piece-cdp-")
        to_chrome_r, to_chrome_w = os.pipe()
        from_chrome_r, from_chrome_w = os.pipe()

        def wire():
            # Chrome 은 fd 3 에서 명령을 읽고 fd 4 로 응답을 쓴다.
            os.dup2(to_chrome_r, 3)
            os.dup2(from_chrome_w, 4)

        width, height = size
        self.proc = subprocess.Popen(
            [executable, "--headless=new", "--remote-debugging-pipe", "--disable-gpu", "--hide-scrollbars",
             "--mute-audio", "--no-first-run", "--no-default-browser-check", "--disable-extensions",
             "--allow-file-access-from-files", "--force-device-scale-factor=1",
             "--user-data-dir={}".format(self.profile), "--window-size={},{}".format(width, height), "about:blank"],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            pass_fds=(3, 4), preexec_fn=wire)
        os.close(to_chrome_r)
        os.close(from_chrome_w)
        self.out = os.fdopen(to_chrome_w, "wb", buffering=0)
        self.inp = os.fdopen(from_chrome_r, "rb", buffering=0)
        self.buffer = b""
        self.next_id = 0
        self.session = None
        self.size = size

    def _read(self):
        while b"\0" not in self.buffer:
            chunk = self.inp.read(1 << 16)
            if not chunk:
                raise CdpError("브라우저가 응답 없이 끝났습니다.")
            self.buffer += chunk
        message, self.buffer = self.buffer.split(b"\0", 1)
        return json.loads(message.decode("utf-8"))

    def call(self, method, params=None, session=True, wait_event=None):
        self.next_id += 1
        message = {"id": self.next_id, "method": method, "params": params or {}}
        if session and self.session:
            message["sessionId"] = self.session
        self.out.write(json.dumps(message).encode("utf-8") + b"\0")
        result, seen = None, wait_event is None
        while result is None or not seen:
            reply = self._read()
            if reply.get("id") == self.next_id:
                if "error" in reply:
                    raise CdpError("{}: {}".format(method, reply["error"].get("message")))
                result = reply.get("result", {})
            elif wait_event and reply.get("method") == wait_event:
                seen = True
        return result

    def open(self, url):
        target = self.call("Target.createTarget", {"url": "about:blank"}, session=False)["targetId"]
        self.session = self.call("Target.attachToTarget", {"targetId": target, "flatten": True}, session=False)["sessionId"]
        width, height = self.size
        self.call("Emulation.setDeviceMetricsOverride", {"width": width, "height": height, "deviceScaleFactor": 1,
                                                          "mobile": False})
        self.call("Page.enable")
        self.call("Page.navigate", {"url": url}, wait_event="Page.loadEventFired")
        # 글꼴이 준비된 뒤 글자 맞춤(pieceFit)을 다시 돌린다.
        self.evaluate("document.fonts.ready.then(function(){if(window.pieceFit)pieceFit();return 1})", await_promise=True)

    def evaluate(self, expression, await_promise=False):
        result = self.call("Runtime.evaluate", {"expression": expression, "awaitPromise": await_promise,
                                                 "returnByValue": True})
        if result.get("exceptionDetails"):
            raise CdpError("스크립트 오류: {}".format(result["exceptionDetails"].get("text")))
        return result.get("result", {}).get("value")

    def shot(self, path, quality=92):
        data = self.call("Page.captureScreenshot", {"format": "jpeg", "quality": quality,
                                                     "optimizeForSpeed": True})["data"]
        with open(path, "wb") as handle:
            handle.write(base64.b64decode(data))

    def close(self):
        try:
            self.call("Browser.close", session=False)
        except (CdpError, OSError, ValueError):
            pass
        try:
            self.proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        for handle in (self.out, self.inp):
            try:
                handle.close()
            except OSError:
                pass
        shutil.rmtree(self.profile, ignore_errors=True)

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
