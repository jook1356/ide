# Example preview renderers

A renderer is a page kept in a profile that draws what the agent sends to `meninx_preview`
(`docs/previews.md` "Renderers"). Meninx ships none: these are examples to copy into a profile.

| Folder | `kind` | Content | Needs |
|---|---|---|---|
| `a2ui/` | `a2ui` | A2UI v1.0 messages (JSON), basic catalog | nothing (no dependencies) |
| `react/` | `react` | a TSX / JSX module (text) | the network (React 18 and Babel from unpkg.com, pinned with SRI) |

## Install

Copy the folder to `configurations/<profile>/renderers/<name>/` in Meninx's data folder, or ask
an agent of that profile:

> Add the renderer in `docs/examples/renderers/a2ui/` of the Meninx repository to this profile
> with `meninx_profile_edit` (`renderers/a2ui/<file>` for each file).

The profile page (프로필 -> 미리보기 렌더러) lists it; sessions of the profile can use it at once
(`meninx_preview {action: "renderers"}`, `{action: "guide", renderer: "a2ui"}`). New sessions
also get a line naming it in their instructions.

## Writing one

- `renderer.json`: `name`, `description`, `entry` (default `index.html`), `content` (`json`,
  `text`, `any`), `events` (`off`, `prompt`, `queue`), `tools`.
- The page has `window.meninx.preview`: `content()`, `onUpdate(cb)` (new content without a
  reload), `send(type, data)` (an event to the agent), `info()`.
- `GUIDE.md` is what agents read before using it: the content format with an example.
- A file may be up to 256 KiB (profile files). Large libraries come from a CDN with a pinned
  version and `integrity`, like `react/`.
- A renderer that lists `tools` is served with a strict CSP: only its own script files (no
  inline scripts, no CDN, no `eval`). `a2ui/` keeps to that (it would work with tools);
  `react/` does not (it loads from a CDN and evaluates the transpiled code), so it lists none.
