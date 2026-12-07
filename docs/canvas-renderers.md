# 캔버스 렌더러와 응답 통로 (설계)

상태: 1단계(응답 통로), 2단계(렌더러 패키지), 3단계(새로고침 없는 갱신), 4단계(렌더러 도구와 승인), 5단계(프로필 페이지,
예제 렌더러), 탭 헤더의 이벤트 끄기 토글(`canvas.set_events`) 구현됨 (protocol 31, `docs/canvas.md` "Events",
"Renderers", "Renderer tools"). 먼저 `docs/canvas.md`, `docs/widgets.md`, `docs/profile-editing.md`를 읽으세요.

5단계에서 설계와 달라진 점:
- Meninx는 렌더러를 내장하지 않는다. 예제는 저장소의 `docs/examples/renderers/`(A2UI, React)에 두고, 프로필에 복사해서 쓴다
  (사용자가 직접, 또는 에이전트가 `meninx_profile_edit`로). 앱 스크립트는 저장소의 예제 파일을 그대로(`include_str!`)
  프로필에 넣고 실제 CEF에서 확인한다.
- A2UI 예제는 Lit 렌더러가 아니라 의존성 없는 JS로 직접 그린다. A2UI v0.8은 지원이 끝나서 v1.0(기본 카탈로그)을 따른다.
  인라인 스크립트가 없어서 `tools`를 선언해도(엄격한 CSP) 그대로 돈다.
- React 예제는 unpkg에서 React 18과 Babel standalone을 버전 고정 + SRI로 불러 TSX를 페이지에서 변환한다(256 KiB 제한 때문).
  CDN과 `eval`을 쓰므로 `tools`를 선언할 수 없다. 앱 스크립트에서 이 예제는 `MENINX_APP_SCRIPT_NET=1`일 때만 확인한다.
- 프로필 페이지의 "캔버스 렌더러" 칸은 `configuration.list`의 `ConfigurationInfo.renderers`(서버가 채움)를 보여 준다:
  이름, kind, 내용 형식, 이벤트, 안내서 유무, 쓸 수 없는 이유, 선언한 도구마다 차단 / 허용(`widget.set_blocked`,
  키 `renderer:<프로필>/<렌더러>`; 바꾸면 `ConfigurationsChanged`). 승인 취소는 설정 -> 권한(기존 승인 목록)에서 한다.

4단계에서 설계와 달라진 점:
- 승인은 등록 때가 아니라 페이지가 처음 도구를 부를 때 기존 승인 체계(`docs/approvals.md`)로 묻는다. 답은 거절 / 이번만 /
  이 세션 동안 / 항상.
- 승인은 도구 목록이 아니라 렌더러 폴더 전체의 지문(파일마다 SHA-256)에 묶는다. 파일이 하나라도 바뀌면 다시 묻는다.
  에이전트가 승인 없이 `meninx_profile_edit`로 렌더러 JS를 고칠 수 있기 때문이다.
  - grant: `(renderer.tools, profile:<프로필>, <렌더러>, <지문 앞 16자>)`. 어느 세션에서 보여도 같은 grant를 쓴다.
    새로 승인하면 같은 렌더러의 예전 지문 grant는 지운다.
  - 마지막으로 승인한 파일 목록은 `<data>/renderer-approvals.json`에 두고, 다시 물을 때 "지난 승인 이후 바뀐 파일"을 보여준다.
  - 질문에는 선언한 도구, 파일 목록, 바뀐 파일, 프로필 기록에서 이 렌더러를 마지막으로 고친 세션을 보여준다.
- 페이지를 불러온 뒤 렌더러가 바뀌면 그 페이지의 호출은 거절한다("다시 불러오세요"). 서버가 페이지를 서빙할 때의 지문을
  기억해 두고, 호출할 때의 지문과 비교한다. 승인한 코드와 실제로 돌고 있는 코드가 같다는 보장이다.
