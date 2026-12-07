//! Installing canvas renderers (`docs/canvas-renderers.md` "7. 렌더러 설치"): `renderer.install`
//! fetches a source the user picked (a folder or `.zip` on the server, an `https://` zip, a git
//! repository) into a scratch folder, finds the renderers in it and installs the chosen one into
//! `<data>/renderers/` (`meninx_core::renderer::install`). Installing turns it on nowhere:
//! `renderer.enable` does, per profile.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use meninx_core::renderer::{self, Candidate, InstallError, Source, SourceKind};
use meninx_proto::{
    ProtoError, RendererCandidate, RendererInfo, RendererInstallResult, RendererSource, Request, Response,
};

use super::UserCtx;

/// At most this many bytes are downloaded (`url`).
const MAX_DOWNLOAD: u64 = 64 * 1024 * 1024;
/// At most this many bytes are unpacked from a zip, in this many files.
const MAX_UNPACKED: u64 = 128 * 1024 * 1024;
const MAX_UNPACKED_FILES: usize = 20_000;
/// A download or clone gives up after this long.
const FETCH_TIMEOUT: Duration = Duration::from_secs(180);

fn bad(detail: impl Into<String>) -> ProtoError {
    ProtoError::new("renderer").arg("detail", detail.into())
}

fn kind_of(s: &str) -> Result<SourceKind, ProtoError> {
    Ok(match s {
        "folder" => SourceKind::Folder,
        "zip" => SourceKind::Zip,
        "url" => SourceKind::Url,
        "git" => SourceKind::Git,
        other => return Err(bad(format!("unknown source kind `{other}` (folder, zip, url, git)"))),
    })
}

/// A protocol source as the core keeps it (trimmed; empty optional fields dropped).
pub(crate) fn source_from(s: RendererSource) -> Result<Source, ProtoError> {
    let opt = |v: Option<String>| v.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let source = Source {
        kind: kind_of(s.kind.trim())?,
        location: s.location.trim().to_owned(),
        reference: opt(s.reference),
        sha256: opt(s.sha256).map(|h| h.to_ascii_lowercase()),
        subpath: s.subpath.trim().trim_matches('/').replace('\\', "/"),
    };
    if source.location.is_empty() {
        return Err(bad("the source's location is empty"));
    }
    if source.sha256.as_ref().is_some_and(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(bad("sha256 must be 64 hex digits"));
    }
    Ok(source)
}

pub(crate) fn source_to(s: &Source) -> RendererSource {
    RendererSource {
        kind: s.kind.as_str().to_owned(),
        location: s.location.clone(),
        reference: s.reference.clone(),
        sha256: s.sha256.clone(),
        subpath: s.subpath.clone(),
    }
}

/// An installed renderer (or one that cannot be used) as the protocol shows it.
pub(crate) fn renderer_info(
    r: Result<renderer::Renderer, (String, String)>,
    records: &std::collections::BTreeMap<String, renderer::Installed>,
    on: &[String],
    blocked: impl Fn(&str) -> Vec<String>,
) -> RendererInfo {
    let id = match &r {
        Ok(r) => r.id.clone(),
        Err((id, _)) => id.clone(),
    };
    let rec = records.get(&id);
    let mut info = RendererInfo {
        enabled: on.contains(&id),
        blocked: blocked(&id),
        source: rec.map(|r| source_to(&r.source)),
        installed_at: rec.map_or(0, |r| r.installed_at),
        updated_at: rec.map_or(0, |r| r.updated_at),
        id,
        ..Default::default()
    };
    match r {
        Ok(r) => {
            info.name = r.manifest.name;
            info.description = r.manifest.description;
            info.content = r.manifest.content.as_str().to_owned();
            info.events = r.manifest.events.as_str().to_owned();
            info.tools = r.manifest.tools;
            info.guide = r.guide;
        }
        Err((_, e)) => info.error = Some(e),
    }
    info
}

/// A scratch folder under the renderer store, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(paths: &meninx_core::Paths) -> Result<Self, ProtoError> {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = renderer::store_dir(paths).join(format!(".fetch-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| bad(format!("cannot make a scratch folder: {e}")))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a source fetched: the folder to look in and the name of its top.
struct Fetched {
    root: PathBuf,
    top_name: String,
    _scratch: Option<Scratch>,
}

