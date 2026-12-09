//! Files through a command prefix (`docs/via.md`): a *runner* (where processes start: this
//! machine, or an SSH host) and a *prefix* (`via`, the command every process goes through:
//! `docker exec -i -u hermes box`, `podman exec -i …`, `kubectl exec -i -n ns pod --`,
//! `sudo -n -u hermes`, `wsl -e`). Behind the prefix a POSIX `sh` and its basic tools (`ls`-free:
//! test, `wc`, `stat` / `date`, `cat`, `cp`, `mv`, `rm`, `mkdir`, `sha256sum` or `cksum`) do the
//! work, so GNU, busybox and the like all serve; file contents travel on stdin / stdout, never on
//! a command line. The code here does not know what a prefix is: docker and podman are known only
//! to the detection helper (`detect`). Permissions are the prefix's user's own: nothing here
//! changes a file's mode or owner (a replaced file keeps its mode through `cp -p`).

pub mod detect;
pub mod fs;
pub mod process;

use std::process::Command;
use std::time::Duration;

use meninx_proto::{EntryKind, FsEntry, FsStat, ProtoError};

use crate::remote::{Remote, sh_quote};
pub use process::RunOutput;

/// The first line every script prints (file operations: on stdout; `exec`: on stderr), so a
/// shell that never ran is told apart from a failed operation.
pub const MARKER: &str = "MENINX-VIA 1";
/// `$0` of the scripts.
const ARG0: &str = "meninx-via";
/// Longest prefix accepted.
const MAX_PREFIX: usize = 1024;
/// How long a file operation may take.
const OP_TIMEOUT: Duration = Duration::from_secs(120);
/// Most bytes of a listing.
const MAX_LISTING: usize = 32 * 1024 * 1024;

/// A command prefix, split into its words (POSIX quoting: `'…'`, `"…"`, `\`). No shell
/// operators, substitutions or control characters: the words are passed as they are (locally as
/// a process's arguments, over SSH each quoted again), so what the user approves is what runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix {
    words: Vec<String>,
}

fn invalid_prefix(prefix: &str, why: &str) -> ProtoError {
    ProtoError::new("via-invalid")
        .arg("via", prefix)
        .arg("detail", why)
}

impl Prefix {
    pub fn parse(text: &str) -> Result<Prefix, ProtoError> {
        let t = text.trim();
        if t.is_empty() {
            return Err(invalid_prefix(t, "empty"));
        }
        if t.len() > MAX_PREFIX {
            return Err(invalid_prefix(t, "too long"));
        }
        if t.chars().any(|c| c.is_control() && c != '\t') {
            return Err(invalid_prefix(t, "control characters"));
        }
        let mut words = Vec::new();
        let mut cur = String::new();
        let mut in_word = false;
        let mut chars = t.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                ' ' | '\t' => {
                    if in_word {
                        words.push(std::mem::take(&mut cur));
                        in_word = false;
                    }
                }
                '\'' => {
                    in_word = true;
                    loop {
                        match chars.next() {
                            Some('\'') => break,
                            Some(c) => cur.push(c),
                            None => return Err(invalid_prefix(t, "unclosed quote")),
                        }
                    }
                }
                '"' => {
                    in_word = true;
                    loop {
                        match chars.next() {
                            Some('"') => break,
                            Some('\\') => match chars.next() {
                                Some(c @ ('"' | '\\' | '$' | '`')) => cur.push(c),
                                Some(c) => {
                                    cur.push('\\');
                                    cur.push(c);
                                }
                                None => return Err(invalid_prefix(t, "unclosed quote")),
                            },
                            Some('$' | '`') => {
                                return Err(invalid_prefix(
                                    t,
                                    "no `$` or backquotes: write the value itself",
                                ));
                            }
                            Some(c) => cur.push(c),
                            None => return Err(invalid_prefix(t, "unclosed quote")),
                        }
                    }
                }
                '\\' => {
                    in_word = true;
                    match chars.next() {
                        Some(c) => cur.push(c),
                        None => return Err(invalid_prefix(t, "a trailing backslash")),
                    }
                }
                ';' | '&' | '|' | '<' | '>' | '(' | ')' | '`' | '$' => {
                    return Err(invalid_prefix(
                        t,
                        "only a command and its arguments: no `;`, `&`, `|`, redirections, `$` or backquotes (quote them if they are part of an argument)",
                    ));
                }
                c => {
                    in_word = true;
                    cur.push(c);
                }
            }
        }
        if in_word {
            words.push(cur);
        }
        match words.first() {
            None => Err(invalid_prefix(t, "empty")),
            Some(w) if w.is_empty() || w.starts_with('-') => {
                Err(invalid_prefix(t, "it must start with a command"))
            }
            Some(_) => Ok(Prefix { words }),
        }
    }

    pub fn words(&self) -> &[String] {
        &self.words
    }

    /// The prefix as one line (each word quoted only when it needs it).
    pub fn text(&self) -> String {
        self.words
            .iter()
            .map(|w| quote_if_needed(w))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn quote_if_needed(w: &str) -> String {
    let plain = !w.is_empty()
        && w.chars().all(|c| {
            c.is_alphanumeric()
                || matches!(c, '-' | '_' | '.' | '/' | ':' | '=' | '@' | ',' | '+' | '%')
        });
    if plain { w.to_owned() } else { sh_quote(w) }
}

/// Where the processes start.
#[derive(Clone, Copy)]
pub enum Runner<'a> {
    /// This machine (the Meninx server's own): the prefix's first word is the program
    /// (`wsl`, `docker`, …), started directly, no shell in between.
    Local,
    /// An SSH host, through the daemon's connections there (`Remote::run_line`: the user's
    /// `~/.ssh/config`, keys and the askpass answers); the login shell gets the quoted words.
    Ssh { remote: &'a Remote, host: &'a str },
}