- `tools`가 있는 렌더러의 페이지와 파일은 엄격한 CSP 헤더(`renderer::TOOLS_CSP`)로 서빙한다. 자기 폴더의 스크립트 파일만
  허용하고, 인라인 스크립트·이벤트 핸들러·다른 사이트 연결은 막는다. 내용에 섞인 HTML(XSS)이나 바뀐 CDN이 승인된 도구를
  쓰지 못하게 하려는 것이다.
- 호스트 기능(`exec`, `fs`, `terminal`, `sessions`)도 선언하고 승인받으면 쓸 수 있다. `fs`는 세션 폴더 안만 쓴다.
- 위젯 코드를 일반화하지 않고 `canvas.call` 하나를 새로 두었다. `meninx_*`면 에이전트 도구로, 아니면 위젯의 호스트
  기능(`host_call`)으로 실행한다.
- 차단 목록은 위젯의 `policy.json`을 `renderer:<프로필>/<렌더러>` 키로 같이 쓴다(`widget.set_blocked`). 화면은 프로필 페이지(5단계).
- `tools`에 `*`는 쓸 수 없다.

3단계에서 설계와 달라진 점:
- 갱신은 렌더러 캔버스에만 한다(같은 id, 같은 렌더러). `html` 캔버스는 내용이 곧 페이지라 지금처럼 새로고침한다.
- 갱신했을 때 에이전트가 받는 `tab`은 `reloaded`가 아니라 `updated`다.

2단계에서 설계와 달라진 점:
- `renderer.json`의 `tools`는 비어 있어야 한다. 무엇이든 적으면 거절한다(4단계의 승인이 생길 때까지).
- `entry`는 `.html` 페이지여야 하고, 렌더러 이름에는 `renderer`도 쓸 수 없다(내장 kind 이름과 함께).
- 기본 지침의 한 줄은 프로필에 쓸 수 있는 렌더러가 있을 때만, 세션이 시작될 때 붙는다.
- `meninx.canvas.info()`는 아직 `{id, session}`만 준다.

1단계에서 설계와 달라진 점:
- `html` / `file` 페이지는 `interactive: true` 대신 `events: "prompt" | "queue"`로 통로를 연다(기본 `off`).
- `type`은 `[A-Za-z0-9._:-]` 1-64자다(A2UI 이름 같은 camelCase, `a2ui:action` 같은 구분자를 받으려고).
- `send`의 답은 `{seq, delivery}`다. `info()`는 `{id, session}`만 준다(title, kind, renderer는 2단계에서).
- 속도 제한은 "초당 1개 prompt" 대신 "10초에 20개"이고, 대기 중인 prompt 메시지는 캔버스마다 하나로 합친다.
- `events` 동작의 결과에서 prompt로 배달된 이벤트는 `delivered`가 아니라 `prompted: true`로 표시한다.
- 탭 머리줄의 끄기 토글과 `canvas.set_events`는 아직 없다(나중에).

## 목표

1. **응답 통로**: 캔버스 페이지에서 사용자가 한 일(버튼, 폼 제출, 선택)을 그 세션의 에이전트에게 돌려준다.
   지금은 캔버스가 읽기 전용이고(`canvas_ui.rs` `serve_canvas`의 405), 위젯도 자기 세션의 에이전트에게는
   보낼 길이 없다(`meninx_send_to_session`은 다른 관련 세션만).
2. **사용자 렌더러**: A2UI, React, Vue처럼 "데이터나 코드를 받아 화면을 그리는 페이지"를 Meninx 코드 변경 없이
   사용자가 프로필에 추가하고, 에이전트는 `meninx_canvas {kind: "<렌더러>", content}`로 내용만 보낸다.

둘을 합치면: 프로필에 A2UI 렌더러 + (선택) A2UI를 만드는 MCP나 스킬을 넣으면, 그 프로필의 세션은 규격화된 UI로
에이전트와 주고받을 수 있다.

## 하지 않는 것

- 캔버스를 위젯으로 만들지 않는다. 렌더러의 기본 권한은 "내용 받기 + 이벤트 보내기"뿐이다. 도구, 파일, 터미널은
  위젯의 영역이고, 렌더러가 원하면 아래 "추가 권한"처럼 위젯과 같은 승인을 거친다.
