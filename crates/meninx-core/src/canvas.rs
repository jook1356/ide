//! Canvases (`docs/canvas.md`): what a session's agent shows the user in a tab of the detail
//! area with the `meninx_canvas` tool. HTML or Markdown text is written to
//! `<data>/sessions/<session>/canvases/<id>.html` (Markdown rendered to a page); a file
//! canvas points at a file inside the session folder (HTML, Markdown, an image); a URL canvas
//! is an ordinary web page. `<id>.json` keeps what a canvas shows, so the app's
//! `meninx-canvas://<id>.<session>/` requests can be answered (the entry page and, for pages,
//! the files they load, only from inside the session folder).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::{Paths, now_unix, read_json, write_json};
use crate::widget::safe_relative;

/// Longest canvas id (it is a URL host label, like a widget id).
pub const MAX_ID: usize = 40;
/// Largest content of an HTML / Markdown canvas and largest file a canvas serves.
pub const MAX_SIZE: u64 = 8 * 1024 * 1024;
/// Longest title.
pub const MAX_TITLE: usize = 120;

/// Why a canvas request failed (the agent reads the text).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CanvasError {
    #[error("no canvas `{0}` in this session")]
    NotFound(String),
    #[error("canvas id `{0}` is not valid: 1-40 of a-z, 0-9 and -, not starting or ending with -")]
    BadId(String),
    #[error("{0}")]
    Invalid(String),
    #[error("no file `{0}` inside the session folder")]
    NoFile(String),
    #[error("`{0}` is larger than 8 MiB")]
    TooLarge(String),
    #[error("{0}")]
    Io(String),
}

/// What a canvas shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Html,
    Markdown,
    File,
    Url,
    /// A renderer of the session's profile draws the content (`crate::renderer`); agents name
    /// the renderer itself as the kind.
    Renderer,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "html" => Self::Html,
            "markdown" | "md" => Self::Markdown,
            "file" => Self::File,
            "url" => Self::Url,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Markdown => "markdown",
            Self::File => "file",
            Self::Url => "url",
            Self::Renderer => "renderer",
        }
    }
}

/// A canvas of a session (`<id>.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Canvas {
    pub id: String,
    pub title: String,
    pub kind: Kind,
    /// `File`: the file (canonical path inside the session folder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    /// `Url`: the web address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// `Renderer`: its id (folder name in the session's profile); the content is `<id>.content`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    /// Whether the page may send events to the session's agent, and how they reach it
    /// (`docs/canvas-renderers.md`); only HTML pages ([`Canvas::takes_events`]).
    #[serde(default, skip_serializing_if = "Events::is_off")]
    pub events: Events,
    /// The user turned its events off from its tab (`canvas.set_events`); showing the canvas
    /// again turns them back on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    pub updated: u64,
}

/// How events a canvas page sends (`meninx.canvas.send`) reach the session's agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Events {
    /// The page gets no Meninx API (the default).
    #[default]
    Off,
    /// Typed into the agent's input as a message when it is free (several waiting events
    /// become one message).
    Prompt,
    /// Kept until the agent reads them (`meninx_canvas {action: events}`).
    Queue,
}

impl Events {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "off" | "" => Self::Off,
            "prompt" => Self::Prompt,
            "queue" => Self::Queue,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Prompt => "prompt",
            Self::Queue => "queue",
        }
    }

    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

impl Canvas {
    /// The page can send events: an HTML page (text or an `.html` / `.htm` file). Rendered
    /// Markdown runs no scripts ([`MARKDOWN_CSP`]), images and web addresses have no Meninx page.
    pub fn takes_events(&self) -> bool {
        match self.kind {
            Kind::Html | Kind::Renderer => true,
            Kind::File => self.file.as_deref().is_some_and(|f| matches!(ext(f).as_str(), "html" | "htm")),
            Kind::Markdown | Kind::Url => false,
        }
    }
}

/// Set how a shown canvas's events reach the agent (refused for pages that cannot send any).
pub fn set_events(paths: &Paths, session: &str, p: &mut Canvas, events: Events) -> Result<(), CanvasError> {
    if !events.is_off() && !p.takes_events() {
        return Err(CanvasError::Invalid(
            "`events` needs an HTML page (kind html, or a file canvas of an .html / .htm file)".into(),
        ));
    }
    if p.events != events {
        p.events = events;
        save(paths, session, p)?;
    }
    Ok(())
}

