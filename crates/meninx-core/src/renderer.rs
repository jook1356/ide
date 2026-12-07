//! Canvas renderers (`docs/canvas-renderers.md`): pages the user installs into Meninx's data
//! folder (`<data>/renderers/<id>/`, [`install`]) and turns on per profile, that draw what an
//! agent sends, so the agent's
//! `meninx_canvas {kind: "<id>", content}` sends only data (A2UI JSON, a component, ...). A
//! renderer is plain HTML / JS / CSS (no build step) with a `renderer.json`:
//!
//! ```json
//! {"name": "A2UI", "description": "...", "entry": "index.html",
//!  "content": "json", "events": "prompt"}
//! ```
//!
//! and optionally a `GUIDE.md` for agents (the content format, the events it sends). Its page
//! gets the content and sends events through `window.meninx.canvas`; it gets no files of the
//! session (it may be someone else's code). A renderer that lists `tools` (Meninx tools, host
//! features) may call them once the user allowed this version of its files ([`fingerprint`]);
//! its pages then run only their own scripts ([`TOOLS_CSP`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::canvas::{Events, MAX_SIZE};
use crate::widget::safe_relative;

/// `<data>/renderers`: one folder per installed renderer.
pub const RENDERERS_DIR: &str = "renderers";
/// `<data>/renderers/installed.json`: where each came from ([`Installed`]).
pub const INSTALLED_FILE: &str = "installed.json";
/// The renderer's manifest.
pub const MANIFEST: &str = "renderer.json";
/// Its guide for agents (optional).
pub const GUIDE: &str = "GUIDE.md";

/// The `kind`s of canvases Meninx has itself: no renderer may take these names.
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
    crate::skill::valid_name(id) && id.len() <= crate::canvas::MAX_ID && !BUILT_IN.contains(&id)
}

/// `<data>/renderers`: the installed renderers.
pub fn store_dir(paths: &crate::paths::Paths) -> PathBuf {
    paths.root().join(RENDERERS_DIR)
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

/// Installed renderer `id` (`store`: [`store_dir`]).
pub fn load(store: &Path, id: &str) -> Result<Renderer, String> {
    if !valid_id(id) {
        return Err(format!("`{id}` is not a renderer name (lowercase a-z, 0-9 and -)"));
    }
    let dir = store.join(id);
    let bytes = std::fs::read(dir.join(MANIFEST)).map_err(|_| format!("no renderer `{id}` is installed"))?;
    from_dir(id, dir, &bytes)
}

/// The renderer in `dir` whose manifest is `bytes`.
fn from_dir(id: &str, dir: PathBuf, bytes: &[u8]) -> Result<Renderer, String> {
    let manifest = parse_manifest(bytes).map_err(|e| format!("renderer `{id}`: {e}"))?;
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

/// The installed renderers (by id), with the problems of those that cannot be used.
pub fn list(store: &Path) -> Vec<Result<Renderer, (String, String)>> {
    let Ok(rd) = std::fs::read_dir(store) else {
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
        .map(|id| load(store, &id).map_err(|e| (id, e)))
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

// --- Profiles: which installed renderers a profile uses

/// Renderer `id` for a session of a profile that turned on `enabled`.
pub fn for_profile(paths: &crate::paths::Paths, enabled: &[String], id: &str) -> Result<Renderer, String> {
    if !enabled.iter().any(|e| e == id) {
        let installed = valid_id(id) && store_dir(paths).join(id).join(MANIFEST).is_file();
        return Err(if installed {
            format!(
                "renderer `{id}` is installed but not turned on for this session's profile (the user turns \
                 it on in the profile page)"
            )
        } else {
            format!("no renderer `{id}` is installed")
        });
    }
    load(&store_dir(paths), id)
}

/// The renderers a profile turned on (`enabled`), with the problems of those that cannot be
/// used (also: turned on but no longer installed).
pub fn of_profile(paths: &crate::paths::Paths, enabled: &[String]) -> Vec<Result<Renderer, (String, String)>> {
    let mut ids: Vec<&String> = enabled.iter().collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .map(|id| load(&store_dir(paths), id).map_err(|e| (id.clone(), e)))
        .collect()
}

// --- Installing (`docs/canvas-renderers.md` "7. 렌더러 설치")

/// What an installed renderer was fetched from. The user picks the kind; nothing is guessed
/// from the location.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// A folder on the server.
    Folder,
    /// A `.zip` file on the server.
    Zip,
    /// An `https://` address of a zip.
    Url,
    /// A git repository (cloned by the server's git).
    Git,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Zip => "zip",
            Self::Url => "url",
            Self::Git => "git",
        }
    }
}

/// Where a renderer comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub kind: SourceKind,
    /// The folder or `.zip` (a server path), the zip's address, the repository.
    pub location: String,
    /// git: a branch or tag (`None`: the repository's default branch).
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// url: the zip's SHA-256 (hex): another file is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// The renderer's folder inside what was fetched (`/`-separated; empty: its top).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subpath: String,
}