- 마크다운 캔버스는 그대로 둔다. 스크립트를 막는 CSP(`canvas.rs` `MARKDOWN_CSP`)는 남의 README 같은 내용 때문이라
  유지한다.
- 빌드 단계는 두지 않는다. 렌더러는 위젯처럼 완성된 HTML/JS/CSS다.

## 1. 응답 통로

### 페이지 쪽 API

응답 통로를 켠 캔버스 페이지(렌더러 페이지, 또는 `interactive: true`인 `html` / `file` HTML)에는 위젯처럼
`<script src="/__meninx/canvas.js">`를 `<head>` 맨 앞에 넣는다(`widgets_ui.rs` `inject_bridge` 재사용). 위젯의
`window.meninx`와 이름이 겹치지 않게 `window.meninx.canvas`만 둔다.

```js
meninx.canvas.info()                 // {id, session, title, kind, renderer?}
await meninx.canvas.content()        // 렌더러: 에이전트가 보낸 content (JSON이면 파싱해서)
meninx.canvas.onUpdate(cb)           // 같은 id로 다시 show 했을 때 (새로고침 없이)
await meninx.canvas.send(type, data) // 이벤트 하나를 에이전트에게: {queued, delivery}
```

- `send`는 `POST /__meninx/event`, 본문 `{type, data}`다. `type`은 1-64자 `[a-z0-9._-]`, `data`는 JSON이고 64 KiB까지다.
- 위젯의 `/__meninx/*`처럼 캔버스 자신의 최상위 프레임 출처에서 온 POST만 받는다(`SchemeRequest::requester_origin`).
  페이지가 넣은 iframe에서 온 것은 403.
- 그 밖의 POST는 지금처럼 405다.

### 서버 쪽 흐름

```text
페이지 send ─▶ 앱 serve_canvas (/__meninx/event, 출처 검사)
           ─▶ 서버 canvas.event {session, canvas, type, data}
           ─▶ 캔버스 이벤트 대기열 (캔버스마다 최근 100개, 메모리)
           ─▶ 배달 방식에 따라
                prompt: bridge.enqueue(세션, …) → deliver_pending (에이전트가 쉬고 있을 때 입력됨)
                queue : 에이전트가 meninx_canvas {action: events}로 가져갈 때까지 보관
```

에이전트에게 입력되는 글(prompt 방식)은 사용자가 친 글이 아님을 분명히 한다.

```text
[Meninx] Event from canvas "주문 폼" (order-form), sent by the page, not typed by the user:
{"type": "submit", "data": {"size": "L", "qty": 2}}
```

### 에이전트 쪽

- `meninx_canvas show`에 `events: "prompt" | "queue" | "off"`를 추가한다.
  - 렌더러의 기본값은 `renderer.json`의 `events`다(아래).
  - `html` / `file`은 `interactive: true`일 때만 통로를 열고, 기본값은 `prompt`다.
- 새 동작 `events {id?, wait_ms?}`: 대기열의 이벤트를 꺼낸다. `wait_ms`(최대 10분)가 있으면 올 때까지 기다린다.
  `meninx_wait_session`과 같은 방식이다. 폼을 띄워 놓고 "답이 오면 계속"하는 흐름에 쓴다.
- prompt 방식으로 이벤트가 배달됐어도 대기열에는 남는다(`events`로 다시 볼 수 있음). 이미 배달된 것에는 `delivered: true`를 붙인다.

### 남용 막기

- **속도.** 캔버스마다 prompt 배달은 초당 1개, 대기 중인 prompt 메시지는 1개로 제한한다. 에이전트가 일하는 동안 들어온
  이벤트는 하나의 메시지로 합친다("이벤트 3개: …").