/// The last part of `s` (a path or address) without `.zip` / `.git`.
fn last_name(s: &str) -> String {
    let s = s.trim_end_matches(['/', '\\']);
    let s = s.split(['?', '#']).next().unwrap_or(s);
    let last = s.rsplit(['/', '\\', ':']).next().unwrap_or(s);
    let lower = last.to_ascii_lowercase();
    let cut = [".zip", ".git"].iter().find(|e| lower.ends_with(*e)).map_or(0, |e| e.len());
    last[..last.len() - cut].to_owned()
}

/// Unpack zip `bytes` into `dst`: entries with unsafe names and links are skipped.
fn unzip(reader: impl Read + std::io::Seek, dst: &Path) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(reader).map_err(|e| format!("not a zip file: {e}"))?;
    if zip.len() > MAX_UNPACKED_FILES {
        return Err(format!("the zip has more than {MAX_UNPACKED_FILES} entries"));
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| format!("cannot read the zip: {e}"))?;
        let Some(rel) = f.enclosed_name() else { continue };
        if f.is_symlink() {
            continue;
        }
        let out = dst.join(rel);
        if f.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| format!("cannot write `{}`: {e}", out.display()))?;
        let left = MAX_UNPACKED.saturating_sub(total);
        let n = std::io::copy(&mut (&mut f).take(left + 1), &mut w).map_err(|e| format!("cannot unpack: {e}"))?;
        total += n;
        if total > MAX_UNPACKED {
            return Err("the zip unpacks to more than 128 MiB".into());
        }
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Download `url` (`https://` only, redirects too).
fn download(url: &str) -> Result<Vec<u8>, String> {
    if !url.to_ascii_lowercase().starts_with("https://") {
        return Err("the address must start with https://".into());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(FETCH_TIMEOUT))
        .build()
        .into();
    let mut res = agent
        .get(url)
        .header("User-Agent", "meninx-server")
        .call()
        .map_err(|e| format!("cannot download: {e}"))?;
    res.body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD)
        .read_to_vec()
        .map_err(|e| format!("cannot download: {e} (at most 64 MiB)"))
}

/// `git clone --depth 1` of `url` (branch or tag `reference`) into `dst`.
fn clone(url: &str, reference: Option<&str>, dst: &Path) -> Result<(), String> {
    if url.starts_with('-') || reference.is_some_and(|r| r.starts_with('-')) {
        return Err("the repository or branch cannot start with -".into());
    }
    let mut cmd = std::process::Command::new("git");
    cmd.args(["clone", "--depth", "1", "--single-branch", "--no-tags", "--quiet"]);
    if let Some(r) = reference {
        cmd.args(["--branch", r]);
    }
    cmd.arg("--").arg(url).arg(dst);
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| format!("cannot run git: {e}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = e.read_to_string(&mut err);
                }
                let err = err.trim();
                return Err(if err.is_empty() { format!("git clone failed ({status})") } else { format!("git clone failed: {err}") });
            }
            Ok(None) if started.elapsed() > FETCH_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("git clone took longer than 3 minutes".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("git clone failed: {e}")),
        }
    }
}

/// Fetch `source` (its `subpath` is not looked at here).
fn fetch(paths: &meninx_core::Paths, source: &Source) -> Result<Fetched, ProtoError> {
    let loc = source.location.as_str();
    match source.kind {
        SourceKind::Folder => {
            let p = Path::new(loc);
            if !p.is_absolute() || !p.is_dir() {
                return Err(bad(format!("`{loc}` is not a folder on the server")));
            }
            Ok(Fetched {
                root: p.to_path_buf(),
                top_name: last_name(loc),
                _scratch: None,
            })
        }
        SourceKind::Zip => {
            let p = Path::new(loc);
            if !p.is_absolute() || !p.is_file() {
                return Err(bad(format!("`{loc}` is not a file on the server")));
            }
            let scratch = Scratch::new(paths)?;
            let f = std::fs::File::open(p).map_err(|e| bad(format!("cannot read `{loc}`: {e}")))?;
            unzip(std::io::BufReader::new(f), &scratch.0).map_err(bad)?;
            Ok(Fetched {
                root: scratch.0.clone(),
                top_name: last_name(loc),
                _scratch: Some(scratch),
            })
        }
        SourceKind::Url => {
            let bytes = download(loc).map_err(bad)?;
            if let Some(want) = &source.sha256 {
                let got = sha256_hex(&bytes);
                if &got != want {
                    return Err(bad(format!("the file's sha256 is {got}, not the {want} given")));
                }
            }
            let scratch = Scratch::new(paths)?;
            unzip(std::io::Cursor::new(bytes), &scratch.0).map_err(bad)?;
            Ok(Fetched {
                root: scratch.0.clone(),
                top_name: last_name(loc),
                _scratch: Some(scratch),
            })
        }
        SourceKind::Git => {
            let scratch = Scratch::new(paths)?;
            let dst = scratch.0.join("repo");
            clone(loc, source.reference.as_deref(), &dst).map_err(bad)?;
            Ok(Fetched {
                root: dst,
                top_name: last_name(loc),
                _scratch: Some(scratch),
            })
        }
    }
}

