//! Ways to reach a remote server (`docs/connections.md`), like agent providers: SSH (built
//! in, `meninx_client::Ssh`) and command templates (`meninx_client::Exec`): Tailscale SSH, WSL,
//! Docker built in, more in `<data>/connections/*.toml`. Every one runs a shell command line on
//! the host, so the server and its install (`remote_install`) work over all of them.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use meninx_client::{Exec, Remote, Ssh};
use serde::Deserialize;

use crate::i18n::tr;
use crate::ui_state::ServerPref;

/// The SSH connection's id (`ServerPref::Ssh`).
pub const SSH: &str = "ssh";

/// A way to reach a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub id: String,
    /// Shown in the dialog (a product name; a file's as written).
    pub name: String,
    /// The command template (`meninx_client::Exec::run`); empty for SSH.
    pub run: Vec<String>,
    /// The target's label and hint in the dialog (`None`: the built-in's translated ones).
    pub host_label: Option<String>,
    pub host_hint: Option<String>,
    /// From `<data>/connections/<file>` (else built in).
    pub file: Option<PathBuf>,
}

impl Connection {
    /// The target field's label.
    pub fn host_label(&self) -> String {
        if let Some(l) = &self.host_label {
            return l.clone();
        }
        match self.id.as_str() {
            SSH => tr::server_host_label(),
            "tailscale" => tr::conn_tailscale_label(),
            "wsl" => tr::conn_wsl_label(),
            "docker" => tr::conn_docker_label(),
            _ => tr::conn_target_label(),
        }
    }

    /// The target field's hint.
    pub fn host_hint(&self) -> String {
        if let Some(h) = &self.host_hint {
            return h.clone();
        }
        match self.id.as_str() {
            SSH => tr::server_host_hint(),
            "tailscale" => tr::conn_tailscale_hint(),
            "wsl" => tr::conn_wsl_hint(),
            "docker" => tr::conn_docker_hint(),
            _ => String::new(),
        }
    }
}

fn builtin(id: &str, name: &str, run: &[&str]) -> Connection {
    Connection {
        id: id.into(),
        name: name.into(),
        run: run.iter().map(|s| (*s).to_owned()).collect(),
        host_label: None,
        host_hint: None,
        file: None,
    }
}

/// The built-in connections, SSH first.
fn builtins() -> Vec<Connection> {
    let mut v = vec![
        builtin(SSH, "SSH", &[]),
        builtin("tailscale", "Tailscale SSH", &["tailscale", "ssh", "{host}", "{command}"]),
    ];
    if cfg!(windows) {
        v.push(builtin("wsl", "WSL", &["wsl.exe", "-d", "{host}", "--exec", "sh", "-c", "{command}"]));
    }
    v.push(builtin("docker", "Docker", &["docker", "exec", "-i", "{host}", "sh", "-c", "{command}"]));
    v
}

/// A connection file (`<data>/connections/<id>.toml`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    id: Option<String>,
    name: String,
    run: Vec<String>,
    host_label: Option<String>,
    host_hint: Option<String>,
}

/// Parse one connection file (`stem`: its file name without `.toml`, the default id).
fn parse(stem: &str, text: &str) -> Result<Connection, String> {
    let f: File = toml::from_str(text).map_err(|e| e.to_string())?;
    let id = f.id.unwrap_or_else(|| stem.to_owned());
    let ok_id = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !ok_id || id == SSH || id == "local" {
        return Err(format!("id {id:?}: lowercase letters, digits, - and _; not ssh or local"));
    }
    if f.run.first().is_none_or(|p| p.trim().is_empty()) {
        return Err("run: the program and its arguments".into());
    }
    if !f.run.iter().any(|a| a.contains("{command}")) {
        return Err("run: {command} must be in one of the arguments".into());
    }
    Ok(Connection {
        id,
        name: f.name,
        run: f.run,
        host_label: f.host_label.filter(|s| !s.trim().is_empty()),
        host_hint: f.host_hint.filter(|s| !s.trim().is_empty()),
        file: None,
    })
}

struct Registry {
    dir: Option<PathBuf>,
    list: Vec<Connection>,
    /// Files that could not be read: (file name, why).
    errors: Vec<(String, String)>,
}

static REGISTRY: RwLock<Registry> = RwLock::new(Registry {
    dir: None,
    list: Vec::new(),
    errors: Vec::new(),
});

/// Read the connections of `data_dir` (at start; [`reload`] again when the dialog opens).
pub fn init(data_dir: &Path) {
    REGISTRY.write().unwrap().dir = Some(data_dir.join("connections"));
    reload();
}

/// Read the built-ins and `<data>/connections/*.toml` again (a file replaces a built-in with
/// its id, except SSH).
pub fn reload() {
    let mut reg = REGISTRY.write().unwrap();
    let mut list = builtins();
    let mut errors = Vec::new();
    let mut files: Vec<PathBuf> = reg
        .dir
        .as_ref()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    files.sort();
    for path in files {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| parse(&stem, &t));
        match parsed {
            Ok(mut c) => {
                c.file = Some(path);
                match list.iter_mut().find(|x| x.id == c.id) {
                    Some(x) => *x = c,
                    None => list.push(c),
                }
            }
            Err(e) => {
                tracing::warn!("connection {name}: {e}");
                errors.push((name, e));
            }
        }
    }
    reg.list = list;
    reg.errors = errors;
}