- **크기.** 이벤트 64 KiB, prompt로 입력되는 글 16 KiB까지다. 넘으면 잘라서 넣고, 나머지는 `events`로 보라고 적는다.
- **감사 로그.** `canvas.event <session> <id> <type>`을 남긴다.
- **멈추기.** 캔버스 탭 머리줄에 "에이전트에게 보내기 끔" 토글을 둔다(`events: off`와 같음).
- **우려.** 페이지는 CDN 스크립트나 외부 fetch를 쓸 수 있으니, 외부 내용이 이벤트로 에이전트에게 들어갈 수 있다. 그래서
  위 표시문("sent by the page, not typed by the user")으로 에이전트가 사용자 지시로 착각하지 않게 하고,
  `type` / `data`만 넘긴다(자유 텍스트 프롬프트 필드 없음).

## 2. 렌더러

### 패키지

프로필 안에 스킬처럼 둔다. 프로필과 함께 다니고, 프로필 기록(git)과 되돌리기도 그대로 쓴다.

```text
configurations/<slug>/renderers/<name>/
  renderer.json   이름·설명·받는 형식·이벤트·권한
  index.html      진입 페이지 (renderer.json의 entry로 바꿀 수 있음)
  GUIDE.md        에이전트용 사용법 (선택): content 형식, 이벤트 type 목록
  …               JS / CSS / 이미지
```

```json
{
  "name": "A2UI",
  "description": "A2UI v0.9 JSON 메시지를 Lit 렌더러로 그림",
  "entry": "index.html",
  "content": "json",
  "events": "prompt",
  "tools": []
}
```

- `name`(폴더 이름)은 1-40자 `a-z0-9-`다. 내장 kind(`html`, `markdown`, `file`, `url`)와 같은 이름은 쓸 수 없다.
- `content`: `json`(서버가 파싱해 보고 아니면 거절), `text`, `any`. 크기는 지금처럼 8 MiB다.
- `events`: 기본 배달 방식이다(`prompt` / `queue` / `off`).
- `tools`: 위젯과 같은 이름들이다. 비어 있으면 승인이 필요 없다(아래 "권한").
- 모르는 키는 거절한다(위젯과 같음).
- **크기 문제.** 프로필 파일은 하나에 256 KiB까지다(`profile_files.rs` `MAX_FILE`). React + Babel standalone처럼 큰
  런타임은 넣을 수 없으니, 렌더러는 CDN을 정확한 버전과 `integrity`(SRI)로 부르는 것을 원칙으로 한다. 큰 번들을 꼭 넣어야
  하는 경우는 "열린 질문"에 남긴다.
- 에이전트는 `meninx_profile_edit`로 렌더러를 쓸 수 있다(스킬과 같음). 사용자는 프로필 페이지에서 본다.

### 서빙

- 출처는 지금과 같이 캔버스마다 `meninx-canvas://<id>.<session>/`다. 렌더러가 같아도 캔버스끼리는 서로 못 읽는다.
- `/`와 상대 경로는 렌더러 폴더의 파일이다(세션이 시작한 프로필의 것: `SessionInfo.configuration`). 서버는 세션이 시작될 때가
  아니라 요청할 때의 파일을 준다. 렌더러를 고치고 캔버스를 다시 열면 바로 반영된다.
- 세션 폴더의 파일은 렌더러 페이지에 내주지 않는다. `html` 캔버스와 다른 점이다. 렌더러는 남이 만든 것일 수 있어서다.
  필요하면 `tools`에 `fs`를 선언하고 승인을 받는다.
- `/__meninx/canvas.js`, `/__meninx/content`(GET), `/__meninx/event`(POST)는 앱이 답한다.
- **새로고침 없이 갱신.** 같은 id로 다시 show 하면 앱은 탭을 다시 불러오지 않고
  `view.execute_js("window.dispatchEvent(new Event('meninx:update'))")`를 부른다(`meninx-web` `execute_js`는 이미 있음).
  `canvas.js`가 그 이벤트를 받아 `content`를 다시 가져와 `onUpdate` 콜백에 넘긴다. 렌더러가 `onUpdate`를 등록하지
  않았으면 지금처럼 새로고침한다(`canvas.js`가 등록 여부를 앱에 알릴 필요 없이 이벤트 처리기에서 `location.reload()`).

### 에이전트 쪽