/// Keep that the user turned a shown canvas's events off (`paused`) or back on.
pub fn set_paused(paths: &Paths, session: &str, p: &mut Canvas, paused: bool) -> Result<(), CanvasError> {
    if p.paused != paused {
        p.paused = paused;
        save(paths, session, p)?;
    }
    Ok(())
}

/// A canvas id: 1-40 of `[a-z0-9-]`, not starting or ending with `-`.
pub fn valid_id(id: &str) -> bool {
    crate::widget::valid_id(id)
}

/// An id made from a title (`"Login page v2"` -> `login-page-v2`; nothing usable: `canvas`).
pub fn id_from_title(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= MAX_ID {
            break;
        }
    }
    let out = out.trim_matches('-').to_owned();
    if out.is_empty() { "canvas".into() } else { out }
}

/// `<data>/sessions/<session>/canvases`. A session's folder from before the rename (`previews`)
/// moves there the first time it is asked for.
pub fn canvases_dir(paths: &Paths, session: &str) -> PathBuf {
    let dir = paths.session_dir(session).join("canvases");
    if !dir.exists() {
        let old = paths.session_dir(session).join(LEGACY_DIR);
        if old.is_dir() {
            let _ = std::fs::rename(&old, &dir);
        }
    }
    dir
}

/// The folder's name before canvases were called that.
const LEGACY_DIR: &str = "previews";

fn record_file(paths: &Paths, session: &str, id: &str) -> PathBuf {
    canvases_dir(paths, session).join(format!("{id}.json"))
}

fn page_file(paths: &Paths, session: &str, id: &str) -> PathBuf {
    canvases_dir(paths, session).join(format!("{id}.html"))
}

fn content_file(paths: &Paths, session: &str, id: &str) -> PathBuf {
    canvases_dir(paths, session).join(format!("{id}.content"))
}

/// Show `content` (already checked against what the renderer takes) with renderer `renderer`
/// of the session's profile.
pub fn put_renderer(
    paths: &Paths,
    session: &str,
    id: &str,
    title: &str,
    renderer: &str,
    content: &str,
) -> Result<Canvas, CanvasError> {
    let title = check(id, title)?;
    if content.len() as u64 > MAX_SIZE {
        return Err(CanvasError::TooLarge("content".into()));
    }
    let file = content_file(paths, session, id);
    crate::paths::ensure_dir(file.parent().expect("canvases dir")).map_err(io)?;
    std::fs::write(&file, content).map_err(io)?;
    let _ = std::fs::remove_file(page_file(paths, session, id));
    let p = Canvas {
        id: id.to_owned(),
        title,
        kind: Kind::Renderer,
        file: None,
        url: None,
        renderer: Some(renderer.to_owned()),
        events: Events::Off,
        paused: false,
        updated: now_unix(),
    };
    save(paths, session, &p)?;
    Ok(p)
}

/// The content a renderer canvas shows (what the agent sent).
pub fn content(paths: &Paths, session: &str, id: &str) -> Result<Vec<u8>, CanvasError> {
    let p = load(paths, session, id)?;
    if p.kind != Kind::Renderer {
        return Err(CanvasError::Invalid(format!("canvas `{id}` has no renderer content")));
    }
    std::fs::read(content_file(paths, session, id)).map_err(|_| CanvasError::NotFound(id.to_owned()))
}

fn io(e: impl std::fmt::Display) -> CanvasError {
    CanvasError::Io(e.to_string())
}

fn check(id: &str, title: &str) -> Result<String, CanvasError> {
    if !valid_id(id) {
        return Err(CanvasError::BadId(id.to_owned()));
    }
    let title = title.trim();
    if title.is_empty() {
        return Err(CanvasError::Invalid("`title` is required".into()));
    }
    Ok(title.chars().take(MAX_TITLE).collect())
}

fn save(paths: &Paths, session: &str, p: &Canvas) -> Result<(), CanvasError> {
    write_json(&record_file(paths, session, &p.id), p).map_err(io)
}