/// Every connection, SSH first.
pub fn all() -> Vec<Connection> {
    let reg = REGISTRY.read().unwrap();
    if reg.list.is_empty() {
        return builtins();
    }
    reg.list.clone()
}

/// Connection files that could not be read: (file name, why).
pub fn errors() -> Vec<(String, String)> {
    REGISTRY.read().unwrap().errors.clone()
}

pub fn find(id: &str) -> Option<Connection> {
    all().into_iter().find(|c| c.id == id)
}

/// The `ssh` of a server entry (`command`: [`server_command`]).
/// `MENINX_SSH_CONFIG=<file>` adds `-F <file>` (tests: a scratch ssh config).
pub fn ssh(host: &str, command: &str, windows: bool) -> Ssh {
    let mut s = Ssh::new(host);
    if let Some(c) = server_command(command, windows) {
        s.server_command = c;
    }
    if let Some(f) = std::env::var_os("MENINX_SSH_CONFIG").filter(|v| !v.is_empty()) {
        s.extra_args = vec!["-F".into(), f.to_string_lossy().into_owned()];
    }
    s
}

/// The server command of an entry, `None` = the transport's default (`DEFAULT_REMOTE_COMMAND`,
/// for `sh`). Empty runs the host's newest server (`server-path`, `docs/remote-install.md`):
/// on a Windows host through `cmd.exe` (`WINDOWS_SERVER_COMMAND`). A Windows command Meninx
/// used to save counts as empty on a Windows host.
pub fn server_command(command: &str, windows: bool) -> Option<String> {
    use meninx_client::remote_install as ri;
    let command = command.trim();
    if command.is_empty() || ri::is_windows_command(command) {
        return (windows || !command.is_empty()).then(|| ri::WINDOWS_SERVER_COMMAND.to_owned());
    }
    Some(command.to_owned())
}

/// How to reach the server of `pref` (`Err`: an unknown connection; not for Local).
pub fn remote_for(pref: &ServerPref) -> Result<Remote, String> {
    match pref {
        ServerPref::Local => Err("local".into()),
        ServerPref::Ssh { host, command, windows } => Ok(Remote::Ssh(ssh(host, command, *windows))),
        ServerPref::Exec { via, host, command, windows } => {
            let c = find(via).filter(|c| !c.run.is_empty()).ok_or_else(|| tr::err_connection_unknown(via))?;
            let mut e = Exec::new(c.id, c.run, host.as_str());
            if let Some(c) = server_command(command, *windows) {
                e.server_command = c;
            }
            Ok(Remote::Exec(e))
        }
    }
}

/// `ssh me@host`, `wsl Ubuntu`, ... for the lists.
pub fn describe(pref: &ServerPref) -> String {
    match pref {
        ServerPref::Local => tr::conn_local(),
        ServerPref::Ssh { host, .. } => format!("ssh {host}"),
        ServerPref::Exec { via, host, .. } => format!("{via} {host}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_commands() {
        use meninx_client::remote_install as ri;
        // Empty: the transport's (`sh`) default, or `cmd.exe`'s on a Windows host.
        assert_eq!(server_command("", false), None);
        assert_eq!(server_command(" ", true).as_deref(), Some(ri::WINDOWS_SERVER_COMMAND));
        // A Windows command saved before: the current one, whatever the flag says.
        assert_eq!(server_command(ri::WINDOWS_SERVER_COMMAND_V1, false).as_deref(), Some(ri::WINDOWS_SERVER_COMMAND));
        // The user's own command runs as it is.
        assert_eq!(server_command(" /opt/m --stdio ", true).as_deref(), Some("/opt/m --stdio"));
    }

    #[test]
    fn files() {
        let c = parse(
            "kube",
            r#"name = "Kubernetes"
               run = ["kubectl", "exec", "-i", "{host}", "--", "sh", "-c", "{command}"]
               host_label = "Pod""#,
        )
        .unwrap();
        assert_eq!((c.id.as_str(), c.name.as_str()), ("kube", "Kubernetes"));
        assert_eq!(c.host_label(), "Pod");
        assert_eq!(c.host_hint(), "");
        assert!(parse("x", r#"name = "X"
                               run = ["prog", "{host}"]"#).is_err());
        assert!(parse("ssh", r#"name = "X"
                                 run = ["p", "{command}"]"#).is_err());
        assert!(parse("Bad Id", r#"name = "X"
                                    run = ["p", "{command}"]"#).is_err());
        assert!(parse("x", r#"name = "X"
                               run = []"#).is_err());
        assert!(parse("x", r#"name = "X"
                               run = ["p", "{command}"]
                               shell = "bash""#).is_err());
        assert_eq!(builtins()[0].id, SSH);
        assert!(builtins().iter().skip(1).all(|c| c.run.iter().any(|a| a.contains("{command}"))));
    }
}
