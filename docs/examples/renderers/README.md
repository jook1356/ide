# Example canvas renderers

A renderer is a page kept in a profile that draws what the agent sends to `meninx_canvas`
(`docs/canvas.md` "Renderers"). Meninx ships none: these are examples to copy into a profile.

| Folder | `kind` | Content | Needs |
|---|---|---|---|
| `a2ui/` | `a2ui` | A2UI v1.0 messages (JSON), basic catalog | nothing (no dependencies) |
| `react/` | `react` | a TSX / JSX module (text) | the network (React 18 and Babel from unpkg.com, pinned with SRI) |

## Install

In Meninx: 설정 -> 서버 -> 캔버스 렌더러 -> 렌더러 설치. Pick what to install from: Git with this
repository's address (both are found; pick one), a folder holding a copy, a zip of one, or the
address of such a zip. Then turn it on in each profile that uses it (이 프로필에서 사용); its
sessions can use it at once (`meninx_canvas {action: "renderers"}`, `{action: "guide",
renderer: "a2ui"}`) and new ones get a line naming it in their instructions. Agents cannot
install renderers.

## Writing one

- `renderer.json`: `name`, `description`, `entry` (default `index.html`), `content` (`json`,
  `text`, `any`), `events` (`off`, `prompt`, `queue`), `tools`.
- The page has `window.meninx.canvas`: `content()`, `onUpdate(cb)` (new content without a
  reload), `send(type, data)` (an event to the agent), `info()`.
- `GUIDE.md` is what agents read before using it: the content format with an example.
- A file may be up to 8 MiB, 32 MiB in all. Libraries may be files of the renderer, or come from
  a CDN with a pinned version and `integrity`, like `react/`.
- A renderer that lists `tools` is served with a strict CSP: only its own script files (no
  inline scripts, no CDN, no `eval`). `a2ui/` keeps to that (it would work with tools);
  `react/` does not (it loads from a CDN and evaluates the transpiled code), so it lists none.