impl Runner<'_> {
    /// Where, in words (audit, approvals): `this PC` or the host.
    pub fn label(&self) -> String {
        match self {
            Runner::Local => "this PC".to_owned(),
            Runner::Ssh { host, .. } => (*host).to_owned(),
        }
    }

    /// Run `argv` (a program and its arguments).
    pub fn run(
        &self,
        argv: &[String],
        stdin: Option<Vec<u8>>,
        timeout: Duration,
        max_out: usize,
    ) -> Result<RunOutput, ProtoError> {
        match self {
            Runner::Local => {
                let mut cmd = Command::new(&argv[0]);
                cmd.args(&argv[1..]);
                process::run(cmd, stdin, timeout, max_out).map_err(|e| {
                    ProtoError::new("via-failed")
                        .arg("via", argv[0].as_str())
                        .arg("detail", e.to_string())
                })
            }
            Runner::Ssh { remote, host } => {
                remote.run_line(host, &command_line(argv), stdin, timeout, max_out)
            }
        }
    }
}

/// `argv` as one POSIX shell command line.
pub fn command_line(argv: &[String]) -> String {
    argv.iter()
        .map(|w| quote_if_needed(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The script of the file operations, run as `sh -c SCRIPT meninx-via <op> <args…>`. Replies on
/// stdout: the marker line, then `OK …` (and for `read` the bytes, for `list` NUL-ended records
/// `<kind> <size> <mtime> <name>`), or `ERR <kind> <message>` with kind `notfound`, `perm`,
/// `isdir`, `notdir`, `exists`, `notempty`, `conflict` (message: the current rev) or `io`.
pub const SCRIPT: &str = r#"export LC_ALL=C
op=$1; shift
printf 'MENINX-VIA 1\n'
fail() {
  case "$2" in
    *"ermission denied"*|*"ot permitted"*) k=perm ;;
    *"o such file"*) k=notfound ;;
    *"ot a directory"*) k=notdir ;;
    *"s a directory"*) k=isdir ;;
    *) k=$1 ;;
  esac
  printf 'ERR %s %s\n' "$k" "$2"
  exit 0
}
there() { [ -e "$1" ] || [ -L "$1" ]; }
missing() { fail notfound "$(ls -d -- "$1" 2>&1 >/dev/null)"; }
kind() { if [ -L "$1" ]; then echo l; elif [ -d "$1" ]; then echo d; elif [ -f "$1" ]; then echo f; else echo o; fi; }
size() { s=$(wc -c < "$1") || return 1; set -- $s; echo "$1"; }
mtime() { stat -c %Y -- "$1" 2>/dev/null || date -r "$1" +%s 2>/dev/null || echo 0; }
rev() {
  if command -v sha256sum >/dev/null 2>&1; then
    r=$(sha256sum < "$1") || return 1; set -- $r; echo "h$1"
  elif command -v cksum >/dev/null 2>&1; then
    r=$(cksum < "$1") || return 1; set -- $r; echo "k$1-$2"
  else
    m=$(mtime "$1"); r=$(size "$1") || return 1; echo "m$r-$m"
  fi
}
case "$op" in
stat)
  there "$1" || missing "$1"
  k=$(kind "$1"); s=0
  if [ "$k" = f ]; then s=$(size "$1") || s=0; fi
  printf 'OK %s %s %s\n' "$k" "$s" "$(mtime "$1")" ;;