fn candidate_info(c: &Candidate, installed: bool) -> RendererCandidate {
    let (name, description, error) = match &c.manifest {
        Ok(m) => (m.name.clone(), m.description.clone(), None),
        Err(e) => (String::new(), String::new(), Some(e.clone())),
    };
    let error = error.or_else(|| {
        (!renderer::valid_id(&c.id)).then(|| format!("`{}` cannot be a renderer name: rename its folder", c.id))
    });
    RendererCandidate {
        subpath: c.subpath.clone(),
        id: c.id.clone(),
        name,
        description,
        error,
        installed,
    }
}

impl UserCtx {
    /// `renderer.*` requests (blocking: downloads and clones).
    pub(crate) fn handle_renderers(&self, req: Request) -> Result<Response, ProtoError> {
        match req {
            Request::RendererInstall { source, replace } => {
                let source = source_from(source)?;
                self.renderer_install(source, None, replace).map(Response::RendererInstall)
            }
            Request::RendererUpdate { id, source } => {
                let source = match source {
                    Some(s) => source_from(s)?,
                    None => {
                        renderer::installed(&self.paths)
                            .remove(&id)
                            .ok_or_else(|| bad(format!("no record of where renderer `{id}` came from: pick where to fetch it from")))?
                            .source
                    }
                };
                self.renderer_install(source, Some(&id), true).map(Response::RendererInstall)
            }
            Request::RendererRemove { id } => {
                renderer::uninstall(&self.paths, &id).map_err(bad)?;
                let changed = self.configs.lock().unwrap().renderer_forget(&id).map_err(|e| bad(e.to_string()))?;
                self.audit("renderer.remove", &id);
                for slug in &changed {
                    self.configuration_changed(slug);
                }
                self.notify(meninx_proto::Notify::ConfigurationsChanged);
                Ok(Response::Unit)
            }
            Request::RendererEnable { configuration, id, enabled } => {
                if enabled {
                    renderer::load(&renderer::store_dir(&self.paths), &id).map_err(bad)?;
                }
                {
                    let mut store = self.configs.lock().unwrap();
                    store.renderer_set_enabled(&configuration, &id, enabled).map_err(|e| bad(e.to_string()))?;
                }
                self.audit("renderer.enable", &format!("{configuration}/{id} {}", if enabled { "on" } else { "off" }));
                self.configuration_changed(&configuration);
                let c = {
                    let store = self.configs.lock().unwrap();
                    self.configuration_of(&store, &configuration)?
                };
                Ok(Response::Configuration(self.with_bot_session(c)))
            }
            _ => unreachable!("handle_renderers gets renderer.* only"),
        }
    }

