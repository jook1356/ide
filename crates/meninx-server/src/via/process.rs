//! Running one process with optional input, a time limit and capped output: shared by the
//! local runner and the SSH runner (`crate::remote::Remote::run_line`).

use std::io::{Read as _, Write as _};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What a process left behind.
#[derive(Debug, Default)]
pub struct RunOutput {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
    pub timed_out: bool,
    /// Some output past the limit was dropped.
    pub truncated: bool,
}

/// Most bytes of stderr kept (its tail matters for errors; commands' own stderr is capped by
/// the caller's `max_out` too).
fn err_cap(max_out: usize) -> usize {
    max_out.min(256 * 1024)
}

/// Run `cmd` with `stdin` (`None`: no input), stopped after `timeout`; at most `max_out` bytes of
/// stdout are kept.
pub fn run(
    mut cmd: Command,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
    max_out: usize,
) -> std::io::Result<RunOutput> {
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn()?;
    // The input is written on a thread of its own: a process that answers before it read all of
    // it must not block us (its pipe closed early is no error here).
    let writer = match (stdin, child.stdin.take()) {
        (Some(bytes), Some(mut pipe)) => Some(std::thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
            // Dropping the pipe sends end of input.
        })),
        _ => None,
    };
    let grab = |r: Option<Box<dyn std::io::Read + Send>>, cap: usize| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let mut more = false;
            if let Some(mut r) = r {
                let mut buf = [0u8; 64 * 1024];
                while let Ok(n) = r.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let room = cap.saturating_sub(out.len());
                    out.extend_from_slice(&buf[..n.min(room)]);
                    more |= n > room;
                }
            }
            (out, more)
        })
    };
    let so = grab(
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        max_out,
    );
    let se = grab(
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        err_cap(max_out),
    );
    let start = Instant::now();
    let (code, timed_out) = loop {
        match child.try_wait()? {
            Some(st) => break (st.code(), false),
            None if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break (None, true);
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    if let Some(w) = writer {
        let _ = w.join();
    }
    let (stdout, more_out) = so.join().unwrap_or_default();
    let (stderr, more_err) = se.join().unwrap_or_default();
    Ok(RunOutput {
        code,
        stdout,
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        timed_out,
        truncated: more_out || more_err,
    })
}