/// The record of an installed renderer (`installed.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub source: Source,
    /// Unix seconds.
    pub installed_at: u64,
    pub updated_at: u64,
}

/// The records of the installed renderers, by id.
pub fn installed(paths: &crate::paths::Paths) -> BTreeMap<String, Installed> {
    crate::paths::read_json(&store_dir(paths).join(INSTALLED_FILE))
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn save_installed(paths: &crate::paths::Paths, all: &BTreeMap<String, Installed>) -> Result<(), String> {
    crate::paths::write_json(&store_dir(paths).join(INSTALLED_FILE), all).map_err(|e| e.to_string())
}

/// A renderer found in fetched files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Its folder relative to the top (`/`-separated; empty: the top).
    pub subpath: String,
    /// The id it installs as (its folder's name, or `top_name` for the top).
    pub id: String,
    /// Its manifest, or why it cannot be used.
    pub manifest: Result<Manifest, String>,
}

/// Folders [`candidates`] does not look into.
const SKIP_DIRS: &[&str] = &[".git", "node_modules"];
/// How deep [`candidates`] looks.
const CANDIDATE_DEPTH: usize = 8;

/// A renderer id made from a folder or file name (`"A2UI Renderer"` -> `a2ui-renderer`).
pub fn id_from_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut out = out.trim_end_matches('-').to_owned();
    out.truncate(crate::canvas::MAX_ID);
    out.trim_end_matches('-').to_owned()
}

/// The renderers in `root` (folders with a `renderer.json`), by subpath. `top_name` names the
/// top folder (a zip's or repository's name).
pub fn candidates(root: &Path, top_name: &str) -> Vec<Candidate> {
    fn walk(root: &Path, dir: &Path, depth: usize, top_name: &str, out: &mut Vec<Candidate>) {
        if let Ok(bytes) = std::fs::read(dir.join(MANIFEST)) {
            let rel: Vec<String> = dir
                .strip_prefix(root)
                .map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            let name = rel.last().map(String::as_str).unwrap_or(top_name);
            out.push(Candidate {
                subpath: rel.join("/"),
                id: id_from_name(name),
                manifest: parse_manifest(&bytes),
            });
            return;
        }
        if depth == 0 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut dirs: Vec<PathBuf> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| !SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref()))
            .map(|e| e.path())
            .collect();
        dirs.sort();
        for d in dirs {
            walk(root, &d, depth - 1, top_name, out);
        }
    }
    let mut out = Vec::new();
    walk(root, root, CANDIDATE_DEPTH, top_name, &mut out);
    out
}

/// At most this many files in an installed renderer.
pub const INSTALL_MAX_FILES: usize = 500;
/// And this many bytes in all (a file may be up to [`MAX_SIZE`], what a page is served).
pub const INSTALL_MAX_TOTAL: u64 = 32 * 1024 * 1024;

/// Why [`install`] did not install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    /// A renderer with this id is installed (install again with `replace`).
    Exists(String),
    Invalid(String),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exists(id) => write!(f, "a renderer `{id}` is already installed"),
            Self::Invalid(e) => f.write_str(e),
        }
    }
}

/// Copy `src` into `dst` (made): no links, nothing in `.git`; checked against the limits.
fn copy_checked(src: &Path, dst: &Path) -> Result<(), String> {
    fn walk(src: &Path, dst: &Path, files: &mut usize, total: &mut u64) -> Result<(), String> {
        std::fs::create_dir_all(dst).map_err(|e| format!("cannot make `{}`: {e}", dst.display()))?;
        let rd = std::fs::read_dir(src).map_err(|e| format!("cannot read `{}`: {e}", src.display()))?;
        for e in rd.flatten() {
            let t = e.file_type().map_err(|e| e.to_string())?;
            let name = e.file_name();
            if t.is_symlink() || (t.is_dir() && name == ".git") {
                continue;
            }
            let (from, to) = (e.path(), dst.join(&name));
            if t.is_dir() {
                walk(&from, &to, files, total)?;
                continue;
            }
            let len = e.metadata().map_err(|e| e.to_string())?.len();
            *files += 1;
            *total += len;
            if *files > INSTALL_MAX_FILES {
                return Err(format!("the renderer has more than {INSTALL_MAX_FILES} files"));
            }
            if len > MAX_SIZE {
                return Err(format!("`{}` is larger than 8 MiB", name.to_string_lossy()));
            }
            if *total > INSTALL_MAX_TOTAL {
                return Err("the renderer is larger than 32 MiB".into());
            }
            std::fs::copy(&from, &to).map_err(|e| format!("cannot copy `{}`: {e}", from.display()))?;
        }
        Ok(())
    }
    walk(src, dst, &mut 0, &mut 0)
}