    /// Fetch `source` and install the renderer it names (`source.subpath`), or the only one
    /// it has; `as_id`: install under this id (an update) instead of the folder's name.
    fn renderer_install(
        &self,
        source: Source,
        as_id: Option<&str>,
        replace: bool,
    ) -> Result<RendererInstallResult, ProtoError> {
        let fetched = fetch(&self.paths, &source)?;
        let found = renderer::candidates(&fetched.root, &fetched.top_name);
        let records = renderer::installed(&self.paths);
        let store = renderer::store_dir(&self.paths);
        let is_installed = |id: &str| store.join(id).join(renderer::MANIFEST).is_file() || records.contains_key(id);
        let chosen = if !source.subpath.is_empty() {
            found
                .iter()
                .find(|c| c.subpath == source.subpath)
                .ok_or_else(|| bad(format!("no renderer.json in `{}` of what was fetched", if source.subpath.is_empty() { "/" } else { &source.subpath })))?
        } else {
            match found.as_slice() {
                [] => return Err(bad("no renderer.json was found in what was fetched")),
                [one] => one,
                // An update without a subpath: the one with the renderer's id, if found.
                many if let Some(c) = as_id.and_then(|id| many.iter().find(|c| c.id == id)) => c,
                many => {
                    return Ok(RendererInstallResult {
                        installed: None,
                        choose: many.iter().map(|c| candidate_info(c, is_installed(&c.id))).collect(),
                    });
                }
            }
        };
        let id = as_id.unwrap_or(&chosen.id).to_owned();
        if let Err(e) = &chosen.manifest {
            return Err(bad(format!("{}: {e}", if chosen.subpath.is_empty() { "/" } else { &chosen.subpath })));
        }
        if !replace && is_installed(&id) {
            return Ok(RendererInstallResult {
                installed: None,
                choose: vec![candidate_info(chosen, true)],
            });
        }
        let dir = if chosen.subpath.is_empty() { fetched.root.clone() } else { fetched.root.join(&chosen.subpath) };
        let source = Source {
            subpath: chosen.subpath.clone(),
            ..source
        };
        let r = renderer::install(&self.paths, &dir, &id, source.clone(), replace).map_err(|e| match e {
            InstallError::Exists(id) => bad(format!("a renderer `{id}` is already installed")),
            InstallError::Invalid(e) => bad(e),
        })?;
        self.audit(
            "renderer.install",
            &format!("{id} {} {}{}", source.kind.as_str(), source.location, if source.subpath.is_empty() { String::new() } else { format!(" {}", source.subpath) }),
        );
        // Profiles that have it on (an update) get the new files.
        let users: Vec<String> = self
            .configs
            .lock()
            .unwrap()
            .list()
            .iter()
            .filter(|c| c.renderers.contains(&id))
            .map(|c| c.slug.clone())
            .collect();
        for slug in &users {
            self.configuration_changed(slug);
        }
        self.notify(meninx_proto::Notify::ConfigurationsChanged);
        Ok(RendererInstallResult {
            installed: Some(renderer_info(Ok(r), &renderer::installed(&self.paths), &[], |_| Vec::new())),
            choose: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(last_name("https://github.com/a/renderers.git"), "renderers");
        assert_eq!(last_name("git@github.com:a/b.git"), "b");
        assert_eq!(last_name("C:\\x\\A2UI.zip"), "A2UI");
        assert_eq!(last_name("https://h/x/r.zip?dl=1"), "r");
        assert_eq!(last_name("/srv/react/"), "react");
    }

    #[test]
    fn unzip_skips_unsafe_entries() {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            w.start_file("r/renderer.json", o).unwrap();
            w.write_all(br#"{"name": "R"}"#).unwrap();
            w.start_file("../evil.txt", o).unwrap();
            w.write_all(b"x").unwrap();
            w.finish().unwrap();
        }
        let t = std::env::temp_dir().join(format!("mx-unzip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(&t).unwrap();
        unzip(std::io::Cursor::new(buf.into_inner()), &t.join("out")).unwrap();
        assert!(t.join("out/r/renderer.json").is_file());
        assert!(!t.join("evil.txt").exists());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn sources() {
        let s = source_from(RendererSource {
            kind: "git".into(),
            location: " https://x/r.git ".into(),
            reference: Some(" ".into()),
            sha256: None,
            subpath: "/a\\b/".into(),
        })
        .unwrap();
        assert_eq!((s.kind, s.location.as_str(), s.reference.as_deref(), s.subpath.as_str()), (SourceKind::Git, "https://x/r.git", None, "a/b"));
        assert!(source_from(RendererSource { kind: "auto".into(), location: "x".into(), ..Default::default() }).is_err());
        assert!(source_from(RendererSource { kind: "url".into(), location: "https://x".into(), sha256: Some("12".into()), ..Default::default() }).is_err());
        assert_eq!(source_to(&s).kind, "git");
    }
}