- `meninx_canvas`의 `kind`는 고정 목록에서 문자열로 바뀐다. 내장 4개, 또는 이 세션 프로필의 렌더러 이름이다.
- 새 동작:
  - `renderers`: 쓸 수 있는 렌더러 목록(이름, 설명, content 형식, events, GUIDE.md 유무).
  - `guide {renderer}`: 그 렌더러의 `GUIDE.md`.
- 기본 지침의 캔버스 한 문장 뒤에 "이 프로필의 렌더러: a2ui, react"를 붙인다(있을 때만, 서버가 세션 시작 때 만듦).
  에이전트가 따로 찾지 않아도 알게 하려는 것이다.

### 권한

| 렌더러가 선언한 것 | 승인 | 이유 |
|---|---|---|
| `tools: []` (기본) | 없음 | 내용 받기 + 이벤트뿐이다. 지금의 `html` 캔버스보다 할 수 있는 게 적다(세션 파일도 못 읽음) |
| `tools`에 무엇이든 | 렌더러를 처음 쓸 때, 그리고 목록이 바뀔 때 위젯 등록과 같은 질문 | 위젯 `widget.call` / `widget.host`와 같은 일을 하게 되므로 |

- 승인은 프로필 단위(`renderers/<name>` + tools 목록의 해시)로 `<data>/renderers/approved.json`에 기억한다.
- 위젯의 차단 정책(`policy.json`)과 감사 항목을 같은 모양으로 쓴다.
- 구현은 `widget_call` / `widget_may` / `widget_host`를 "주체 = 위젯 또는 렌더러"로 일반화해서 공유한다.

## 3. A2UI로 보는 전체 흐름

1. 사용자가 프로필에 `renderers/a2ui/`를 넣는다. 예제 렌더러를 문서와 함께 제공한다(`docs/examples/renderers/a2ui/`).
   선택적으로 A2UI를 만드는 MCP나 스킬도 넣는다.
2. 에이전트: `meninx_canvas {kind: "a2ui", id: "order", title: "주문", content: <A2UI 메시지 배열>}`.
3. 렌더러는 `content()`로 받아 Lit 렌더러에 넣고, A2UI의 `userAction`을 `meninx.canvas.send("a2ui.action", action)`으로
   넘긴다.
4. 에이전트는 다음 입력으로 `[Meninx] Event from canvas "주문" …`을 받는다. 그리고 같은 id로 `dataModelUpdate`를
   보내 화면을 갱신하거나 작업을 이어간다.

## 4. 구현 순서

| 단계 | 내용 | 주요 파일 |
|---|---|---|
| 1 | 응답 통로: `html` / `file`의 `interactive`, `canvas.js`, `/__meninx/event`, `canvas.event`, `events` 동작, prompt 배달과 속도 제한, 탭의 끄기 토글 | `canvas_ui.rs`, `widgets_ui.rs`(`inject_bridge` 공용으로), `service/canvases.rs`, `bridge.rs`(스키마), `meninx-core/src/canvas.rs`(레코드에 `events`), `meninx-proto` |
| 2 | 렌더러 패키지: `profile_files.rs`에 `renderers/` 추가, `renderer.json` 검사, 서빙, `kind` 문자열화, `renderers` / `guide {renderer}`, 기본 지침 한 줄 | `meninx-core`(새 `renderer.rs`), `profile_files.rs`, `configuration.rs`, `canvas_ui.rs` |
| 3 | 새로고침 없는 갱신(`meninx:update`, `onUpdate`) | `canvas_ui.rs`, `canvas.js` |
| 4 | 렌더러 추가 권한: 승인 질문, `approved.json`, 위젯 권한 코드 일반화 | `service/widgets.rs`, `widget_host.rs`, 앱 승인 대화상자 |
| 5 | 프로필 페이지에 렌더러 목록, 예제 렌더러(A2UI, React), 문서 | `profiles_view.rs`, `docs/` |

각 단계에서 프로토콜 버전을 올리고 `docs/server-architecture.md` 표에 줄을 추가한다. 새 UI 문자열은 모든 로캘에 넣는다.

