//! Check and install `meninx-server` on a remote server (`docs/remote-install.md`), over any
//! connection that execs ([`RemoteExec`]: SSH, Tailscale SSH, WSL, Docker, ...). Linux hosts get
//! the app's static Linux builds, Windows hosts (OpenSSH) the app's own `meninx-server.exe`, in
//! `~/.meninx/bin/<id>/`; `~/.meninx/server-path` names the host's newest server (its own Meninx
//! app's, or such a copy) and [`crate::transport::DEFAULT_REMOTE_COMMAND`] /
//! [`WINDOWS_SERVER_COMMAND`] run that. Everything goes through the connection itself.

use std::process::Stdio;
use std::time::Duration;

use sha2::Digest as _;
use tokio::io::AsyncWriteExt as _;

use crate::transport::RemoteExec;

/// The server command of a Windows host (OpenSSH runs it with `cmd.exe`): the server
/// `%USERPROFILE%\.meninx\server-path` names (in the OEM code page: `install.rs` of
/// `meninx-server`), else the older single-file install.
pub const WINDOWS_SERVER_COMMAND: &str = r#"if exist "%USERPROFILE%\.meninx\server-path" (for /f "usebackq delims=" %p in ("%USERPROFILE%\.meninx\server-path") do @"%p" --stdio) else "%USERPROFILE%\.meninx\bin\meninx-server.exe" --stdio"#;

/// [`WINDOWS_SERVER_COMMAND`] before `server-path`, saved in older entries: it still runs the
/// older install; the app uses the new one in its place.
pub const WINDOWS_SERVER_COMMAND_V1: &str = r"%USERPROFILE%\.meninx\bin\meninx-server.exe --stdio";

/// `command` is a server command Meninx suggests for Windows hosts (now or before).
pub fn is_windows_command(command: &str) -> bool {
    command == WINDOWS_SERVER_COMMAND || command == WINDOWS_SERVER_COMMAND_V1
}

/// The folder of `binary` in the host's `~/.meninx/bin` (the start of its SHA-256): copies of
/// one build share it, builds stay side by side.
pub fn install_id(binary: &[u8]) -> String {
    sha2::Sha256::digest(binary).iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// What [`probe`] found on the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// `linux-x86_64`, `linux-aarch64`, `windows-x86_64`, `windows-aarch64`, or `uname -sm`
    /// lowercased and joined with `-` for systems without a build (e.g. `darwin-aarch64`).
    pub platform: String,
    /// The server Meninx installed there, if one is.
    pub installed: Option<Installed>,
}

impl Probe {
    pub fn windows(&self) -> bool {
        is_windows(&self.platform)
    }
}

/// `platform` (of a [`Probe`]) is a Windows host.
pub fn is_windows(platform: &str) -> bool {
    platform.starts_with("windows-")
}

/// An installed server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// Its `--version` line (`meninx-server 0.1.0`).
    pub version: String,
    pub fingerprint: Fingerprint,
}

/// What identifies the installed file: POSIX `cksum` (CRC, size) on Linux, SHA-256 (hex, as
/// `Get-FileHash` prints it) on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fingerprint {
    Cksum(u32, u64),
    Sha256(String),
}

impl Fingerprint {
    /// `bytes` (a build of the app) is this file.
    pub fn matches(&self, bytes: &[u8]) -> bool {
        match self {
            Fingerprint::Cksum(crc, size) => cksum(bytes) == (*crc, *size),
            Fingerprint::Sha256(hex) => {
                let sum = sha2::Sha256::digest(bytes);
                let mine: String = sum.iter().map(|b| format!("{b:02X}")).collect();
                mine.eq_ignore_ascii_case(hex)
            }
        }
    }
}

/// Why a remote command failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The connection itself failed (`ssh`'s exit 255: host unknown, refused, authentication,
    /// ...): its message.
    Connection(String),
    /// The command ran and failed (exit code, stderr).
    Remote(i32, String),
    /// No answer in time.
    Timeout,
    /// The connection's program (`ssh`, `tailscale`, `wsl.exe`, ...) could not be started.
    Spawn(String),
    /// The output was not understood.
    Output(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Connection(m) => write!(f, "{m}"),
            Failure::Remote(code, m) if m.is_empty() => write!(f, "exit {code}"),
            Failure::Remote(code, m) => write!(f, "{m} (exit {code})"),
            Failure::Timeout => write!(f, "timeout"),
            Failure::Spawn(m) => write!(f, "{m}"),
            Failure::Output(m) => write!(f, "unexpected output: {m}"),
        }
    }
}

// ------------------------------------------------------------------ POSIX hosts