/// Show HTML or Markdown text (`kind` `Html` / `Markdown`): written as the canvas's page
/// (the same id replaces it).
pub fn put_content(
    paths: &Paths,
    session: &str,
    id: &str,
    title: &str,
    kind: Kind,
    content: &str,
) -> Result<Canvas, CanvasError> {
    let title = check(id, title)?;
    if content.len() as u64 > MAX_SIZE {
        return Err(CanvasError::TooLarge("content".into()));
    }
    let html = match kind {
        Kind::Html => content.to_owned(),
        Kind::Markdown => markdown_page(&title, content),
        _ => return Err(CanvasError::Invalid("content canvases are html or markdown".into())),
    };
    let page = page_file(paths, session, id);
    crate::paths::ensure_dir(page.parent().expect("canvases dir")).map_err(io)?;
    std::fs::write(&page, html).map_err(io)?;
    let _ = std::fs::remove_file(content_file(paths, session, id));
    let p = Canvas {
        id: id.to_owned(),
        title,
        kind,
        file: None,
        url: None,
        renderer: None,
        events: Events::Off,
        paused: false,
        updated: now_unix(),
    };
    save(paths, session, &p)?;
    Ok(p)
}

/// The file kinds a file canvas shows.
fn showable(path: &Path) -> bool {
    let ext = ext(path);
    matches!(
        ext.as_str(),
        "html" | "htm" | "md" | "markdown" | "svg" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "bmp" | "txt"
    )
}

fn ext(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_markdown(path: &Path) -> bool {
    matches!(ext(path).as_str(), "md" | "markdown")
}

/// `path` (relative to the first of `roots`, or absolute) as a canonical file inside one of
/// `roots` (the session folder, then the session's repositories outside it).
fn inside(roots: &[PathBuf], path: &Path, shown: &str) -> Result<PathBuf, CanvasError> {
    let no = || CanvasError::NoFile(shown.to_owned());
    let root = roots.first().ok_or_else(no)?;
    let full = if path.is_absolute() { path.to_owned() } else { root.join(path) };
    let real = std::fs::canonicalize(&full).map_err(|_| no())?;
    let within = roots
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .any(|r| real.starts_with(&r));
    if !within || !real.is_file() {
        return Err(no());
    }
    let len = std::fs::metadata(&real).map_err(|_| no())?.len();
    if len > MAX_SIZE {
        return Err(CanvasError::TooLarge(shown.to_owned()));
    }
    Ok(real)
}

/// Show a file inside the session's area `roots` (the session folder first, then its
/// repositories outside it; `path`: relative to the session folder, or absolute).
pub fn put_file(
    paths: &Paths,
    session: &str,
    roots: &[PathBuf],
    id: &str,
    title: &str,
    path: &str,
) -> Result<Canvas, CanvasError> {
    let title = check(id, title)?;
    let path = path.trim();
    if path.is_empty() {
        return Err(CanvasError::Invalid("`path` is required for a file canvas".into()));
    }
    let real = inside(roots, Path::new(path), path)?;
    if !showable(&real) {
        return Err(CanvasError::Invalid(format!(
            "`{path}`: a file canvas shows HTML, Markdown, text or an image (png, jpg, gif, webp, svg, ico, bmp)"
        )));
    }
    let _ = std::fs::remove_file(page_file(paths, session, id));
    let _ = std::fs::remove_file(content_file(paths, session, id));
    let p = Canvas {
        id: id.to_owned(),
        title,
        kind: Kind::File,
        file: Some(real),
        url: None,
        renderer: None,
        events: Events::Off,
        paused: false,
        updated: now_unix(),
    };
    save(paths, session, &p)?;
    Ok(p)
}

/// Show a web page (`http(s)://` only).
pub fn put_url(paths: &Paths, session: &str, id: &str, title: &str, url: &str) -> Result<Canvas, CanvasError> {
    let title = check(id, title)?;
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) || url.len() <= "https://".len() {
        return Err(CanvasError::Invalid(
            "a url canvas needs an http:// or https:// address in `path` (or `content`)".into(),
        ));
    }
    let _ = std::fs::remove_file(page_file(paths, session, id));
    let _ = std::fs::remove_file(content_file(paths, session, id));
    let p = Canvas {
        id: id.to_owned(),
        title,
        kind: Kind::Url,
        file: None,
        url: Some(url.to_owned()),
        renderer: None,
        events: Events::Off,
        paused: false,
        updated: now_unix(),
    };
    save(paths, session, &p)?;
    Ok(p)
}

