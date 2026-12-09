//! Suggesting a prefix (`docs/via.md` "Detection"): the running docker / podman containers of a
//! host with their mounts (host folder -> container folder), and which container folder a host
//! path is. The only place that knows container runtimes; the file operations take any prefix.

use serde::Serialize;

/// Runtimes asked, in order.
pub const RUNTIMES: [&str; 2] = ["docker", "podman"];

/// The host shell script (`sh`): `P` is the path to map (may be empty). Lines, tab-separated:
/// `PATH <resolved> <uid:gid>`, `RT <runtime> ok|missing|error [<message>]`,
/// `C <runtime> <name> <image> <user> <mounts json>`. Nothing secret is asked (no `Env`).
pub fn script(path: Option<&str>) -> String {
    let p = crate::remote::sh_quote(path.unwrap_or(""));
    format!(
        "P={p}\n\
         if [ -n \"$P\" ]; then\n\
         \x20 r=$(readlink -f -- \"$P\" 2>/dev/null); [ -n \"$r\" ] || r=$P\n\
         \x20 o=$(stat -c '%u:%g' -- \"$r\" 2>/dev/null)\n\
         \x20 printf 'PATH\\t%s\\t%s\\n' \"$r\" \"$o\"\n\
         fi\n\
         for rt in {rts}; do\n\
         \x20 if ! command -v \"$rt\" >/dev/null 2>&1; then printf 'RT\\t%s\\tmissing\\n' \"$rt\"; continue; fi\n\
         \x20 if ! names=$(\"$rt\" ps --format '{{{{.Names}}}}' 2>&1); then\n\
         \x20   printf 'RT\\t%s\\terror\\t%s\\n' \"$rt\" \"$(printf '%s' \"$names\" | head -n 3 | tr '\\n\\t' '  ')\"; continue\n\
         \x20 fi\n\
         \x20 printf 'RT\\t%s\\tok\\n' \"$rt\"\n\
         \x20 [ -n \"$names\" ] || continue\n\
         \x20 \"$rt\" inspect --format '{{{{.Name}}}}\t{{{{.Config.Image}}}}\t{{{{.Config.User}}}}\t{{{{json .Mounts}}}}' $names 2>/dev/null |\n\
         \x20 while IFS= read -r l; do printf 'C\\t%s\\t%s\\n' \"$rt\" \"$l\"; done\n\
         done\n",
        rts = RUNTIMES.join(" "),
    )
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Runtime {
    pub name: String,
    /// `ok`, `missing` (not installed) or `error` (e.g. no permission on its socket).
    pub state: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
}

#[derive(Debug, Serialize, PartialEq, Eq, Clone)]
pub struct Mount {
    pub source: String,
    pub destination: String,
    pub rw: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Container {
    pub runtime: String,
    pub name: String,
    pub image: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
    pub mounts: Vec<Mount>,
}

/// A host path found inside a container.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Match {
    pub runtime: String,
    pub container: String,
    pub container_path: String,
    pub rw: bool,
    /// The suggested `via`.
    pub via: String,
}

#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct Detection {
    pub runtimes: Vec<Runtime>,
    pub containers: Vec<Container>,
    /// The path asked about, resolved on the host (links followed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Its owner `uid:gid` on the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub matches: Vec<Match>,
    /// Why nothing was found, when nothing was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawMount {
    #[serde(default)]
    source: String,
    #[serde(default)]
    destination: String,
    #[serde(default, rename = "RW")]
    rw: bool,
}

/// The script's output, mapped.
pub fn parse(out: &str) -> Detection {
    let mut d = Detection::default();
    for line in out.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f.first().copied() {
            Some("PATH") if f.len() >= 2 => {
                d.path = Some(f[1].to_owned()).filter(|p| !p.is_empty());
                d.owner = f
                    .get(2)
                    .map(|o| o.trim().to_owned())
                    .filter(|o| !o.is_empty());
            }
            Some("RT") if f.len() >= 3 => d.runtimes.push(Runtime {
                name: f[1].to_owned(),
                state: f[2].to_owned(),
                message: f.get(3).map(|m| m.trim().to_owned()).unwrap_or_default(),
            }),
            Some("C") if f.len() >= 6 => {
                let mounts: Vec<RawMount> =
                    serde_json::from_str(f[5..].join("\t").trim()).unwrap_or_default();
                d.containers.push(Container {
                    runtime: f[1].to_owned(),
                    name: f[2].trim_start_matches('/').to_owned(),
                    image: f[3].to_owned(),
                    user: f[4].to_owned(),
                    mounts: mounts
                        .into_iter()
                        .filter(|m| !m.source.is_empty() && !m.destination.is_empty())
                        .map(|m| Mount {
                            source: m.source,
                            destination: m.destination,
                            rw: m.rw,
                        })
                        .collect(),
                });
            }
            _ => {}
        }
    }
    if let Some(p) = d.path.clone() {
        d.matches = matches(&d.containers, &p, d.owner.as_deref());
    }
    d.reason = reason(&d);
    d
}

