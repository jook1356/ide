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
