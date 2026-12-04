//! Preview renderers (`docs/preview-renderers.md`): pages kept in a profile
//! (`configurations/<slug>/renderers/<id>/`) that draw what an agent sends, so the agent's
//! `meninx_preview {kind: "<id>", content}` sends only data (A2UI JSON, a component, ...). A
//! renderer is plain HTML / JS / CSS (no build step) with a `renderer.json`:
//!
//! ```json
//! {"name": "A2UI", "description": "...", "entry": "index.html",
//!  "content": "json", "events": "prompt"}
//! ```
//!
//! and optionally a `GUIDE.md` for agents (the content format, the events it sends). Its page
//! gets the content and sends events through `window.meninx.preview`; it gets no files of the
//! session (it may be someone else's code).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::preview::{Events, MAX_SIZE};
use crate::widget::safe_relative;

/// `renderers`: one folder per renderer in a profile.
pub const RENDERERS_DIR: &str = "renderers";
/// The renderer's manifest.
pub const MANIFEST: &str = "renderer.json";
/// Its guide for agents (optional).
pub const GUIDE: &str = "GUIDE.md";

/// The `kind`s of previews Meninx has itself: no renderer may take these names.
const BUILT_IN: &[&str] = &["html", "markdown", "md", "file", "url", "renderer"];

/// What content a renderer takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Content {
    /// JSON (checked when the agent sends it); `content` may be given as a JSON value.
    Json,
    /// Text, given as a string.
    Text,
    /// Anything: a string as it is, other JSON values as JSON text.
    #[default]
    Any,
}

impl Content {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Text => "text",
            Self::Any => "any",
        }
    }
}

/// `renderer.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_entry")]
    pub entry: String,
    #[serde(default)]
    pub content: Content,
    /// How the page's events reach the agent unless the agent's call says otherwise.
    #[serde(default)]
    pub events: Events,
    /// Meninx tools / host features the page wants (not supported yet: they will need the
    /// user's approval, like a widget's).
    #[serde(default)]
    pub tools: Vec<String>,
}

fn default_entry() -> String {
    "index.html".into()
}

/// A renderer of a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renderer {
    /// Its folder name: the `kind` agents use.
    pub id: String,
    pub manifest: Manifest,
    pub dir: PathBuf,
    /// It has a `GUIDE.md`.
    pub guide: bool,
}

/// A renderer folder name: lowercase a-z, 0-9 and `-` (like skills), not a built-in kind.
pub fn valid_id(id: &str) -> bool {
    crate::skill::valid_name(id) && id.len() <= crate::preview::MAX_ID && !BUILT_IN.contains(&id)
}

/// `<profile dir>/renderers`.
pub fn renderers_dir(profile_dir: &Path) -> PathBuf {
    profile_dir.join(RENDERERS_DIR)
}

/// Check a manifest's text; the reason it is refused (for the agent).
pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest, String> {
    let m: Manifest = serde_json::from_slice(bytes).map_err(|e| {
        format!(
            "{MANIFEST} is not valid ({e}); expected {{\"name\": \"...\", \"description\": \"...\", \
             \"entry\": \"index.html\", \"content\": \"json\" | \"text\" | \"any\", \
             \"events\": \"prompt\" | \"queue\" | \"off\"}}"
        )
    })?;
    if m.name.trim().is_empty() {
        return Err(format!("{MANIFEST}: `name` is empty"));
    }
    if safe_relative(&m.entry).is_none() {
        return Err(format!("{MANIFEST}: `entry` must be a path inside the renderer folder"));
    }
    if !matches!(ext(Path::new(&m.entry)).as_str(), "html" | "htm") {
        return Err(format!("{MANIFEST}: `entry` must be an .html page"));
    }
    if !m.tools.is_empty() {
        return Err(format!(
            "{MANIFEST}: `tools` are not supported yet (a renderer gets its content and sends events; \
             build a widget for Meninx tools)"
        ));
    }
    Ok(m)
}