/// A canvas of the session.
pub fn load(paths: &Paths, session: &str, id: &str) -> Result<Canvas, CanvasError> {
    if !valid_id(id) {
        return Err(CanvasError::BadId(id.to_owned()));
    }
    read_json(&record_file(paths, session, id))
        .ok()
        .flatten()
        .ok_or_else(|| CanvasError::NotFound(id.to_owned()))
}

/// The session's canvases (newest first).
pub fn list(paths: &Paths, session: &str) -> Vec<Canvas> {
    let Ok(rd) = std::fs::read_dir(canvases_dir(paths, session)) else {
        return Vec::new();
    };
    let mut out: Vec<Canvas> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| read_json::<Canvas>(&e.path()).ok().flatten())
        .collect();
    out.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
    out
}

/// Forget a canvas (its page and record).
pub fn remove(paths: &Paths, session: &str, id: &str) -> bool {
    if !valid_id(id) {
        return false;
    }
    let a = std::fs::remove_file(record_file(paths, session, id)).is_ok();
    let _ = std::fs::remove_file(page_file(paths, session, id));
    let _ = std::fs::remove_file(content_file(paths, session, id));
    a
}

/// A file of canvas `id` of `session`, whose area is `roots` (as for [`put_file`]): `rel`
/// empty = the canvas's page (Markdown rendered); else a file the page loads, relative to the
/// shown file's folder (file canvases) or to the session folder (HTML / Markdown text), never
/// outside that area. Bytes and media type.
pub fn read(
    paths: &Paths,
    session: &str,
    roots: &[PathBuf],
    id: &str,
    rel: &str,
) -> Result<(Vec<u8>, &'static str), CanvasError> {
    let p = load(paths, session, id)?;
    let rel = rel.trim_start_matches(['/', '\\']);
    const HTML: &str = "text/html; charset=utf-8";
    if rel.is_empty() {
        return match p.kind {
            Kind::Html | Kind::Markdown => {
                let page = page_file(paths, session, id);
                Ok((std::fs::read(&page).map_err(|_| CanvasError::NotFound(id.to_owned()))?, HTML))
            }
            Kind::File => {
                let file = p.file.as_deref().ok_or_else(|| CanvasError::NotFound(id.to_owned()))?;
                // Checked again: the file may have moved or grown since.
                let real = inside(roots, file, &file.display().to_string())?;
                let bytes = std::fs::read(&real).map_err(io)?;
                if is_markdown(&real) {
                    let text = String::from_utf8_lossy(&bytes);
                    Ok((markdown_page(&p.title, &text).into_bytes(), HTML))
                } else {
                    Ok((bytes, crate::widget::mime(&real)))
                }
            }
            // Served from the renderer of the session's profile (`crate::renderer::file`).
            Kind::Url | Kind::Renderer => Err(CanvasError::NoFile(String::new())),
        };
    }
    let base = match p.kind {
        Kind::File => p
            .file
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned)
            .ok_or_else(|| CanvasError::NoFile(rel.to_owned()))?,
        Kind::Html | Kind::Markdown => roots
            .first()
            .cloned()
            .ok_or_else(|| CanvasError::NoFile(rel.to_owned()))?,
        Kind::Url | Kind::Renderer => return Err(CanvasError::NoFile(rel.to_owned())),
    };
    let sub = safe_relative(rel).ok_or_else(|| CanvasError::NoFile(rel.to_owned()))?;
    let real = inside(roots, &base.join(sub), rel)?;
    let bytes = std::fs::read(&real).map_err(io)?;
    Ok((bytes, crate::widget::mime(&real)))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// No scripts in rendered Markdown: a file from a repository (e.g. a third party's README) may
/// carry raw HTML, and a script there could read the session's files through the canvas's
/// origin. Styles inline, images from anywhere.
const MARKDOWN_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src * data:; font-src *";

/// Markdown as a whole HTML page (CommonMark with tables, task lists, strikethrough,
/// footnotes), styled for Meninx's dark detail area; scripts are blocked ([`MARKDOWN_CSP`]).
pub fn markdown_page(title: &str, markdown: &str) -> String {
    use pulldown_cmark::{Options, Parser, html};
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_HEADING_ATTRIBUTES;
    let mut body = String::with_capacity(markdown.len() * 3 / 2);
    html::push_html(&mut body, Parser::new_ext(markdown, opts));
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\
<meta http-equiv=\"Content-Security-Policy\" content=\"{MARKDOWN_CSP}\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>{}</title><style>{MARKDOWN_CSS}</style></head>\n<body><main>\n{body}</main></body></html>\n",
        escape(title)
    )
}