/// Where host path `p` is in each container that mounts it (the deepest mount of each).
pub fn matches(containers: &[Container], p: &str, owner: Option<&str>) -> Vec<Match> {
    let p = p.trim_end_matches('/');
    let mut out = Vec::new();
    for c in containers {
        let best = c
            .mounts
            .iter()
            .filter_map(|m| {
                let src = m.source.trim_end_matches('/');
                let rest = if p == src {
                    ""
                } else {
                    p.strip_prefix(src).filter(|r| r.starts_with('/'))?
                };
                Some((src.len(), m, rest))
            })
            .max_by_key(|(n, _, _)| *n);
        if let Some((_, m, rest)) = best {
            let dest = m.destination.trim_end_matches('/');
            let container_path = if dest.is_empty() && rest.is_empty() {
                "/".to_owned()
            } else {
                format!("{dest}{rest}")
            };
            out.push(Match {
                runtime: c.runtime.clone(),
                container: c.name.clone(),
                container_path,
                rw: m.rw,
                via: suggest_via(
                    &c.runtime,
                    &c.name,
                    owner.or(Some(c.user.as_str()).filter(|u| !u.is_empty())),
                ),
            });
        }
    }
    out
}

/// `<runtime> exec -i [-u <user>] <container>`: as the path's owner on the host (numeric
/// `uid:gid`, which needs no account in the container), else the container's own user.
pub fn suggest_via(runtime: &str, container: &str, user: Option<&str>) -> String {
    let words: Vec<String> = match user {
        Some(u) => vec![
            runtime.into(),
            "exec".into(),
            "-i".into(),
            "-u".into(),
            u.into(),
            container.into(),
        ],
        None => vec![runtime.into(), "exec".into(), "-i".into(), container.into()],
    };
    crate::via::command_line(&words)
}

fn reason(d: &Detection) -> Option<String> {
    if !d.runtimes.iter().any(|r| r.state == "ok") {
        let parts: Vec<String> = d
            .runtimes
            .iter()
            .map(|r| match r.state.as_str() {
                "missing" => format!("{} is not installed", r.name),
                _ if r.message.is_empty() => format!("{} cannot be used", r.name),
                _ => format!("{} cannot be used: {}", r.name, r.message),
            })
            .collect();
        return Some(if parts.is_empty() {
            "no container runtime answered".to_owned()
        } else {
            parts.join("; ")
        });
    }
    if d.containers.is_empty() {
        return Some("no running containers".to_owned());
    }
    if let Some(p) = &d.path
        && d.matches.is_empty()
    {
        return Some(format!("no running container mounts {p}"));
    }
    None
}

/// How a target's user is shown: `name (uid)` when `id -un` behind the prefix named the prefix's
/// numeric user, else the prefix's user as written, else the name alone.
pub fn user_label(prefix_user: Option<&str>, name: &str) -> String {
    let name = name.trim();
    let uid = prefix_user.map(|u| u.split(':').next().unwrap_or(u));
    match (uid, name.is_empty()) {
        (Some(uid), false) if uid != name && uid.bytes().all(|b| b.is_ascii_digit()) => format!("{name} ({uid})"),
        (Some(_), _) => prefix_user.unwrap_or_default().to_owned(),
        (None, _) => name.to_owned(),
    }
}

/// What the app's dialogs show (`via.detect`): every container as something to enter, the ones
/// holding the asked path first with where it is inside them.
pub fn to_proto(d: &Detection) -> meninx_proto::ViaDetection {
    let mut targets: Vec<meninx_proto::ViaTarget> = d
        .containers
        .iter()
        .map(|c| {
            let m = d.matches.iter().find(|m| m.runtime == c.runtime && m.container == c.name);
            meninx_proto::ViaTarget {
                runtime: c.runtime.clone(),
                name: c.name.clone(),
                image: c.image.clone(),
                via: match m {
                    Some(m) => m.via.clone(),
                    None => suggest_via(&c.runtime, &c.name, None),
                },
                path: m.map(|m| m.container_path.clone()),
                rw: m.is_some_and(|m| m.rw),
                user: String::new(),
            }
        })
        .collect();
    targets.sort_by_key(|t| t.path.is_none());
    meninx_proto::ViaDetection {
        runtimes: d
            .runtimes
            .iter()
            .map(|r| meninx_proto::ViaRuntime {
                name: r.name.clone(),
                state: r.state.clone(),
                message: r.message.clone(),
            })
            .collect(),
        targets,
        path: d.path.clone(),
        owner: d.owner.clone(),
    }
}

/// How long one local probe (`docker ps`, `wsl -l`) may take.
const LOCAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

fn run_local(argv: &[&str]) -> std::io::Result<super::RunOutput> {
    let mut cmd = std::process::Command::new(argv[0]);
    cmd.args(&argv[1..]);
    super::process::run(cmd, None, LOCAL_TIMEOUT, 4 * 1024 * 1024)
}