테스트:
- `meninx-core`: `renderer.json` 검사, 경로 제한.
- `canvas_e2e.rs`: `events` 대기, prompt 배달 합치기와 속도 제한. 실제 CLI에는 보내지 않고 대기열만 확인한다.
- 앱 스크립트 `MENINX_APP_SCRIPT_ONLY=canvas`: 렌더러 페이지, `send`, iframe에서 온 POST 403, 렌더러 페이지의 세션 파일 404,
  `meninx:update`.

## 5. 프로토콜 추가 (안)

| 요청 | 내용 |
|---|---|
| `canvas.event` | `{session, canvas, type, data}` → `{queued, delivery: prompt \| queue \| off}` |
| `canvas.content` | `{session, canvas}` → `{mime, data}` (렌더러 페이지의 `/__meninx/content`) |
| `canvas.file` | 렌더러 캔버스면 렌더러 폴더에서 (요청 모양은 그대로) |
| `canvas.set_events` | `{session, canvas, events}` (탭의 끄기 토글) |

오류 id: `canvas-events-off`, `canvas-event-too-large`, `renderer {detail}`, `renderer-not-allowed {tool}`.

## 6. 열린 질문

- **큰 런타임.** CDN 없이 쓰려는 렌더러(오프라인, 사내망)를 위해 위젯처럼 `<data>/renderers/sources/`에 등록하는 길도 둘까?
  둔다면 프로필에는 이름만 적고 실물은 등록소에 둔다.
- **prompt 배달 시점.** 에이전트가 일하는 중이면 기다렸다 넣는다(지금 `deliver_pending` 규칙). "steer"처럼 끼어들기도
  허용할지? 기본은 허용하지 않음.
- **여러 세션 공유.** 공용(global) 캔버스는 지금 없다. 렌더러 캔버스도 세션 하나에 속한다.
- **위젯의 자기 에이전트 통로.** 같은 `prompt` 배달을 위젯에도 열지(`meninx.notifyAgent`)? 이 설계의 1단계 코드를 그대로 쓸 수 있다.

## 7. 렌더러 설치 (2026-12-07, 구현됨: `docs/canvas.md` "Install")

렌더러는 Meninx 바깥(저장소, 웹, git)에 두고, 사용자가 **설치**하면 서버 데이터 폴더에 한 벌 보관한다. 설치만으로는
아무 프로필에서도 쓰이지 않고, 프로필마다 직접 켠다.

### 보관 위치

- `<data>/renderers/<id>/`: 설치된 렌더러의 파일(`renderer.json`, 페이지, `GUIDE.md`, ...). 서버(데몬)가 렌더러를 읽고
  서빙하므로 서버 쪽에 둔다. `Meninx.exe` 옆은 쓰지 않는다: 원격 서버면 다른 컴퓨터이고, `Program Files`는 쓰기 권한이
  없을 수 있고, 업데이트가 지울 수 있다.
- `<data>/renderers/installed.json`: 설치 기록 `{id: {source, installed_at, updated_at, fingerprint}}`. 렌더러 폴더
  밖에 두어 파일 지문(도구 승인)에 섞이지 않게 한다.
- 프로필 안 `renderers/`는 없앴다(`meninx_profile_edit`가 거부한다). 렌더러가 들어오는 길은 설치 하나다: 에이전트가
  프로필에 같은 이름을 넣어 사용자가 설치한 렌더러를 몰래 바꾸는 일이 없다.

### 출처 (사용자가 종류를 고른다, 자동 판별 없음)

| 종류 | 입력 | 받는 법 |
|---|---|---|
| 폴더 | 서버의 폴더 (선택 창 `PickRoot`, 스킬 가져오기와 같은 창) | 복사 |
| zip 파일 | 서버의 `.zip` 파일 (선택 창이 파일도 보여 줌: `files.browse`에 확장자 필터) | 압축 풀기 |
| URL | `https://` zip 주소, 선택: `sha256` | 서버가 내려받아 압축 풀기 (리다이렉트도 https만) |
| git | 저장소 주소, 선택: 브랜치/태그 | 서버의 `git clone --depth 1 [--branch]` (인증은 git 자격 증명) |