const MARKDOWN_CSS: &str = "\
:root{color-scheme:dark}\
body{margin:0;background:#1e1f22;color:#d4d6db;font:14px/1.6 system-ui,-apple-system,'Segoe UI',sans-serif}\
main{max-width:860px;margin:0 auto;padding:20px 24px 48px}\
h1,h2,h3,h4{color:#eceef2;line-height:1.3;margin:1.4em 0 .5em}\
h1{font-size:1.7em;border-bottom:1px solid #3a3d44;padding-bottom:.3em}\
h2{font-size:1.35em;border-bottom:1px solid #3a3d44;padding-bottom:.25em}\
a{color:#6ea8fe}\
code{font:12.5px/1.5 'Cascadia Mono',Consolas,'SF Mono',monospace;background:#2b2d31;padding:.1em .35em;border-radius:4px}\
pre{background:#2b2d31;padding:12px 14px;border-radius:6px;overflow:auto}\
pre code{background:none;padding:0}\
blockquote{margin:0;padding:0 1em;color:#9da1aa;border-left:3px solid #3a3d44}\
table{border-collapse:collapse;margin:1em 0}\
th,td{border:1px solid #3a3d44;padding:5px 10px}\
th{background:#2b2d31}\
img{max-width:100%}\
hr{border:0;border-top:1px solid #3a3d44}\
li>input[type=checkbox]{margin-right:.4em}";

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> crate::paths::TempDir {
        crate::paths::TempDir::new(tag)
    }

    #[test]
    fn ids_from_titles() {
        assert_eq!(id_from_title("Login page v2"), "login-page-v2");
        assert_eq!(id_from_title("  --Chart: Q3!! "), "chart-q3");
        assert_eq!(id_from_title("캔버스"), "canvas");
        assert_eq!(id_from_title(&"a".repeat(80)).len(), MAX_ID);
        assert!(valid_id(&id_from_title(&"ab-".repeat(30))));
        assert!(!valid_id("Bad"));
        assert_eq!(Kind::parse("md"), Some(Kind::Markdown));
        assert_eq!(Kind::parse("pdf"), None);
    }

    #[test]
    fn legacy_folder_moves() {
        let t = tmp("canvas-legacy");
        let paths = Paths::new(t.0.join("data"));
        put_content(&paths, "s1", "old", "Old", Kind::Html, "<p>old</p>").unwrap();
        let dir = paths.session_dir("s1");
        std::fs::rename(dir.join("canvases"), dir.join(LEGACY_DIR)).unwrap();
        assert_eq!(list(&paths, "s1").len(), 1);
        assert!(dir.join("canvases/old.json").is_file());
        assert!(!dir.join(LEGACY_DIR).exists());
    }

    #[test]
    fn content_canvases_replace_and_serve() {
        let t = tmp("canvas-content");
        let paths = Paths::new(t.0.join("data"));
        let root = t.0.join("ws");
        std::fs::create_dir_all(root.join("img")).unwrap();
        std::fs::write(root.join("img/a.png"), b"PNG").unwrap();
        let p = put_content(&paths, "s1", "page", " Page ", Kind::Html, "<p>one</p>").unwrap();
        assert_eq!(p.title, "Page");
        assert_eq!(read(&paths, "s1", std::slice::from_ref(&root), "page", "/").unwrap().0, b"<p>one</p>");
        put_content(&paths, "s1", "page", "Page", Kind::Html, "<p>two</p>").unwrap();
        let (body, mime) = read(&paths, "s1", std::slice::from_ref(&root), "page", "").unwrap();
        assert_eq!(body, b"<p>two</p>");
        assert!(mime.starts_with("text/html"));
        // Rendered Markdown runs no scripts (raw HTML in it is kept, the policy blocks it).
        let md = markdown_page("t", "# Hi\n<script>alert(1)</script>");
        assert!(md.contains("Content-Security-Policy") && md.contains("default-src 'none'"));
        assert!(!md.contains("script-src"), "no script source is allowed");
        assert!(canvases_dir(&paths, "s1").join("page.html").is_file());
        // Relative files come from the session folder, never from outside it.
        let (img, mime) = read(&paths, "s1", std::slice::from_ref(&root), "page", "/img/a.png").unwrap();
        assert_eq!((img.as_slice(), mime), (&b"PNG"[..], "image/png"));
        assert!(matches!(read(&paths, "s1", std::slice::from_ref(&root), "page", "/../data/x"), Err(CanvasError::NoFile(_))));
        assert!(matches!(read(&paths, "s1", std::slice::from_ref(&root), "page", "/nope.css"), Err(CanvasError::NoFile(_))));
        // Another session does not see it.
        assert!(matches!(read(&paths, "s2", std::slice::from_ref(&root), "page", ""), Err(CanvasError::NotFound(_))));

        let md = put_content(&paths, "s1", "notes", "Notes <1>", Kind::Markdown, "# Hi\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n- [x] done\n").unwrap();
        assert_eq!(md.kind, Kind::Markdown);
        let html = String::from_utf8(read(&paths, "s1", std::slice::from_ref(&root), "notes", "").unwrap().0).unwrap();
        assert!(html.contains("<h1>Hi</h1>"), "{html}");
        assert!(html.contains("<table>"));
        assert!(html.contains("checkbox"));
        assert!(html.contains("<title>Notes &lt;1&gt;</title>"));

        assert_eq!(list(&paths, "s1").len(), 2);
        assert!(matches!(
            put_content(&paths, "s1", "Bad id", "x", Kind::Html, ""),
            Err(CanvasError::BadId(_))
        ));
        assert!(matches!(
            put_content(&paths, "s1", "x", "  ", Kind::Html, ""),
            Err(CanvasError::Invalid(_))
        ));
        assert!(remove(&paths, "s1", "page"));
        assert!(matches!(load(&paths, "s1", "page"), Err(CanvasError::NotFound(_))));
    }

    #[test]
    fn file_canvases_stay_in_the_session_folder() {
        let t = tmp("canvas-file");
        let paths = Paths::new(t.0.join("data"));
        let root = t.0.join("ws");
        std::fs::create_dir_all(root.join("site/css")).unwrap();
        std::fs::write(root.join("site/index.html"), "<link href=\"css/a.css\">").unwrap();
        std::fs::write(root.join("site/css/a.css"), "p{}").unwrap();
        std::fs::write(root.join("README.md"), "# Readme").unwrap();
        std::fs::write(root.join("main.rs"), "fn main(){}").unwrap();
        std::fs::write(t.0.join("secret.html"), "x").unwrap();

        put_file(&paths, "s1", std::slice::from_ref(&root), "site", "Site", "site/index.html").unwrap();
        let (b, mime) = read(&paths, "s1", std::slice::from_ref(&root), "site", "").unwrap();
        assert_eq!((b.as_slice(), mime), (&b"<link href=\"css/a.css\">"[..], "text/html; charset=utf-8"));
        // Relative to the file's folder.
        assert_eq!(read(&paths, "s1", std::slice::from_ref(&root), "site", "/css/a.css").unwrap().0, b"p{}");
        // `..` is refused even when it stays inside the folder.
        assert!(read(&paths, "s1", std::slice::from_ref(&root), "site", "/../README.md").is_err());

        // Absolute paths inside the folder are fine; Markdown files are rendered.
        let abs = root.join("README.md").display().to_string();
        put_file(&paths, "s1", std::slice::from_ref(&root), "readme", "Readme", &abs).unwrap();
        let html = String::from_utf8(read(&paths, "s1", std::slice::from_ref(&root), "readme", "").unwrap().0).unwrap();
        assert!(html.contains("<h1>Readme</h1>"));

        // Outside the folder, missing, or not something a canvas shows.
        let out = t.0.join("secret.html").display().to_string();
        assert!(matches!(put_file(&paths, "s1", std::slice::from_ref(&root), "x", "X", &out), Err(CanvasError::NoFile(_))));
        assert!(matches!(put_file(&paths, "s1", std::slice::from_ref(&root), "x", "X", "../secret.html"), Err(CanvasError::NoFile(_))));
        assert!(matches!(put_file(&paths, "s1", std::slice::from_ref(&root), "x", "X", "nope.html"), Err(CanvasError::NoFile(_))));
        assert!(matches!(put_file(&paths, "s1", std::slice::from_ref(&root), "x", "X", "main.rs"), Err(CanvasError::Invalid(_))));
        assert!(matches!(put_file(&paths, "s1", std::slice::from_ref(&root), "x", "X", ""), Err(CanvasError::Invalid(_))));

        // A file that went away later.
        std::fs::remove_file(root.join("README.md")).unwrap();
        assert!(matches!(read(&paths, "s1", std::slice::from_ref(&root), "readme", ""), Err(CanvasError::NoFile(_))));
    }

    #[test]
    fn url_canvases() {
        let t = tmp("canvas-url");
        let paths = Paths::new(t.0.join("data"));
        let p = put_url(&paths, "s1", "docs", "Docs", " https://example.com/a ").unwrap();
        assert_eq!(p.url.as_deref(), Some("https://example.com/a"));
        assert!(put_url(&paths, "s1", "x", "X", "javascript:alert(1)").is_err());
        assert!(put_url(&paths, "s1", "x", "X", "file:///c:/x").is_err());
        assert!(put_url(&paths, "s1", "x", "X", "https://").is_err());
        assert!(read(&paths, "s1", std::slice::from_ref(&t.0), "docs", "").is_err());
    }

    #[test]
    fn renderer_canvases_keep_their_content() {
        let t = tmp("canvas-renderer");
        let paths = Paths::new(t.0.join("data"));
        let mut p = put_renderer(&paths, "s1", "order", "Order", "a2ui", r#"{"a":1}"#).unwrap();
        assert_eq!((p.kind, p.renderer.as_deref()), (Kind::Renderer, Some("a2ui")));
        assert_eq!(content(&paths, "s1", "order").unwrap(), br#"{"a":1}"#);
        // Its page and files come from the renderer, not from here.
        assert!(read(&paths, "s1", std::slice::from_ref(&t.0), "order", "").is_err());
        set_events(&paths, "s1", &mut p, Events::Prompt).unwrap();
        // Shown as HTML again: no content any more.
        put_content(&paths, "s1", "order", "Order", Kind::Html, "<p>").unwrap();
        assert!(content(&paths, "s1", "order").is_err());
        assert!(!canvases_dir(&paths, "s1").join("order.content").exists());
        put_renderer(&paths, "s1", "order", "Order", "a2ui", "[]").unwrap();
        assert!(remove(&paths, "s1", "order"));
        assert!(!canvases_dir(&paths, "s1").join("order.content").exists());
    }

    #[test]
    fn events_only_for_html_pages() {
        let t = tmp("canvas-events");
        let paths = Paths::new(t.0.join("data"));
        let root = t.0.join("ws");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("form.html"), "<form>").unwrap();
        std::fs::write(root.join("notes.md"), "# x").unwrap();
        assert_eq!(Events::parse("queue"), Some(Events::Queue));
        assert_eq!(Events::parse(""), Some(Events::Off));
        assert_eq!(Events::parse("push"), None);

        let mut p = put_content(&paths, "s1", "page", "Page", Kind::Html, "<p>").unwrap();
        assert_eq!(p.events, Events::Off);
        set_events(&paths, "s1", &mut p, Events::Prompt).unwrap();
        assert_eq!(load(&paths, "s1", "page").unwrap().events, Events::Prompt);
        // Showing it again starts without events (the agent says again what it wants).
        assert_eq!(put_content(&paths, "s1", "page", "Page", Kind::Html, "<p>").unwrap().events, Events::Off);

        let mut f = put_file(&paths, "s1", std::slice::from_ref(&root), "form", "Form", "form.html").unwrap();
        set_events(&paths, "s1", &mut f, Events::Queue).unwrap();
        for mut p in [
            put_content(&paths, "s1", "md", "Md", Kind::Markdown, "# x").unwrap(),
            put_file(&paths, "s1", std::slice::from_ref(&root), "notes", "Notes", "notes.md").unwrap(),
            put_url(&paths, "s1", "web", "Web", "https://example.com").unwrap(),
        ] {
            assert!(matches!(set_events(&paths, "s1", &mut p, Events::Prompt), Err(CanvasError::Invalid(_))), "{}", p.id);
            set_events(&paths, "s1", &mut p, Events::Off).unwrap();
        }
    }
}
