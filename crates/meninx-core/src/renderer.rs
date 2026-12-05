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
//! session (it may be someone else's code). A renderer that lists `tools` (Meninx tools, host
//! features) may call them once the user allowed this version of its files ([`fingerprint`]);
//! its pages then run only their own scripts ([`TOOLS_CSP`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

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
    /// Meninx tools (`meninx_*`) and host features (`exec`, `fs`, `terminal`, `sessions`) the
    /// page calls; each version of the renderer's files needs the user's approval.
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
    for t in &m.tools {
        if !valid_tool(t) {
            return Err(format!(
                "{MANIFEST}: `tools` lists `{t}`; a renderer lists Meninx tools (`meninx_...`) and host \
                 features ({}) by name",
                crate::widget::FEATURES.join(", ")
            ));
        }
    }
    Ok(m)
}

/// A name a renderer may list in `tools`: a host feature or a `meninx_*` tool name (whether
/// Meninx has that tool is checked when it is called). Never `*`.
fn valid_tool(t: &str) -> bool {
    crate::widget::FEATURES.contains(&t)
        || t.strip_prefix("meninx_")
            .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
}

/// The Content-Security-Policy of the pages of a renderer that lists `tools`: only its own
/// scripts (no inline scripts or handlers, no other sites), so content it draws or a changed
/// web library cannot use the tools the user allowed.
pub const TOOLS_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' data: blob:; connect-src 'self'; \
     frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

/// At most this many files in a renderer folder ([`fingerprint`]).
const MAX_FILES: usize = 2000;
/// And this many bytes in all.
const MAX_TOTAL: u64 = 64 * 1024 * 1024;

/// What a renderer's files are: a SHA-256 per file (`/`-separated paths relative to its folder)
/// and one of them all. An approval of its tools holds for this `hash` only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub hash: String,
    pub files: BTreeMap<String, String>,
}

impl Fingerprint {
    /// The files added, changed or removed since `old`.
    pub fn changed_since(&self, old: &Fingerprint) -> Vec<String> {
        let mut out: Vec<String> = self
            .files
            .iter()
            .filter(|(f, h)| old.files.get(*f) != Some(h))
            .map(|(f, _)| f.clone())
            .collect();
        out.extend(old.files.keys().filter(|f| !self.files.contains_key(*f)).cloned());
        out.sort();
        out
    }

    /// The short form kept with approvals.
    pub fn short(&self) -> &str {
        &self.hash[..self.hash.len().min(16)]
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The fingerprint of renderer `r`'s files now (every file of its folder, hidden ones too).
pub fn fingerprint(r: &Renderer) -> Result<Fingerprint, String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
        let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot read `{}`: {e}", dir.display()))?;
        for e in rd.flatten() {
            let path = e.path();
            if e.file_type().map_err(|e| e.to_string())?.is_dir() {
                walk(root, &path, out)?;
            } else {
                let rel = path.strip_prefix(root).map_err(|e| e.to_string())?;
                let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                out.push((rel.join("/"), path));
                if out.len() > MAX_FILES {
                    return Err(format!("the renderer has more than {MAX_FILES} files"));
                }
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(&r.dir, &r.dir, &mut files)?;
    files.sort();
    let (mut all, mut total, mut map) = (Sha256::new(), 0u64, BTreeMap::new());
    for (rel, path) in files {
        let bytes = std::fs::read(&path).map_err(|e| format!("cannot read `{rel}`: {e}"))?;
        total += bytes.len() as u64;
        if total > MAX_TOTAL {
            return Err(format!("renderer `{}` is larger than 64 MiB", r.id));
        }
        let h = hex(&Sha256::digest(&bytes));
        all.update(rel.as_bytes());
        all.update([0]);
        all.update(h.as_bytes());
        all.update(b"\n");
        map.insert(rel, h);
    }
    Ok(Fingerprint {
        hash: hex(&all.finalize()),
        files: map,
    })
}

/// The key of renderer `id` of profile `profile` in the widgets' block policy
/// (`widget::Policy`): `renderer:<profile>/<id>`.
pub fn policy_key(profile: &str, id: &str) -> String {
    format!("{POLICY_PREFIX}{profile}/{id}")
}

/// What renderer keys of the block policy start with.
pub const POLICY_PREFIX: &str = "renderer:";

/// `<data>/renderer-approvals.json`: per `<profile>/<renderer>`, the files the user last
/// allowed its tools for (to show what changed when asking again).
pub fn approved_file(paths: &crate::paths::Paths) -> PathBuf {
    paths.root().join("renderer-approvals.json")
}

/// The files last allowed for `key` (`<profile>/<renderer>`).
pub fn last_approved(paths: &crate::paths::Paths, key: &str) -> Option<Fingerprint> {
    let all: BTreeMap<String, Fingerprint> = crate::paths::read_json(&approved_file(paths)).ok().flatten()?;
    all.get(key).cloned()
}

/// Keep `fp` as the files last allowed for `key`.
pub fn set_approved(paths: &crate::paths::Paths, key: &str, fp: &Fingerprint) -> crate::Result<()> {
    let file = approved_file(paths);
    let mut all: BTreeMap<String, Fingerprint> = crate::paths::read_json(&file).ok().flatten().unwrap_or_default();
    all.insert(key.to_owned(), fp.clone());
    crate::paths::write_json(&file, &all)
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
        let m = parse_manifest(br#"{"name": "X", "tools": ["exec", "fs", "meninx_send_to_session"]}"#).unwrap();
        assert_eq!(m.tools, ["exec", "fs", "meninx_send_to_session"]);
        for (text, needle) in [
            (r#"{"name": " "}"#, "`name`"),
            (r#"{"name": "X", "entry": "../x.html"}"#, "`entry`"),
            (r#"{"name": "X", "entry": "app.js"}"#, ".html"),
            (r#"{"name": "X", "tools": ["*"]}"#, "`tools`"),
            (r#"{"name": "X", "tools": ["rm"]}"#, "`tools`"),
            (r#"{"name": "X", "tools": ["meninx_"]}"#, "`tools`"),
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

    #[test]
    fn fingerprints() {
        let t = tmp("renderer-fp");
        let p = t.0.join("profile");
        put(&p, "renderers/x/renderer.json", r#"{"name": "X", "tools": ["exec"]}"#);
        put(&p, "renderers/x/index.html", "<p>");
        put(&p, "renderers/x/lib/app.js", "a()");
        let r = load(&p, "x").unwrap();
        let a = fingerprint(&r).unwrap();
        assert_eq!(a.files.keys().collect::<Vec<_>>(), ["index.html", "lib/app.js", "renderer.json"]);
        assert_eq!((a.hash.len(), a.short().len()), (64, 16));
        assert_eq!(fingerprint(&r).unwrap(), a, "the same files, the same fingerprint");
        put(&p, "renderers/x/lib/app.js", "b()");
        put(&p, "renderers/x/lib/new.js", "c()");
        let b = fingerprint(&r).unwrap();
        assert_ne!(a.hash, b.hash);
        assert_eq!(b.changed_since(&a), ["lib/app.js", "lib/new.js"]);
        std::fs::remove_file(p.join("renderers/x/lib/new.js")).unwrap();
        assert_eq!(fingerprint(&r).unwrap().changed_since(&b), ["lib/new.js"]);

        let paths = crate::paths::Paths::new(t.0.join("data"));
        assert_eq!(last_approved(&paths, "default/x"), None);
        set_approved(&paths, "default/x", &a).unwrap();
        assert_eq!(last_approved(&paths, "default/x"), Some(a));
    }
}
