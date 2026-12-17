# 보드 변경 요청서 — Video Player 피스

이 문서는 Video Player 피스가 iPhone·macOS 보드에서 설계대로 동작하려면 보드(Peace Piece board)에 필요한 변경을 정리한다. 피스 저장소는 보드를 바꾸지 않는다. 항목마다 **근거**, **제안**, **변경 전 이 피스의 동작**을 적었다.

참고한 보드 코드·문서(읽기 전용): `ios/WebPieceScreen.swift`, `ios/WebPieceLibrary.swift`, `docs/module-contract.md`(피스 실행 인터페이스·백그라운드 실행), `docs/ios-piece-design.md`.

## 요약

| # | 대상 | 변경 | 없으면 |
| --- | --- | --- | --- |
| A | iOS | 웹 피스가 `piece.json` 에 선언한 원격 출처만 콘텐츠 규칙에서 허용 | 원격 서버 소스 전체가 동작하지 않음(이 기기 소스만 동작) |
| B | iOS | `allowsInlineMediaPlayback`, `allowsPictureInPictureMediaPlayback`, 자동 재생 정책, 오디오 세션·백그라운드 오디오 모드 | 재생이 전체 화면으로만 열림, 앱을 벗어나면 PiP·소리가 끊김 |
| C | iOS | 원격 출처가 `*.ts.net` 인 피스에 Tailscale 앱 연결 안내 | 피스의 연결 오류 문구로만 안내됨 |
| D | macOS | `runtimeBackground`(작업 중인 계약) 지원 보드 배포 | Mac 에서 피스 화면이 열려 있을 때만 공유 서버에 접속할 수 있을 수 있음 |
| E | iOS | 웹 피스 설정의 글자 항목(`"type": "text"`) | 원격 서버 주소를 피스 화면 안에서 입력해야 함 |

---

## A. 선언한 원격 출처만 허용하는 콘텐츠 규칙 예외 (iOS)

### 근거

- `WebPieceScreen.swift` 는 모든 웹 피스에 같은 콘텐츠 규칙(`peace-piece-local-resources`)을 붙인다. 이 규칙이 `^https?://`, `^wss?://` 를 모두 막는다.
- 이 피스의 원격 소스는 Mac 의 `tailscale serve` HTTPS 주소(`https://<기기>.<테일넷>.ts.net:<포트>`)로 `fetch` 하고(`GET /api/library`, `POST /api/rename` 등), `<video src="https://…/videos/…">` 로 영상을 받는다. 두 요청 모두 규칙에 막힌다.
- 본문 탐색 정책(`decidePolicyFor`)은 `file://` 만 허용하는데, `fetch` 와 미디어 요청은 본문 탐색이 아니므로 이 정책과는 관계없다. 바꿀 것은 콘텐츠 규칙뿐이다.

### 제안

1. `piece.json` 의 `ios.web` 에 원격 출처 목록을 선언한다(필드 이름은 제안).

   ```json
   "ios": {
     "web": {
       "entryPoint": "web/index.html",
       "network": ["https://*.ts.net"],
       "settings": [ … ]
     }
   }
   ```

   - 항목 형식: `https://<호스트 패턴>` 만 받는다. 호스트 패턴은 정확한 호스트 또는 맨 앞 한 단계 와일드카드(`*.ts.net`). 포트는 모두 허용. `http://`, `ws://`, 경로·쿼리는 거절한다.
   - 현재 iOS 보드의 `WebPieceManifest` 는 `Decodable` 이라 모르는 키(`network`)를 무시한다. 따라서 이 선언을 먼저 넣어도 지금 보드의 설치는 깨지지 않는다. 다만 `piece.json` 은 코디네이터 소유라 이 피스 작업에서는 넣지 않았다.

2. 피스를 열 때 피스별 규칙 목록을 컴파일한다. 기존 차단 규칙 뒤에 선언한 출처마다 `ignore-previous-rules` 규칙을 붙인다.

   ```json
   [
     {"trigger":{"url-filter":"^https?://"},"action":{"type":"block"}},
     {"trigger":{"url-filter":"^wss?://"},"action":{"type":"block"}},
     {"trigger":{"url-filter":"^https://[^/:]+\\.ts\\.net(:[0-9]+)?/"},"action":{"type":"ignore-previous-rules"}}
   ]
   ```

   - 규칙 식별자는 피스마다 달라야 한다(예: `peace-piece-web-<id>-<선언 해시>`). 지금처럼 하나의 식별자를 모든 피스가 같이 쓰면 한 피스의 예외가 다른 피스에도 적용된다.
   - 설치·검증 화면과 피스 정보에 "이 피스는 다음 주소에 접속합니다: `https://*.ts.net`" 처럼 선언을 보여 준다.