- zip / URL / git 안에 `renderer.json`이 여러 개면 목록을 보여 주고 고르게 한다(하위 경로, 예:
  `docs/examples/renderers/a2ui`). 하나면 그것을 쓴다.
- 받은 것은 임시 폴더에 풀고 검사한 뒤 한 번에 바꿔 넣는다. 검사: `parse_manifest`, id(`valid_id`, 내장 kind 금지),
  파일당 8 MiB, 전체 32 MiB, 파일 500개, 내려받기 64 MiB, zip 경로가 폴더 밖으로 나가지 않을 것, 심볼릭 링크 무시.
- 같은 id가 이미 설치돼 있으면 "업데이트"로 확인을 받는다.

### 프로필에서 켜기

- 프로필 메타에 `renderers: [id, ...]`(켠 설치 렌더러). 스킬의 `disabled_skills`와 반대로 기본은 꺼짐.
- 세션이 쓰는 렌더러 = 켠 설치 렌더러. 목록·`guide`·서빙·기본 지침 한 줄 모두 이 합을 본다.
- 도구 승인은 지금처럼 `renderer:<profile>/<id>` + 파일 지문. 업데이트로 파일이 바뀌면 다시 묻는다.

### 업데이트와 삭제

- 업데이트: 설치 대화상자가 기록된 출처를 채워서 열린다. 그대로 두면 같은 곳에서 다시 받고(폴더·zip은 같은 경로, URL은
  같은 주소, git은 같은 브랜치/태그), 폴더가 옮겨졌거나 사라졌으면 가져올 곳을 다시 고른다. id는 그대로다(여럿이 나오면
  같은 id인 것을 고른다).
- 삭제: 설치소에서 지우고, 켜 둔 프로필의 목록에서도 뺀다. 열려 있는 캔버스는 다음 요청부터 "렌더러 없음".

### 화면

- 설정 → 서버 → "캔버스 렌더러": 서버에 설치된 렌더러(모든 프로필이 함께 쓴다)마다 출처, 켠 프로필, 업데이트 / 삭제
  (삭제하면 모든 프로필에서 꺼진다). 위에 "렌더러 설치" 버튼. 설치·삭제는 프로필 하나의 일이 아니라서 설정에 둔다.
- 프로필 페이지 "캔버스 렌더러" 섹션: 설치된 렌더러마다 "이 프로필에서 사용" 스위치와 도구 차단 / 허용(차단은 프로필마다
  따로). 위에 "설정에서 관리" 버튼.
- 설치 대화상자: 종류 네 개 중 하나를 고르고, 종류별 입력(폴더·zip은 "찾아보기", URL은 주소와 sha256, git은 주소와
  브랜치/태그) → 후보가 여럿이면 고르기 → 설치. 끝나면 쓰려는 프로필 페이지에서 켜라고 안내한다.

### 에이전트

- 에이전트의 설치 도구는 두지 않는다(코드를 내려받아 실행하는 일이라 사용자가 직접 한다). 에이전트는 세션 폴더에
  렌더러를 만들고 사용자에게 "폴더"로 설치해 달라고 한다. 나중에 둔다면 승인(`docs/approvals.md`)을 거친다.

### 프로토콜 (안)

| 요청 | 내용 |
|---|---|
| `renderer.install` | `{source, replace}` → `{installed?, choose}` (여럿이거나 이미 있으면 `choose`; `source.subpath`로 다시) |
| `renderer.update` | `{id, source?}` → 같은 모양 (`source`가 없으면 기록된 출처) |
| `renderer.remove` | `{id}` |
| `renderer.enable` | `{configuration, id, enabled}` → 프로필 |
| `files.browse` | 확장자 필터를 주면 그 파일도 목록에 넣는다(zip 선택) |

`source` = `{kind: folder | zip | url | git, location, ref?, sha256?, subpath?}`. 설치된 목록은 따로 묻지 않고
`ConfigurationInfo.renderers`(이 프로필에서 켰는지, 출처, 시각)로 받는다.