/// Install the renderer in folder `src` as `id`, fetched from `source`: copied next to the
/// store's renderers, checked, then swapped in. An installed `id` is replaced only with
/// `replace` (an update; the profiles that turned it on keep it).
pub fn install(
    paths: &crate::paths::Paths,
    src: &Path,
    id: &str,
    source: Source,
    replace: bool,
) -> Result<Renderer, InstallError> {
    let bad = InstallError::Invalid;
    if !valid_id(id) {
        return Err(bad(format!(
            "`{id}` cannot be a renderer name (1-{} of lowercase a-z, 0-9 and -, not {})",
            crate::canvas::MAX_ID,
            BUILT_IN.join(", ")
        )));
    }
    let store = store_dir(paths);
    let dst = store.join(id);
    let old_record = installed(paths).remove(id);
    if dst.exists() && !replace {
        return Err(InstallError::Exists(id.to_owned()));
    }
    let bytes = std::fs::read(src.join(MANIFEST)).map_err(|_| bad(format!("no {MANIFEST} in `{}`", src.display())))?;
    from_dir(id, src.to_path_buf(), &bytes).map_err(bad)?;
    let stamp = format!("{}-{}", std::process::id(), crate::paths::now_unix());
    let tmp = store.join(format!(".new-{id}-{stamp}"));
    let result = copy_checked(src, &tmp).and_then(|()| {
        let bytes = std::fs::read(tmp.join(MANIFEST)).map_err(|e| e.to_string())?;
        from_dir(id, tmp.clone(), &bytes).map(|_| ())
    });
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(bad(e));
    }
    let old = store.join(format!(".old-{id}-{stamp}"));
    if dst.exists() {
        std::fs::rename(&dst, &old).map_err(|e| bad(format!("cannot replace `{id}`: {e}")))?;
    }
    if let Err(e) = std::fs::rename(&tmp, &dst) {
        let _ = std::fs::rename(&old, &dst);
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(bad(format!("cannot install `{id}`: {e}")));
    }
    let _ = std::fs::remove_dir_all(&old);
    let now = crate::paths::now_unix();
    let mut all = installed(paths);
    all.insert(
        id.to_owned(),
        Installed {
            source,
            installed_at: old_record.map(|r| r.installed_at).unwrap_or(now),
            updated_at: now,
        },
    );
    save_installed(paths, &all).map_err(bad)?;
    load(&store, id).map_err(bad)
}