/// The server [`crate::transport::DEFAULT_REMOTE_COMMAND`] runs (without `PATH`'s).
const PROBE: &str = "sh -c 'uname -sm; b=$(cat \"$HOME/.meninx/server-path\" 2>/dev/null); \
                     [ -x \"$b\" ] || b=\"$HOME/.meninx/bin/meninx-server\"; \
                     if [ -x \"$b\" ]; then \"$b\" --version; cksum < \"$b\"; else echo none; fi'";

/// Into `~/.meninx/bin/{id}/`, named unless a newer server is (`register`), `--version`.
const INSTALL: &str = "sh -c 'set -e; d=\"$HOME/.meninx/bin/{id}\"; mkdir -p \"$d\"; \
                       cat > \"$d/meninx-server.new\"; chmod 755 \"$d/meninx-server.new\"; \
                       mv -f \"$d/meninx-server.new\" \"$d/meninx-server\"; \
                       \"$d/meninx-server\" register >/dev/null; \"$d/meninx-server\" --version'";

/// Ends the running daemon (its pid file in the default data dir), so the next connection
/// starts the installed server. Its sessions stop.
const RESTART: &str = "sh -c 'p=\"${XDG_DATA_HOME:-$HOME/.local/share}/meninx/meninx-server.pid\"; \
                       if [ -f \"$p\" ]; then kill \"$(cat \"$p\")\" 2>/dev/null || true; fi'";

// ------------------------------------------------------------------ Windows hosts
// PowerShell scripts, sent as `-EncodedCommand` so neither `cmd.exe` nor a PowerShell login
// shell touches their quotes.