/// The forms a path of this machine can have as a mount source: itself, and on Windows the
/// ways Docker Desktop names a drive path (`C:\data` -> `/run/desktop/mnt/host/c/data`,
/// `/host_mnt/c/data`, `/c/data`).
pub fn local_sources(path: &str) -> Vec<String> {
    let p = path.trim();
    let mut out = vec![p.replace('\\', "/").trim_end_matches('/').to_owned()];
    let b = p.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        let drive = (b[0] as char).to_ascii_lowercase();
        let rest = p[2..].replace('\\', "/");
        let rest = rest.trim_end_matches('/');
        for head in ["/run/desktop/mnt/host", "/host_mnt", ""] {
            out.push(format!("{head}/{drive}{rest}"));
        }
    }
    out
}

/// A drive path of this machine inside a WSL distribution (`C:\data` -> `/mnt/c/data`).
pub fn wsl_path(path: &str) -> Option<String> {
    let p = path.trim();
    let b = p.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        let rest = p[2..].replace('\\', "/");
        return Some(format!("/mnt/{}{}", (b[0] as char).to_ascii_lowercase(), rest.trim_end_matches('/')));
    }
    None
}

/// `wsl -l -q`'s output (UTF-16LE on Windows): the distribution names.
pub fn parse_wsl_list(bytes: &[u8]) -> Vec<String> {
    let text = if bytes.len() >= 2 && bytes.iter().skip(1).step_by(2).take(8).all(|b| *b == 0) {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}').to_owned())
        .filter(|l| !l.is_empty() && !l.chars().any(char::is_control))
        // Docker Desktop's own distributions are not for the user's files.
        .filter(|l| !l.starts_with("docker-desktop"))
        .collect()
}

/// Detection where the Meninx server runs: docker / podman started directly (no shell), and on
/// Windows the WSL distributions. `path`: a path of this machine to find in them.
pub fn local(path: Option<&str>) -> meninx_proto::ViaDetection {
    let path = path.map(str::trim).filter(|p| !p.is_empty());
    let mut d = Detection::default();
    for rt in RUNTIMES {
        let names = match run_local(&[rt, "ps", "--format", "{{.Names}}"]) {
            Err(_) => {
                d.runtimes.push(Runtime { name: rt.into(), state: "missing".into(), message: String::new() });
                continue;
            }
            Ok(o) if o.code != Some(0) => {
                let msg: Vec<&str> = o.stderr.lines().map(str::trim).filter(|l| !l.is_empty()).take(3).collect();
                d.runtimes.push(Runtime { name: rt.into(), state: "error".into(), message: msg.join(" ") });
                continue;
            }
            Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned(),
        };
        d.runtimes.push(Runtime { name: rt.into(), state: "ok".into(), message: String::new() });
        let names: Vec<&str> = names.lines().map(str::trim).filter(|n| !n.is_empty()).collect();
        if names.is_empty() {
            continue;
        }
        let mut argv = vec![rt, "inspect", "--format", "{{.Name}}\t{{.Config.Image}}\t{{.Config.User}}\t{{json .Mounts}}"];
        argv.extend(names.iter().copied());
        if let Ok(o) = run_local(&argv) {
            let lines: String = String::from_utf8_lossy(&o.stdout).lines().map(|l| format!("C\t{rt}\t{l}\n")).collect();
            d.containers.extend(parse(&lines).containers);
        }
    }
    if let Some(p) = path {
        d.path = Some(p.to_owned());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            if let Ok(c) = std::fs::canonicalize(p) {
                d.path = Some(c.display().to_string());
            }
            d.owner = std::fs::metadata(p).ok().map(|m| format!("{}:{}", m.uid(), m.gid()));
        }
        let asked = d.path.clone().unwrap_or_default();
        for src in local_sources(&asked) {
            d.matches = matches(&d.containers, &src, d.owner.as_deref());
            if !d.matches.is_empty() {
                break;
            }
        }
    }
    let mut out = to_proto(&d);
    if cfg!(windows) {
        match run_local(&["wsl", "-l", "-q"]) {
            Err(_) => out.runtimes.push(meninx_proto::ViaRuntime { name: "wsl".into(), state: "missing".into(), message: String::new() }),
            Ok(o) if o.code != Some(0) => out.runtimes.push(meninx_proto::ViaRuntime {
                name: "wsl".into(),
                state: "error".into(),
                message: String::new(),
            }),
            Ok(o) => {
                out.runtimes.push(meninx_proto::ViaRuntime { name: "wsl".into(), state: "ok".into(), message: String::new() });
                let inside = path.and_then(wsl_path);
                for name in parse_wsl_list(&o.stdout) {
                    out.targets.push(meninx_proto::ViaTarget {
                        runtime: "wsl".into(),
                        via: crate::via::command_line(&["wsl".into(), "-d".into(), name.clone(), "-e".into()]),
                        name,
                        image: String::new(),
                        path: inside.clone(),
                        rw: inside.is_some(),
                        user: String::new(),
                    });
                }
            }
        }
    }
    out
}