3. ATS(App Transport Security) 예외는 필요 없다. `tailscale serve` 는 `*.ts.net` 에 공인 인증서(Let's Encrypt)를 쓰는 HTTPS 다.

### 피스 서버 쪽 조건(보드 변경 아님, 참고)

- 웹 피스는 `file://` 에서 열리므로 요청의 `Origin` 이 `null` 이다. 공유 서버는 `Access-Control-Allow-Origin: *` 를 보내야 한다.
- 피스는 바꾸는 요청에 `Content-Type: application/json` 을 붙이므로 브라우저가 `OPTIONS` 사전 요청을 보낸다. 서버는 `OPTIONS` 에 `Access-Control-Allow-Methods: GET, HEAD, POST, PUT, OPTIONS`, `Access-Control-Allow-Headers: Content-Type, Range` 로 답해야 한다.
- 영상은 `Range` 요청(206, `Accept-Ranges: bytes`)을 받아야 iPhone 에서 재생·탐색된다.

### 변경 전 이 피스의 동작

- **원격 서버** 소스: 주소를 입력하고 **연결**을 누르면 요청이 규칙에 막혀 `fetch` 가 네트워크 오류로 끝난다. 피스는 "서버에 연결하지 못했습니다. iPhone 의 Tailscale 연결, 서버 주소, Mac 의 공유 상태를 확인하세요." 를 표시하고 목록은 비어 있다. 이름 변경·삭제·폴더·재생목록은 모두 원격 소스 전용이라 쓸 수 없다.
- **이 기기** 소스: 영향 없다. 폴더·파일 선택, `blob:` 재생, `<파일>.timeline.json` 타임라인은 그대로 동작한다.

---

## B. 인라인 재생·PiP·자동 재생·백그라운드 오디오 (iOS)

### 근거

- `WKWebViewConfiguration.allowsInlineMediaPlayback` 은 iPhone 에서 기본값이 `false` 다. 이 경우 `<video playsinline>` 이어도 재생을 시작하면 전체 화면으로 열린다. 이 피스는 영상 아래에 타임라인과 목록을 두고 재생 중에 챕터를 누르는 화면이라 인라인 재생이 필요하다.
- `allowsPictureInPictureMediaPlayback` 은 iOS 에서 기본값이 `true` 지만, 의도를 분명히 하도록 명시해 달라.
- `mediaTypesRequiringUserActionForPlayback` 기본값(`.all`)에서는 사용자 탭 없이 시작한 `play()` 가 막힐 수 있다. 이 피스는 `autoplayNext` 가 켜져 있으면 `ended` 때 다음 영상의 `src` 를 바꾸고 `play()` 를 부른다. WebKit 은 사용자가 한 번 재생한 요소에는 이후 재생을 허용하는 경우가 많지만, 보장되지 않는다(실기기 미검증).
- PiP 를 켠 채 앱을 벗어나면 재생을 계속하려면 앱에 백그라운드 오디오 모드(`UIBackgroundModes` 에 `audio`)가 있어야 하고, 오디오 세션 범주가 `.playback` 이어야 한다. Apple 은 PiP 지원 조건으로 이 백그라운드 모드를 요구한다. 지금 `App.xcconfig` 에는 `UIBackgroundModes` 가 없다.

### 제안

```swift
let configuration = WKWebViewConfiguration()
configuration.allowsInlineMediaPlayback = true
configuration.allowsPictureInPictureMediaPlayback = true
configuration.mediaTypesRequiringUserActionForPlayback = []   // 또는 웹 피스가 선언한 경우에만
```

- `App.xcconfig`: `INFOPLIST_KEY_UIBackgroundModes = audio`
- 앱 시작 시(또는 웹 피스를 열 때): `try AVAudioSession.sharedInstance().setCategory(.playback, mode: .moviePlayback)`
- 이 설정이 모든 웹 피스에 적용되는 것이 부담이면 `ios.web.media: { "inline": true, "pictureInPicture": true, "autoplay": true }` 같은 선언을 받아 해당 피스에서만 켜는 방식도 가능하다(이름은 제안).

### 변경 전 이 피스의 동작

- 재생을 누르면 전체 화면 플레이어로 열린다. 전체 화면을 닫으면 인라인으로 돌아오고, 타임라인을 누르면 `currentTime` 은 바뀌지만 다시 재생할 때 전체 화면으로 열릴 수 있다.
- PiP 버튼은 WebKit 이 지원을 알리면 보인다(`requestPictureInPicture` 또는 `webkitSetPresentationMode`). PiP 창은 열리지만, 앱을 벗어나면 재생이 멈추거나 소리가 끊길 수 있다. 지원하지 않으면 버튼을 숨긴다.
- 자동 다음 재생: 다음 영상이 로드되지만 `play()` 가 막히면 재생 버튼을 눌러야 한다(피스는 오류 없이 멈춤 상태로 둔다).

---

## C. iPhone Tailscale 연결 안내 (iOS)

### 근거

- 공유 주소는 테일넷 안에서만 열린다(접근 제어는 테일넷, 토큰 없음). iPhone 에서 Tailscale 앱이 연결돼 있지 않으면 `*.ts.net` 이름을 풀지 못하거나 연결이 거절된다.
- 웹 피스는 원인을 구분할 수 없다(`fetch` 는 "네트워크 오류" 하나로 끝난다).

### 제안

- A 의 선언에 `*.ts.net` 이 있으면 피스 정보·설치 화면에 "이 피스는 Tailscale 테일넷 주소에 접속합니다. iPhone 에서 Tailscale 앱을 설치하고 같은 테일넷에 연결하세요." 를 표시한다.
- (선택) 보드는 웹 피스에 네트워크 상태를 넘기지 않는다. 앱 쪽에서 VPN 연결 여부를 알 수 있다면 피스를 열 때 안내 배너를 띄우는 것도 방법이지만, 필수는 아니다.

### 변경 전 이 피스의 동작

- 피스가 연결 실패 문구에서 "iPhone 의 Tailscale 연결" 을 확인하라고 안내한다. 원격 소스 첫 화면에도 "iPhone 에서 Tailscale 이 연결돼 있어야 합니다." 를 표시한다. 보드 화면에는 아무 안내가 없다.

---

## D. macOS 보드의 `runtimeBackground` 배포 (macOS)

### 근거

- 이 피스의 `piece.json` 은 `"runtimeBackground": true` 를 선언한다. 보드 계약(`docs/module-contract.md` "백그라운드 실행")에 따르면, 이를 지원하는 보드는 피스를 켜면 launchd 서비스로 `peace_piece_runtime_background_start` 를 호출하고, 보드를 닫아도 서비스가 계속 돈다. 이 피스는 그 서비스에서 공유 서버를 띄워 iPhone·다른 Mac 이 접속하게 한다.
- 이 계약은 작업 중이다. 이를 지원하는 보드가 사용자 Mac 에 배포되지 않으면 백그라운드 서비스가 없다.

### 제안

- 백그라운드 실행(launchd 등록, `background_start`/`background_stop`, `client_start`)을 지원하는 macOS 보드를 배포한다.
- 피스 정보에 "백그라운드 실행 중" 상태와 끄기 동작을 보여 준다(계약에 있는 **끄기** = 서비스 종료).

### 변경 전 이 피스의 동작

- 이전 보드는 `start` 로 화면 세션만 시작한다. 공유 서버가 화면 세션에서 뜨는지는 macOS 런타임 구현에 달렸다. 화면 세션에서 띄우지 않으면 iPhone 은 접속할 수 없고, 띄우더라도 Mac 에서 피스 화면을 닫거나 보드를 끄면 iPhone 연결이 끊긴다. iPhone 피스는 이때 "서버에 연결하지 못했습니다…" 또는 "서버가 응답하지 않습니다…" 를 표시한다.

---

## E. 웹 피스 설정의 글자 항목 (iOS)

### 근거

- 원격 서버 주소(여러 개)는 기기마다 정하는 설정값이다. 지금 보드 설정(`ios.web.settings`)은 불리언 스위치만 받으므로 피스가 화면 안 입력칸과 `localStorage` 로 대신하고 있다.

### 제안(보드 쪽 작업에서 받아들인 계약)

```json
{"key": "remoteServers", "title": "원격 서버 주소", "type": "text", "multiline": true,
 "placeholder": "https://<mac>.<tailnet>.ts.net:8443", "defaultValue": ""}
```

- `type` 이 없으면 지금처럼 토글이다. `"text"` 면 문자열 값을 `window.pieceSettings[key]` 에 넣고, 바뀌면 토글과 같은 경로(`window.pieceSettings` 갱신 + `piece-settings-change` 이벤트)로 알린다.
- 피스는 값을 줄바꿈·쉼표·공백으로 나눠 주소마다 검사하고(https 만, 최대 8개, 중복 제거) 잘못된 주소는 상태 줄에 알린다.

### 배포 순서

- 이전 보드 앱은 `ios.web.settings` 에 `type: "text"` 항목이 하나라도 있으면 피스 선언 전체를 거부한다. 따라서 `piece.json` 에 이 항목을 넣는 변경은 **글자 설정을 지원하는 보드 앱을 iPhone 에 다시 설치한 뒤** 배포한다.

### 변경 전 이 피스의 동작

- `window.pieceSettings.remoteServers` 가 문자열이 아니면(옛 보드) 화면 안 입력칸을 보이고 여러 주소를 받아 `localStorage` 에 저장한다. 문자열이면 입력칸을 숨기고 "보드의 피스 설정에서 바꿉니다" 안내를 보인다.

---

## 그 밖의 참고(요청 아님)

- **서버 주소 저장**: 글자 설정이 없는 보드에서는 서버 주소를 피스 화면에서 입력받아 `localStorage` 에 저장한다. 보드가 피스 ID 마다 고정 `WKWebsiteDataStore(forIdentifier:)` 를 쓰므로 앱을 다시 열어도 유지된다. 글자 설정(E)이 있으면 그 값을 쓴다.
- **CSP**: 피스의 `index.html` CSP 는 `connect-src https:`, `media-src blob: https:` 로 넓게 열어 두었다. 실제 접속 범위는 보드의 콘텐츠 규칙(A)이 정한다.