const PROBE_WIN: &str = r"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
'windows ' + $env:PROCESSOR_ARCHITECTURE
$m = Join-Path $env:USERPROFILE '.meninx'
$p = Join-Path $m 'server-path'
$b = $null
if (Test-Path -LiteralPath $p) {
  $oem = [Text.Encoding]::GetEncoding([int](Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Nls\CodePage').OEMCP)
  $b = [IO.File]::ReadAllText($p, $oem).Split([char]10)[0].Trim()
}
if (-not $b -or -not (Test-Path -LiteralPath $b)) { $b = Join-Path $m 'bin\meninx-server.exe' }
if (Test-Path -LiteralPath $b) { & $b --version; (Get-FileHash -Algorithm SHA256 -LiteralPath $b).Hash } else { 'none' }";

/// Receives the build as base64 lines into `%TEMP%\meninx-server.b64` (`cmd.exe`'s `findstr`:
/// PowerShell, given a large stdin over Windows OpenSSH, never sees its end; seen 2026-11-30
/// with 64 KiB already, while a native program took 1 MiB in a second).
const RECEIVE_WIN: &str = r#"findstr "^" > "%TEMP%\meninx-server.b64""#;

/// Decodes the received build into `.meninx\bin\{id}\meninx-server.exe` (already there: the same
/// build, kept; it may run), names it unless a newer server is (`register`), `--version`.
const INSTALL_WIN: &str = r"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$d = Join-Path $env:USERPROFILE '.meninx\bin\{id}'
New-Item -ItemType Directory -Force -Path $d | Out-Null
$b = Join-Path $d 'meninx-server.exe'
$t = Join-Path $env:TEMP 'meninx-server.b64'
if (-not (Test-Path -LiteralPath $b)) {
  $n = $b + '.' + [DateTime]::Now.Ticks + '.new'
  [IO.File]::WriteAllBytes($n, [Convert]::FromBase64String([IO.File]::ReadAllText($t)))
  Move-Item -LiteralPath $n -Destination $b -Force
}
Remove-Item -LiteralPath $t -Force
& $b register | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'meninx-server register failed' }
& $b --version";

/// Ends the running daemon (`%APPDATA%\meninx\meninx\data\meninx-server.pid`; only a
/// `meninx-server.exe`: a stale file may name another program's pid by now).
const RESTART_WIN: &str = r"$p = Join-Path $env:APPDATA 'meninx\meninx\data\meninx-server.pid'
if (Test-Path -LiteralPath $p) {
  $d = Get-Process -Id ([int](Get-Content -LiteralPath $p -Raw)) -ErrorAction SilentlyContinue
  if ($d -and $d.ProcessName -eq 'meninx-server') { Stop-Process -Id $d.Id -Force -ErrorAction SilentlyContinue }
}";

/// Closes the Meninx apps (this user's, `meninx.exe` without CEF's `--type=`) in the folder of
/// the running daemon's program, then ends the daemon -> `stopped <n>` (apps closed). Such an app
/// starts its own server again at once (a build before `server-path`), so the daemon's restart
/// alone keeps the older one (seen 2026-11-30). CEF's helper processes end with their app,
/// its relays when their stdin closes.
const STOP_APP_WIN: &str = r#"$ProgressPreference = 'SilentlyContinue'
$n = 0
$p = Join-Path $env:APPDATA 'meninx\meninx\data\meninx-server.pid'
$d = $null
if (Test-Path -LiteralPath $p) {
  $d = Get-CimInstance Win32_Process -Filter ('ProcessId=' + [int](Get-Content -LiteralPath $p -Raw))
}
if ($d -and $d.Name -eq 'meninx-server.exe' -and $d.ExecutablePath) {
  $dir = Split-Path -Parent $d.ExecutablePath
  foreach ($a in Get-CimInstance Win32_Process -Filter "Name='meninx.exe'") {
    if ($a.CommandLine -match '--type=' -or -not $a.ExecutablePath) { continue }
    if (-not [string]::Equals((Split-Path -Parent $a.ExecutablePath), $dir, 'OrdinalIgnoreCase')) { continue }
    $o = Invoke-CimMethod -InputObject $a -MethodName GetOwner
    if ($o.User -ne $env:USERNAME) { continue }
    Stop-Process -Id $a.ProcessId -Force -ErrorAction SilentlyContinue
    $n++
  }
  Stop-Process -Id $d.ProcessId -Force -ErrorAction SilentlyContinue
}
'stopped ' + $n"#;

/// `powershell -EncodedCommand` for `script` (base64 of its UTF-16LE text).
pub fn powershell(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!("powershell -NoProfile -NonInteractive -EncodedCommand {}", base64(&bytes))
}

fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            s.push(if i <= c.len() { A[((n >> shift) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

// ------------------------------------------------------------------ steps

/// The platform, and the installed server if any: the POSIX probe, else (no `sh`, or a
/// MinGW / MSYS / Cygwin `sh` on Windows) the Windows one.
pub async fn probe(remote: &impl RemoteExec) -> Result<Probe, Failure> {
    let first_err = match run(remote, PROBE, None, Duration::from_secs(30)).await {
        Ok(out) => match parse_probe(&out) {
            Ok(p) if !["mingw", "msys", "cygwin"].iter().any(|w| p.platform.starts_with(w)) => {
                return Ok(p);
            }
            Ok(_) => None,
            Err(e) => Some(e),
        },
        Err(e @ (Failure::Remote(..) | Failure::Output(_))) => Some(e),
        Err(e) => return Err(e),
    };
    match run(remote, &powershell(PROBE_WIN), None, Duration::from_secs(30)).await {
        Ok(out) => parse_probe_windows(&out),
        // Neither: the POSIX answer says more.
        Err(e) => Err(first_err.unwrap_or(e)),
    }
}

/// Copy `binary` (the build for `platform`) to the host's `~/.meninx/bin/<id>/` and name it the
/// host's server unless a newer one is named (`meninx-server register`; a running daemon keeps
/// running) -> the new server's `--version` line.
pub async fn install(remote: &impl RemoteExec, platform: &str, binary: Vec<u8>) -> Result<String, Failure> {
    let id = install_id(&binary);
    let out = if is_windows(platform) {
        // Base64 in lines (`findstr` reads lines; `FromBase64String` skips the line breaks).
        let text = base64(&binary);
        let mut lines = String::with_capacity(text.len() + text.len() / 38);
        for chunk in text.as_bytes().chunks(76) {
            lines.push_str(std::str::from_utf8(chunk).unwrap_or_default());
            lines.push_str("\r\n");
        }
        run(remote, RECEIVE_WIN, Some(lines.into_bytes()), Duration::from_secs(600)).await?;
        run(remote, &powershell(&INSTALL_WIN.replace("{id}", &id)), None, Duration::from_secs(120)).await?
    } else {
        run(remote, &INSTALL.replace("{id}", &id), Some(binary), Duration::from_secs(600)).await?
    };
    Ok(out.trim().to_owned())
}

/// End the running daemon (its pid file; its sessions stop).
pub async fn restart(remote: &impl RemoteExec, platform: &str) -> Result<(), Failure> {
    let script = if is_windows(platform) { powershell(RESTART_WIN) } else { RESTART.to_owned() };
    run(remote, &script, None, Duration::from_secs(30)).await.map(drop)
}

/// Close the Meninx app of the running daemon's folder on a Windows host (it would start its
/// older server again), then end the daemon -> the number of apps closed. Its sessions stop and
/// that app's window closes. Not for other platforms (`Ok(0)`).
pub async fn stop_app(remote: &impl RemoteExec, platform: &str) -> Result<u32, Failure> {
    if !is_windows(platform) {
        return Ok(0);
    }
    let out = run(remote, &powershell(STOP_APP_WIN), None, Duration::from_secs(60)).await?;
    Ok(out
        .lines()
        .find_map(|l| l.trim().strip_prefix("stopped ")?.parse().ok())
        .unwrap_or(0))
}

fn parse_probe(out: &str) -> Result<Probe, Failure> {
    let mut lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
    let uname = lines.next().ok_or_else(|| Failure::Output(out.into()))?;
    let platform = platform(uname);
    let installed = match lines.next() {
        Some("none") | None => None,
        Some(version) => {
            let ck = lines.next().ok_or_else(|| Failure::Output(out.into()))?;
            let mut it = ck.split_whitespace();
            let crc = it.next().and_then(|v| v.parse().ok());
            let size = it.next().and_then(|v| v.parse().ok());
            let (Some(crc), Some(size)) = (crc, size) else {
                return Err(Failure::Output(out.into()));
            };
            Some(Installed {
                version: version.to_owned(),
                fingerprint: Fingerprint::Cksum(crc, size),
            })
        }
    };
    Ok(Probe { platform, installed })
}

fn parse_probe_windows(out: &str) -> Result<Probe, Failure> {
    // PowerShell may add its progress records (`#< CLIXML`, `<Objs ...>`).
    let mut lines = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("#< CLIXML") && !l.starts_with("<Objs"));
    let first = lines.next().ok_or_else(|| Failure::Output(out.into()))?;
    let arch = first
        .strip_prefix("windows ")
        .ok_or_else(|| Failure::Output(out.into()))?;
    let platform = match arch.to_ascii_uppercase().as_str() {
        "AMD64" | "X64" => "windows-x86_64".to_owned(),
        "ARM64" => "windows-aarch64".to_owned(),
        other => format!("windows-{}", other.to_ascii_lowercase()),
    };
    let installed = match lines.next() {
        Some("none") | None => None,
        Some(version) => {
            let hash = lines
                .next()
                .filter(|h| h.len() == 64)
                .ok_or_else(|| Failure::Output(out.into()))?;
            Some(Installed {
                version: version.to_owned(),
                fingerprint: Fingerprint::Sha256(hash.to_owned()),
            })
        }
    };
    Ok(Probe { platform, installed })
}

/// `uname -sm` -> the name of the app's bundled build folder.
fn platform(uname: &str) -> String {
    let mut it = uname.split_whitespace();
    let os = it.next().unwrap_or_default().to_ascii_lowercase();
    let arch = match it.next().unwrap_or_default() {
        "x86_64" | "amd64" => "x86_64".to_owned(),
        "aarch64" | "arm64" => "aarch64".to_owned(),
        other => other.to_ascii_lowercase(),
    };
    format!("{os}-{arch}")
}

/// Run `remote` on the host with `input` on its stdin -> its stdout.
async fn run(target: &impl RemoteExec, remote: &str, input: Option<Vec<u8>>, limit: Duration) -> Result<String, Failure> {
    let (program, args) = target.argv(remote);
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    // ssh may ask the user (`crate::askpass`): that wait does not count against `limit`.
    let askpass = target.prepare(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| Failure::Spawn(e.to_string()))?;
    let feed = match (input, child.stdin.take()) {
        (Some(bytes), Some(mut stdin)) => Some(tokio::spawn(async move {
            let r = stdin.write_all(&bytes).await;
            drop(stdin);
            r
        })),
        _ => None,
    };
    let out = crate::askpass::limit(askpass.as_ref(), limit, child.wait_with_output())
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|e| Failure::Spawn(e.to_string()))?;
    drop(askpass);
    if let Some(f) = feed {
        let _ = f.await;
    }
    let stderr = clean_stderr(&String::from_utf8_lossy(&out.stderr));
    match out.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        Some(255) => Err(Failure::Connection(if stderr.is_empty() { "connection failed".into() } else { stderr })),
        Some(code) => Err(Failure::Remote(code, stderr)),
        None => Err(Failure::Remote(-1, stderr)),
    }
}

/// A command's stderr for messages: PowerShell's serialized errors (`#< CLIXML` with
/// `<S S="Error">` lines, `_x000D__x000A_` for line breaks) become their text.
fn clean_stderr(s: &str) -> String {
    let s = s.trim();
    // ssh's note after a host key was accepted in the app (`crate::askpass`) is no error.
    let kept: Vec<&str> = s.lines().filter(|l| !l.starts_with("Warning: Permanently added")).collect();
    let s = kept.join("\n");
    let s = s.trim();
    let Some(xml) = s.strip_prefix("#< CLIXML") else {
        return s.to_owned();
    };
    let mut out = String::new();
    for part in xml.split("<S S=\"Error\">").skip(1) {
        let text = part.split("</S>").next().unwrap_or_default();
        out.push_str(
            &text
                .replace("_x000D__x000A_", "\n")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&"),
        );
    }
    // Only the first lines: the error, without PowerShell's position and category lines.
    out.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).take(2).collect::<Vec<_>>().join(" ")
}

/// POSIX `cksum` of `data`: CRC-32 (polynomial 0x04C11DB7, the length appended) and the size.
pub fn cksum(data: &[u8]) -> (u32, u64) {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = (i as u32) << 24;
            for _ in 0..8 {
                c = if c & 0x8000_0000 != 0 { (c << 1) ^ 0x04C1_1DB7 } else { c << 1 };
            }
            *e = c;
        }
        t
    });
    let step = |crc: u32, b: u8| (crc << 8) ^ table[((crc >> 24) as u8 ^ b) as usize];
    let mut crc = data.iter().fold(0u32, |c, &b| step(c, b));
    let mut n = data.len() as u64;
    while n != 0 {
        crc = step(crc, (n & 0xff) as u8);
        n >>= 8;
    }
    (!crc, data.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_cksum() {
        // `printf 123456789 | cksum` and `printf '' | cksum`.
        assert_eq!(cksum(b"123456789"), (930_766_865, 9));
        assert_eq!(cksum(b""), (4_294_967_295, 0));
        assert!(Fingerprint::Cksum(930_766_865, 9).matches(b"123456789"));
    }

    #[test]
    fn sha256_and_base64() {
        // `Get-FileHash` of a file holding "abc".
        let abc = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        assert!(Fingerprint::Sha256(abc.into()).matches(b"abc"));
        assert!(Fingerprint::Sha256(abc.to_lowercase()).matches(b"abc"));
        assert!(!Fingerprint::Sha256(abc.into()).matches(b"abd"));
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        // `[Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes('dir'))`
        assert_eq!(powershell("dir"), "powershell -NoProfile -NonInteractive -EncodedCommand ZABpAHIA");
    }

    #[test]
    fn ssh_notes() {
        let s = "Warning: Permanently added '[127.0.0.1]:2222' (ED25519) to the list of known hosts.
me@127.0.0.1: Permission denied (publickey).
";
        assert_eq!(clean_stderr(s), "me@127.0.0.1: Permission denied (publickey).");
    }

    #[test]
    fn powershell_errors() {
        let xml = "#< CLIXML\r\n<Objs Version=\"1.1.0.1\"><S S=\"Error\">Exception calling \"WriteAllBytes\" with \"2\" argument(s): \"The file is in use_x000D__x000A_</S><S S=\"Error\">by another process.\"_x000D__x000A_</S><S S=\"Error\">At line:8 char:1_x000D__x000A_</S></Objs>";
        assert_eq!(
            clean_stderr(xml),
            "Exception calling \"WriteAllBytes\" with \"2\" argument(s): \"The file is in use by another process.\""
        );
        assert_eq!(clean_stderr("  plain error \n"), "plain error");
    }

    #[test]
    fn probe_output() {
        assert_eq!(
            parse_probe("Linux x86_64\nnone\n").unwrap(),
            Probe {
                platform: "linux-x86_64".into(),
                installed: None
            }
        );
        assert_eq!(
            parse_probe("Linux aarch64\nmeninx-server 0.1.0\n123 456\n").unwrap(),
            Probe {
                platform: "linux-aarch64".into(),
                installed: Some(Installed {
                    version: "meninx-server 0.1.0".into(),
                    fingerprint: Fingerprint::Cksum(123, 456)
                })
            }
        );
        assert_eq!(parse_probe("Darwin arm64\nnone").unwrap().platform, "darwin-aarch64");
        assert!(parse_probe("").is_err());
        assert!(parse_probe("Linux x86_64\nmeninx-server 0.1.0\n").is_err());
        let w = parse_probe_windows("windows AMD64\r\nnone\r\n").unwrap();
        assert_eq!((w.platform.as_str(), w.windows(), w.installed), ("windows-x86_64", true, None));
        let h = "A".repeat(64);
        let w = parse_probe_windows(&format!("windows ARM64\r\nmeninx-server 0.1.0\r\n{h}\r\n")).unwrap();
        assert_eq!(w.platform, "windows-aarch64");
        assert_eq!(w.installed.unwrap().fingerprint, Fingerprint::Sha256(h));
        assert!(parse_probe_windows("hello").is_err());
    }
}