fn ext(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// Renderer `id` of the profile in `profile_dir`.
pub fn load(profile_dir: &Path, id: &str) -> Result<Renderer, String> {
    if !valid_id(id) {
        return Err(format!("`{id}` is not a renderer name (lowercase a-z, 0-9 and -)"));
    }
    let dir = renderers_dir(profile_dir).join(id);
    let bytes = std::fs::read(dir.join(MANIFEST)).map_err(|_| format!("no renderer `{id}` in this session's profile"))?;
    let manifest = parse_manifest(&bytes).map_err(|e| format!("renderer `{id}`: {e}"))?;
    if !dir.join(safe_relative(&manifest.entry).expect("checked")).is_file() {
        return Err(format!("renderer `{id}`: its entry `{}` is missing", manifest.entry));
    }
    let guide = dir.join(GUIDE).is_file();
    Ok(Renderer {
        id: id.to_owned(),
        manifest,
        dir,
        guide,
    })
}

/// The renderers of the profile in `profile_dir` (by id), with the problems of those that
/// cannot be used.
pub fn list(profile_dir: &Path) -> Vec<Result<Renderer, (String, String)>> {
    let Ok(rd) = std::fs::read_dir(renderers_dir(profile_dir)) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    ids.sort();
    ids.into_iter()
        .map(|id| load(profile_dir, &id).map_err(|e| (id, e)))
        .collect()
}

/// Its guide for agents, if it has one.
pub fn guide(r: &Renderer) -> Option<String> {
    std::fs::read_to_string(r.dir.join(GUIDE)).ok()
}

/// A file of the renderer (`rel` empty: its entry page), never outside its folder: bytes and
/// media type.
pub fn file(r: &Renderer, rel: &str) -> Result<(Vec<u8>, &'static str), String> {
    let rel = rel.trim_start_matches(['/', '\\']);
    let rel = if rel.is_empty() { r.manifest.entry.as_str() } else { rel };
    let missing = || format!("no file `{rel}` in renderer `{}`", r.id);
    let sub = safe_relative(rel).ok_or_else(missing)?;
    let real = std::fs::canonicalize(r.dir.join(sub)).map_err(|_| missing())?;
    let root = std::fs::canonicalize(&r.dir).map_err(|_| missing())?;
    if !real.starts_with(&root) || !real.is_file() {
        return Err(missing());
    }
    if std::fs::metadata(&real).map_err(|_| missing())?.len() > MAX_SIZE {
        return Err(format!("`{rel}` is larger than 8 MiB"));
    }
    let bytes = std::fs::read(&real).map_err(|e| e.to_string())?;
    Ok((bytes, crate::widget::mime(&real)))
}

/// What the agent sent as `content`, as stored text, checked against what the renderer takes.
pub fn content_text(r: &Renderer, content: &serde_json::Value) -> Result<String, String> {
    let text = match (r.manifest.content, content) {
        (_, serde_json::Value::Null) => return Err(format!("`content` is required for renderer `{}`", r.id)),
        (Content::Text, serde_json::Value::String(s)) | (Content::Any, serde_json::Value::String(s)) => s.clone(),
        (Content::Text, _) => return Err(format!("renderer `{}` takes text: give `content` as a string", r.id)),
        (Content::Json, serde_json::Value::String(s)) => {
            serde_json::from_str::<serde_json::Value>(s)
                .map_err(|e| format!("renderer `{}` takes JSON: `content` is not JSON ({e})", r.id))?;
            s.clone()
        }
        (_, v) => v.to_string(),
    };
    if text.len() as u64 > MAX_SIZE {
        return Err("`content` is larger than 8 MiB".into());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> crate::paths::TempDir {
        crate::paths::TempDir::new(tag)
    }

    fn put(dir: &Path, rel: &str, text: &str) {
        let f = dir.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }

    #[test]
    fn manifests() {
        let m = parse_manifest(br#"{"name": "A2UI", "content": "json", "events": "prompt"}"#).unwrap();
        assert_eq!((m.entry.as_str(), m.content, m.events), ("index.html", Content::Json, Events::Prompt));
        let m = parse_manifest(br#"{"name": "X"}"#).unwrap();
        assert_eq!((m.content, m.events), (Content::Any, Events::Off));
        for (text, needle) in [
            (r#"{"name": " "}"#, "`name`"),
            (r#"{"name": "X", "entry": "../x.html"}"#, "`entry`"),
            (r#"{"name": "X", "entry": "app.js"}"#, ".html"),
            (r#"{"name": "X", "tools": ["exec"]}"#, "`tools`"),
            (r#"{"name": "X", "colour": "red"}"#, "not valid"),
            (r#"{"name": "X", "events": "push"}"#, "not valid"),
        ] {
            let e = parse_manifest(text.as_bytes()).unwrap_err();
            assert!(e.contains(needle), "{text}: {e}");
        }
        assert!(valid_id("a2ui") && valid_id("react-jsx"));
        assert!(!valid_id("html") && !valid_id("A2UI") && !valid_id("") && !valid_id("a/b"));
    }

    #[test]
    fn renderers_of_a_profile() {
        let t = tmp("renderers");
        let p = t.0.join("profile");
        assert!(list(&p).is_empty());
        put(&p, "renderers/a2ui/renderer.json", r#"{"name": "A2UI", "content": "json", "events": "prompt"}"#);
        put(&p, "renderers/a2ui/index.html", "<div id=root></div>");
        put(&p, "renderers/a2ui/lib/app.js", "x()");
        put(&p, "renderers/a2ui/GUIDE.md", "# A2UI\nSend messages.");
        put(&p, "renderers/broken/renderer.json", "{");
        put(&p, "renderers/noentry/renderer.json", r#"{"name": "N"}"#);
        put(&p, "secret.txt", "s");

        let all = list(&p);
        assert_eq!(all.len(), 3);
        let r = all[0].clone().unwrap();
        assert_eq!((r.id.as_str(), r.manifest.name.as_str(), r.guide), ("a2ui", "A2UI", true));
        assert!(matches!(&all[1], Err((id, e)) if id == "broken" && e.contains("not valid")));
        assert!(matches!(&all[2], Err((id, e)) if id == "noentry" && e.contains("missing")));
        assert!(load(&p, "nope").unwrap_err().contains("no renderer"));
        assert!(load(&p, "html").is_err());
        assert_eq!(guide(&r).unwrap(), "# A2UI\nSend messages.");

        // Its files, never anything outside its folder.
        assert_eq!(file(&r, "").unwrap(), (b"<div id=root></div>".to_vec(), "text/html; charset=utf-8"));
        assert_eq!(file(&r, "/lib/app.js").unwrap().0, b"x()");
        assert!(file(&r, "/../../secret.txt").is_err());
        assert!(file(&r, "/nope.js").is_err());

        // Content checked against what it takes.
        assert_eq!(content_text(&r, &serde_json::json!({"a": 1})).unwrap(), r#"{"a":1}"#);
        assert_eq!(content_text(&r, &serde_json::json!("[1]")).unwrap(), "[1]");
        assert!(content_text(&r, &serde_json::json!("{not")).unwrap_err().contains("not JSON"));
        assert!(content_text(&r, &serde_json::Value::Null).unwrap_err().contains("required"));
        let mut text = r.clone();
        text.manifest.content = Content::Text;
        assert_eq!(content_text(&text, &serde_json::json!("<b>")).unwrap(), "<b>");
        assert!(content_text(&text, &serde_json::json!({"a": 1})).is_err());
    }
}