list)
  there "$1" || missing "$1"
  [ -d "$1" ] || fail notdir "Not a directory"
  { [ -r "$1" ] && [ -x "$1" ]; } || fail perm "Permission denied"
  printf 'OK\n'
  for f in "$1"/* "$1"/.[!.]* "$1"/..?*; do
    there "$f" || continue
    k=$(kind "$f"); s=0
    if [ "$k" = f ]; then s=$(size "$f") || s=0; fi
    printf '%s %s %s %s\0' "$k" "$s" "$(mtime "$f")" "${f##*/}"
  done ;;
read)
  [ -d "$1" ] && fail isdir "Is a directory"
  [ -e "$1" ] || missing "$1"
  [ -r "$1" ] || fail perm "Permission denied"
  s=$(size "$1") || fail io "cannot read $1"
  r=$(rev "$1") || fail io "cannot read $1"
  printf 'OK %s %s\n' "$s" "$r"
  if [ "$s" -gt "$2" ]; then exec head -c "$2" -- "$1"; fi
  exec cat -- "$1" ;;
write)
  p=$1; dir=$2; want=$3
  if [ -L "$p" ]; then
    t=$(readlink -f -- "$p" 2>/dev/null)
    if [ -n "$t" ]; then p=$t; dir=${p%/*}; [ -n "$dir" ] || dir=/; fi
  fi
  [ -d "$p" ] && fail isdir "Is a directory"
  cur=
  if [ -e "$p" ]; then
    [ -r "$p" ] || fail perm "Permission denied"
    cur=$(rev "$p") || fail io "cannot read $p"
  fi
  if [ "$want" != "*" ] && [ "$cur" != "$want" ]; then printf 'ERR conflict %s\n' "$cur"; exit 0; fi
  if [ ! -d "$dir" ]; then e=$(mkdir -p -- "$dir" 2>&1) || fail io "$e"; fi
  if [ -e "$p" ] && [ -w "$p" ] && [ ! -w "$dir" ]; then
    e=$(cat 2>&1 >"$p") || fail io "$e"
  else
    t="$dir/.meninx-via-$$.tmp"
    if [ -e "$p" ]; then e=$(cp -p -- "$p" "$t" 2>&1) || { rm -f -- "$t"; fail io "$e"; }; fi
    e=$(cat 2>&1 >"$t") || { rm -f -- "$t"; fail io "$e"; }
    e=$(mv -f -- "$t" "$p" 2>&1) || { rm -f -- "$t"; fail io "$e"; }
  fi
  printf 'OK %s\n' "$(rev "$p")" ;;
delete)
  there "$1" || missing "$1"
  if [ -d "$1" ] && [ ! -L "$1" ]; then
    if [ "$2" != 1 ]; then
      for f in "$1"/* "$1"/.[!.]* "$1"/..?*; do there "$f" && { printf 'ERR notempty\n'; exit 0; }; done
    fi
    e=$(rm -rf -- "$1" 2>&1) || fail io "$e"
  else
    e=$(rm -f -- "$1" 2>&1) || fail io "$e"
  fi
  printf 'OK\n' ;;
rename)
  there "$1" || missing "$1"
  if there "$2"; then printf 'ERR exists\n'; exit 0; fi
  if [ ! -d "$3" ]; then e=$(mkdir -p -- "$3" 2>&1) || fail io "$e"; fi
  e=$(mv -- "$1" "$2" 2>&1) || fail io "$e"
  printf 'OK\n' ;;
mkdir)
  if there "$1"; then printf 'ERR exists\n'; exit 0; fi
  e=$(mkdir -p -- "$1" 2>&1) || fail io "$e"
  printf 'OK\n' ;;
*) printf 'ERR io unknown operation %s\n' "$op" ;;
esac
"#;

/// The script of `exec`: `sh -c SCRIPT meninx-via <cwd or ""> <command>`; the marker goes to
/// stderr first.
pub const EXEC_SCRIPT: &str = r#"printf 'MENINX-VIA 1\n' >&2
if [ -n "$1" ]; then cd -- "$1" || { printf '\nMENINX-VIA-CWD\n' >&2; exit 125; }; fi
eval "$2"
"#;

/// A file read through a prefix.
#[derive(Debug)]
pub struct ViaFile {
    pub bytes: Vec<u8>,
    pub size: u64,
    pub rev: String,
    pub truncated: bool,
}

/// `exec`'s result (the marker taken out of stderr).
#[derive(Debug)]
pub struct ViaExec {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub truncated: bool,
}

/// A runner and a prefix: every file operation of this module.
pub struct Via<'a> {
    pub runner: Runner<'a>,
    pub prefix: Prefix,
}

/// An absolute POSIX path behind the prefix.
fn check_abs(p: &str) -> Result<(), ProtoError> {
    if !p.starts_with('/') || p.chars().any(char::is_control) {
        return Err(crate::jail::invalid(p));
    }
    Ok(())
}

/// The parent folder of absolute `p` (`/` for top-level names).
pub fn parent_of(p: &str) -> String {
    let t = p.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(i) => t[..i].to_owned(),
    }
}

/// A prefix whose shell never ran: what went wrong, from the runner's stderr.
pub fn no_shell_error(prefix: &str, out: &RunOutput) -> ProtoError {
    let err = out.stderr.trim();
    let lower = err.to_lowercase();
    let names_sh = lower.contains("\"sh\"")
        || lower.contains("`sh`")
        || lower.contains("'sh'")
        || lower.contains(" sh:")
        || lower.starts_with("sh:");
    let missing = lower.contains("not found") || lower.contains("no such file");
    let tail: Vec<&str> = err
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let detail = tail[tail.len().saturating_sub(3)..].join(" / ");
    if names_sh && missing {
        return ProtoError::new("via-no-shell")
            .arg("via", prefix)
            .arg("detail", detail);
    }
    let detail = match (detail.is_empty(), out.code, out.timed_out) {
        (_, _, true) => "timed out".to_owned(),
        (true, Some(c), _) => format!("exit code {c}"),
        (true, None, _) => "ended by a signal".to_owned(),
        (false, _, _) => detail,
    };
    ProtoError::new("via-failed")
        .arg("via", prefix)
        .arg("detail", detail)
}

/// A file operation's reply: the part after the marker, `Ok((first line, rest))`; an `ERR` line
/// as its error (`path`: the path it is about).
pub fn parse_reply<'o>(
    prefix: &str,
    out: &'o RunOutput,
    path: &str,
) -> Result<(&'o str, &'o [u8]), ProtoError> {
    let head = format!("{MARKER}\n");
    let Some(body) = out.stdout.strip_prefix(head.as_bytes()) else {
        return Err(no_shell_error(prefix, out));
    };
    let nl = body.iter().position(|b| *b == b'\n');
    let (line, rest) = match nl {
        Some(i) => (&body[..i], &body[i + 1..]),
        None => (body, &body[body.len()..]),
    };
    let line = std::str::from_utf8(line).map_err(|_| fs_io(path, "unreadable reply"))?;
    if let Some(ok) = line.strip_prefix("OK") {
        return Ok((ok.trim_start(), rest));
    }
    let Some(e) = line.strip_prefix("ERR ") else {
        if out.timed_out {
            return Err(fs_io(path, "timed out"));
        }
        let why = if line.is_empty() {
            out.stderr.trim()
        } else {
            line
        };
        return Err(fs_io(path, why));
    };
    let (kind, msg) = e.split_once(' ').unwrap_or((e, ""));
    // The message may go on over several lines.
    let more = String::from_utf8_lossy(rest);
    let msg = format!("{msg}\n{more}").trim().to_owned();
    Err(match kind {
        "notfound" => ProtoError::new("fs-not-found").arg("path", path),
        "perm" => ProtoError::new("fs-permission").arg("path", path),
        "isdir" => ProtoError::new("fs-is-a-dir").arg("path", path),
        "exists" => ProtoError::new("fs-exists").arg("path", path),
        "notempty" => ProtoError::new("fs-dir-not-empty").arg("path", path),
        "conflict" => ProtoError::new("fs-conflict")
            .arg("path", path)
            .arg("actual", msg),
        "notdir" => fs_io(path, if msg.is_empty() { "not a folder" } else { &msg }),
        _ => fs_io(path, &msg),
    })
}

fn fs_io(path: &str, detail: &str) -> ProtoError {
    ProtoError::new("fs-io")
        .arg("path", path)
        .arg("detail", detail)
}

/// `<kind> <size> <mtime> <name>` records, NUL-ended.
pub fn parse_listing(rest: &[u8]) -> Vec<FsEntry> {
    let mut out: Vec<FsEntry> = rest
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .filter_map(|r| {
            let text = String::from_utf8_lossy(r);
            let mut it = text.splitn(4, ' ');
            let (k, size, mtime, name) = (it.next()?, it.next()?, it.next()?, it.next()?);
            Some(FsEntry {
                kind: kind_of(k),
                size: size.trim().parse().unwrap_or(0),
                mtime: mtime.trim().parse::<u64>().unwrap_or(0) * 1000,
                git: None,
                ignored: false,
                name: name.to_owned(),
            })
        })
        .collect();
    out.sort_by(|a, b| {
        (a.kind != EntryKind::Dir)
            .cmp(&(b.kind != EntryKind::Dir))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

fn kind_of(k: &str) -> EntryKind {
    match k {
        "d" => EntryKind::Dir,
        "l" => EntryKind::Symlink,
        _ => EntryKind::File,
    }
}

impl Via<'_> {
    /// `this PC · <prefix>` / `<host> · <prefix>`: what the user approves and the audit names.
    pub fn label(&self) -> String {
        format!("{} · {}", self.runner.label(), self.prefix.text())
    }

    fn argv(&self, script: &str, args: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = self.prefix.words().to_vec();
        v.extend(["sh", "-c", script, ARG0].map(str::to_owned));
        v.extend(args.iter().map(|a| (*a).to_owned()));
        v
    }

    fn op(
        &self,
        args: &[&str],
        stdin: Option<Vec<u8>>,
        max_out: usize,
    ) -> Result<RunOutput, ProtoError> {
        self.runner
            .run(&self.argv(SCRIPT, args), stdin, OP_TIMEOUT, max_out)
    }

    pub fn stat(&self, abs: &str) -> Result<FsStat, ProtoError> {
        check_abs(abs)?;
        let out = self.op(&["stat", abs], None, 4096)?;
        let (line, _) = parse_reply(&self.prefix.text(), &out, abs)?;
        let mut it = line.split(' ');
        let k = kind_of(it.next().unwrap_or("f"));
        let size = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let mtime = it
            .next()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(0)
            * 1000;
        Ok(FsStat {
            kind: k,
            size,
            mtime,
            readonly: false,
            path: abs.to_owned(),
        })
    }

    pub fn list(&self, abs: &str) -> Result<Vec<FsEntry>, ProtoError> {
        check_abs(abs)?;
        let out = self.op(&["list", abs], None, MAX_LISTING)?;
        let (_, rest) = parse_reply(&self.prefix.text(), &out, abs)?;
        Ok(parse_listing(rest))
    }

    /// Read at most `max` bytes of `abs`.
    pub fn read(&self, abs: &str, max: u64) -> Result<ViaFile, ProtoError> {
        check_abs(abs)?;
        let out = self.op(&["read", abs, &max.to_string()], None, max as usize + 4096)?;
        let (line, rest) = parse_reply(&self.prefix.text(), &out, abs)?;
        let (size, rev) = line
            .split_once(' ')
            .ok_or_else(|| fs_io(abs, "unreadable reply"))?;
        let size: u64 = size.parse().map_err(|_| fs_io(abs, "unreadable reply"))?;
        let bytes = rest[..rest.len().min(max as usize)].to_vec();
        if out.timed_out {
            return Err(fs_io(abs, "timed out"));
        }
        Ok(ViaFile {
            truncated: size > bytes.len() as u64,
            bytes,
            size,
            rev: rev.trim().to_owned(),
        })
    }

    /// Write `bytes` to `abs` when its rev is still `expected` (`Some("")`: it must not exist;
    /// `None`: whatever it is); missing parent folders are made. The new rev.
    pub fn write(
        &self,
        abs: &str,
        bytes: Vec<u8>,
        expected: Option<&str>,
    ) -> Result<String, ProtoError> {
        check_abs(abs)?;
        let want = expected.unwrap_or("*");
        let dir = parent_of(abs);
        let out = self.op(&["write", abs, &dir, want], Some(bytes), 64 * 1024)?;
        match parse_reply(&self.prefix.text(), &out, abs) {
            Ok((rev, _)) => Ok(rev.trim().to_owned()),
            Err(e) if e.id == "fs-conflict" => Err(e.arg("expected", want)),
            Err(e) => Err(e),
        }
    }

    pub fn delete(&self, abs: &str, recursive: bool) -> Result<(), ProtoError> {
        check_abs(abs)?;
        if abs.trim_end_matches('/').is_empty() {
            return Err(crate::jail::denied(abs));
        }
        let out = self.op(
            &["delete", abs, if recursive { "1" } else { "0" }],
            None,
            64 * 1024,
        )?;
        parse_reply(&self.prefix.text(), &out, abs).map(|_| ())
    }

    pub fn rename(&self, from: &str, to: &str) -> Result<(), ProtoError> {
        check_abs(from)?;
        check_abs(to)?;
        let out = self.op(&["rename", from, to, &parent_of(to)], None, 64 * 1024)?;
        parse_reply(&self.prefix.text(), &out, from).map_err(|e| {
            if e.id == "fs-exists" {
                ProtoError::new("fs-exists").arg("path", to)
            } else {
                e
            }
        })?;
        Ok(())
    }

    pub fn mkdir(&self, abs: &str) -> Result<(), ProtoError> {
        check_abs(abs)?;
        let out = self.op(&["mkdir", abs], None, 64 * 1024)?;
        parse_reply(&self.prefix.text(), &out, abs).map(|_| ())
    }

    /// Run `command` with the prefix's `sh` (in `cwd` when given, else where the prefix starts);
    /// at most `max_out` bytes of stdout.
    pub fn exec(
        &self,
        cwd: Option<&str>,
        command: &str,
        timeout: Duration,
        max_out: usize,
    ) -> Result<ViaExec, ProtoError> {
        if let Some(c) = cwd {
            check_abs(c)?;
        }
        let out = self.runner.run(
            &self.argv(EXEC_SCRIPT, &[cwd.unwrap_or(""), command]),
            None,
            timeout,
            max_out,
        )?;
        let head = format!("{MARKER}\n");
        let Some(stderr) = out
            .stderr
            .strip_prefix(&head)
            .or_else(|| out.stderr.strip_prefix(&format!("{MARKER}\r\n")))
        else {
            if out.timed_out {
                return Ok(ViaExec {
                    code: None,
                    stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                    stderr: out.stderr.clone(),
                    timed_out: true,
                    truncated: out.truncated,
                });
            }
            return Err(no_shell_error(&self.prefix.text(), &out));
        };
        if let (Some(c), Some(125)) = (cwd, out.code)
            && let Some(why) = stderr.trim_end().strip_suffix("MENINX-VIA-CWD")
        {
            return Err(fs_io(c, why.trim()));
        }
        Ok(ViaExec {
            code: out.code,
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: stderr.to_owned(),
            timed_out: out.timed_out,
            truncated: out.truncated,
        })
    }
}

#[cfg(test)]
mod tests;