/// Remove installed renderer `id` (its files and record).
pub fn uninstall(paths: &crate::paths::Paths, id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err(format!("`{id}` is not a renderer name"));
    }
    let dir = store_dir(paths).join(id);
    let mut all = installed(paths);
    let had = all.remove(id).is_some();
    if !dir.exists() && !had {
        return Err(format!("no renderer `{id}` is installed"));
    }
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("cannot remove `{id}`: {e}"))?;
    }
    save_installed(paths, &all)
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
        put(&p, "a2ui/renderer.json", r#"{"name": "A2UI", "content": "json", "events": "prompt"}"#);
        put(&p, "a2ui/index.html", "<div id=root></div>");
        put(&p, "a2ui/lib/app.js", "x()");
        put(&p, "a2ui/GUIDE.md", "# A2UI\nSend messages.");
        put(&p, "broken/renderer.json", "{");
        put(&p, "noentry/renderer.json", r#"{"name": "N"}"#);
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
    fn install_update_uninstall() {
        let t = tmp("renderer-install");
        let paths = crate::paths::Paths::new(t.0.join("data"));
        let repo = t.0.join("repo");
        put(&repo, "README.md", "# x");
        put(&repo, "examples/A2UI Renderer/renderer.json", r#"{"name": "A2UI", "content": "json"}"#);
        put(&repo, "examples/A2UI Renderer/index.html", "<p>1");
        put(&repo, "examples/A2UI Renderer/.git/HEAD", "x");
        put(&repo, "examples/broken/renderer.json", "{");
        put(&repo, "node_modules/dep/renderer.json", r#"{"name": "D"}"#);
        let c = candidates(&repo, "repo");
        assert_eq!(c.iter().map(|c| (c.subpath.as_str(), c.id.as_str())).collect::<Vec<_>>(),
            [("examples/A2UI Renderer", "a2ui-renderer"), ("examples/broken", "broken")]);
        assert!(c[0].manifest.is_ok() && c[1].manifest.is_err());
        assert_eq!(candidates(&repo.join("examples/broken"), "Top Zip")[0].id, "top-zip");

        let src = Source {
            kind: SourceKind::Folder,
            location: repo.display().to_string(),
            reference: None,
            sha256: None,
            subpath: c[0].subpath.clone(),
        };
        let dir = repo.join("examples/A2UI Renderer");
        let r = install(&paths, &dir, "a2ui", src.clone(), false).unwrap();
        assert_eq!((r.id.as_str(), r.manifest.name.as_str()), ("a2ui", "A2UI"));
        assert!(!store_dir(&paths).join("a2ui/.git").exists(), "no .git");
        let rec = installed(&paths)["a2ui"].clone();
        assert_eq!(rec.source, src);
        assert_eq!(install(&paths, &dir, "a2ui", src.clone(), false).unwrap_err(), InstallError::Exists("a2ui".into()));
        assert!(matches!(install(&paths, &repo.join("examples/broken"), "broken", src.clone(), false),
            Err(InstallError::Invalid(e)) if e.contains("not valid")));
        assert!(matches!(install(&paths, &dir, "html", src.clone(), false), Err(InstallError::Invalid(_))));
        put(&repo, "examples/A2UI Renderer/index.html", "<p>2");
        let r = install(&paths, &dir, "a2ui", src.clone(), true).unwrap();
        assert_eq!(file(&r, "").unwrap().0, b"<p>2");
        assert_eq!(installed(&paths)["a2ui"].installed_at, rec.installed_at);
        assert_eq!(list(&store_dir(&paths)).len(), 1, "no leftover folders, installed.json is no renderer");

        // A profile uses only what it turned on.
        assert!(for_profile(&paths, &[], "a2ui").unwrap_err().contains("not turned on"));
        assert!(for_profile(&paths, &[], "nope").unwrap_err().contains("no renderer"));
        assert_eq!(for_profile(&paths, &["a2ui".into()], "a2ui").unwrap().id, "a2ui");
        let on = of_profile(&paths, &["a2ui".into(), "gone".into()]);
        assert!(on[0].is_ok() && matches!(&on[1], Err((id, _)) if id == "gone"));

        uninstall(&paths, "a2ui").unwrap();
        assert!(installed(&paths).is_empty() && list(&store_dir(&paths)).is_empty());
        assert!(uninstall(&paths, "a2ui").is_err());
    }

    #[test]
    fn fingerprints() {
        let t = tmp("renderer-fp");
        let p = t.0.join("profile");
        put(&p, "x/renderer.json", r#"{"name": "X", "tools": ["exec"]}"#);
        put(&p, "x/index.html", "<p>");
        put(&p, "x/lib/app.js", "a()");
        let r = load(&p, "x").unwrap();
        let a = fingerprint(&r).unwrap();
        assert_eq!(a.files.keys().collect::<Vec<_>>(), ["index.html", "lib/app.js", "renderer.json"]);
        assert_eq!((a.hash.len(), a.short().len()), (64, 16));
        assert_eq!(fingerprint(&r).unwrap(), a, "the same files, the same fingerprint");
        put(&p, "x/lib/app.js", "b()");
        put(&p, "x/lib/new.js", "c()");
        let b = fingerprint(&r).unwrap();
        assert_ne!(a.hash, b.hash);
        assert_eq!(b.changed_since(&a), ["lib/app.js", "lib/new.js"]);
        std::fs::remove_file(p.join("x/lib/new.js")).unwrap();
        assert_eq!(fingerprint(&r).unwrap().changed_since(&b), ["lib/new.js"]);

        let paths = crate::paths::Paths::new(t.0.join("data"));
        assert_eq!(last_approved(&paths, "default/x"), None);
        set_approved(&paths, "default/x", &a).unwrap();
        assert_eq!(last_approved(&paths, "default/x"), Some(a));
    }
}
