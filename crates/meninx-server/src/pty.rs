//! Server-side terminal of one session: the PTY process, an `alacritty_terminal::Term` that
//! sees all output in order and answers terminal queries (DSR, DA, colours, size) whether or
//! not a client is attached, and the output ring buffer that attached clients stream from.
//! The PTY is always drained into the ring, so a slow or absent client never blocks the agent.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as AlacEvent, EventListener, WindowSize};
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config as AlacConfig, Term};
use alacritty_terminal::vte::ansi::{Processor, Rgb};
use meninx_proto::{Notify, ProtoError, SessionState};
use portable_pty::{ChildKiller, PtySize};
use tokio::sync::{broadcast, watch};

use crate::outlog::{LOG_CAP, MODE_RESET, OutputLog, RESUME_TRAILER};
use crate::ring::{RING_CAPACITY, Ring, RingRead};
use crate::runner::PtyChild;

type InputSlot = Arc<Mutex<Option<(u64, std_mpsc::Sender<Vec<u8>>)>>>;

/// alacritty event sink: query replies go to the PTY input, title/bell become notifications.
struct Proxy {
    session: String,
    input: InputSlot,
    events: broadcast::Sender<Notify>,
    title: Arc<Mutex<String>>,
    size: Arc<Mutex<(u16, u16)>>,
}

impl Proxy {
    fn pty_write(&self, s: String) {
        if let Some((_, tx)) = self.input.lock().unwrap().as_ref() {
            let _ = tx.send(s.into_bytes());
        }
    }
    fn set_title(&self, t: String) {
        *self.title.lock().unwrap() = t.clone();
        let _ = self.events.send(Notify::Title {
            session: self.session.clone(),
            title: t,
        });
    }
}

impl EventListener for Proxy {
    fn send_event(&self, event: AlacEvent) {
        match event {
            AlacEvent::PtyWrite(s) => self.pty_write(s),
            AlacEvent::Title(t) => self.set_title(t),
            AlacEvent::ResetTitle => self.set_title(String::new()),
            AlacEvent::Bell => {
                let _ = self.events.send(Notify::Bell {
                    session: self.session.clone(),
                });
            }
            AlacEvent::ColorRequest(index, fmt) => {
                let (r, g, b) = palette(index);
                self.pty_write(fmt(Rgb { r, g, b }));
            }
            AlacEvent::TextAreaSizeRequest(fmt) => {
                let (cols, rows) = *self.size.lock().unwrap();
                self.pty_write(fmt(WindowSize {
                    num_lines: rows,
                    num_cols: cols,
                    cell_width: 0,
                    cell_height: 0,
                }));
            }
            _ => {}
        }
    }
}

/// Colours reported for OSC 4/10/11/12 queries: the client's default dark theme (meninx-term
/// `Palette::default`).
fn palette(index: usize) -> (u8, u8, u8) {
    const BASE16: [(u8, u8, u8); 16] = [
        (0x00, 0x00, 0x00),
        (0xcd, 0x31, 0x31),
        (0x0d, 0xbc, 0x79),
        (0xe5, 0xe5, 0x10),
        (0x24, 0x72, 0xc8),
        (0xbc, 0x3f, 0xbc),
        (0x11, 0xa8, 0xcd),
        (0xe5, 0xe5, 0xe5),
        (0x66, 0x66, 0x66),
        (0xf1, 0x4c, 0x4c),
        (0x23, 0xd1, 0x8b),
        (0xf5, 0xf5, 0x43),
        (0x3b, 0x8e, 0xea),
        (0xd6, 0x70, 0xd6),
        (0x29, 0xb8, 0xdb),
        (0xff, 0xff, 0xff),
    ];
    match index {
        0..=15 => BASE16[index],
        16..=231 => {
            let i = (index - 16) as u8;
            let c = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            (c(i / 36), c((i / 6) % 6), c(i % 6))
        }
        232..=255 => {
            let v = 8 + (index as u8 - 232) * 10;
            (v, v, v)
        }
        256 => (0xd4, 0xd4, 0xd4),
        257 => (0x26, 0x28, 0x2d),
        _ => (0xd0, 0xd0, 0xd0),
    }
}

struct Core {
    parser: Processor,
    term: Term<Proxy>,
}

/// A synchronized update (`ESC[?2026h`) whose timeout passed while no output came: apply what
/// it buffered now, as a terminal would on the timeout, before newer output or a snapshot.
fn flush_stale_sync(core: &mut Core) {
    use alacritty_terminal::vte::ansi::Timeout;
    if core.parser.sync_bytes_count() > 0 && !core.parser.sync_timeout().pending_timeout() {
        core.parser.stop_sync(&mut core.term);
    }
}

/// Row `r` of the grid as text (0 = the screen's top, negative = scrollback), trailing blanks
/// trimmed.
fn row_text(term: &Term<Proxy>, r: i32) -> String {
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line};
    use alacritty_terminal::term::cell::Flags;
    let grid = term.grid();
    let row = &grid[Line(r)];
    let mut line: String = (0..grid.columns())
        .map(|c| &row[Column(c)])
        .filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER))
        .map(|cell| cell.c)
        .collect();
    line.truncate(line.trim_end().len());
    line
}

struct Proc {
    generation: u64,
    /// PTY resizes for the process' `size` thread: the pseudoconsole call runs there, never
    /// under the `proc` lock or on a client's request.
    resize_tx: std_mpsc::Sender<(u16, u16)>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    pid: Option<u32>,
}

/// One session's terminal (survives process restarts; the offsets continue).
pub struct TermHost {
    session: String,
    ring: Mutex<Ring>,
    end_tx: watch::Sender<u64>,
    state_tx: watch::Sender<SessionState>,
    title: Arc<Mutex<String>>,
    core: Mutex<Core>,
    input: InputSlot,
    proc: Mutex<Option<Proc>>,
    size: Arc<Mutex<(u16, u16)>>,
    events: broadcast::Sender<Notify>,
    generation: AtomicU64,
    stopping: AtomicBool,
    /// On-disk copy of the output ([`TermHost::attach_log`]).
    log: Mutex<Option<OutputLog>>,
    /// The ring starts with output restored from the log that no process has followed yet:
    /// the next start writes [`RESUME_TRAILER`] first.
    restored: AtomicBool,
}

impl TermHost {
    /// A host without a process. `events` receives title/bell/state notifications.
    pub fn new(
        session: &str,
        cols: u16,
        rows: u16,
        events: broadcast::Sender<Notify>,
    ) -> Arc<Self> {
        Self::build(session, cols, rows, events, RING_CAPACITY, 0)
    }

    /// Like [`TermHost::new`], keeping up to `lines` rows that scrolled off the screen
    /// ([`TermHost::history_text`]; user terminals, read by `meninx_terminal_read`).
    pub fn with_scrollback(
        session: &str,
        cols: u16,
        rows: u16,
        events: broadcast::Sender<Notify>,
        lines: usize,
    ) -> Arc<Self> {
        Self::build(session, cols, rows, events, RING_CAPACITY, lines)
    }

    /// Like [`TermHost::new`] with a custom ring capacity (tests).
    pub fn with_capacity(
        session: &str,
        cols: u16,
        rows: u16,
        events: broadcast::Sender<Notify>,
        ring_capacity: usize,
    ) -> Arc<Self> {
        Self::build(session, cols, rows, events, ring_capacity, 0)
    }

    fn build(
        session: &str,
        cols: u16,
        rows: u16,
        events: broadcast::Sender<Notify>,
        ring_capacity: usize,
        scrollback: usize,
    ) -> Arc<Self> {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let input: InputSlot = Arc::new(Mutex::new(None));
        let title = Arc::new(Mutex::new(String::new()));
        let size = Arc::new(Mutex::new((cols, rows)));
        let proxy = Proxy {
            session: session.to_owned(),
            input: input.clone(),
            events: events.clone(),
            title: title.clone(),
            size: size.clone(),
        };
        let config = AlacConfig {
            scrolling_history: scrollback,
            ..AlacConfig::default()
        };
        let term = Term::new(config, &TermSize::new(cols as usize, rows as usize), proxy);
        Arc::new(TermHost {
            session: session.to_owned(),
            ring: Mutex::new(Ring::new(ring_capacity)),
            end_tx: watch::channel(0).0,
            state_tx: watch::channel(SessionState::Stopped).0,
            title,
            core: Mutex::new(Core {
                parser: Processor::new(),
                term,
            }),
            input,
            proc: Mutex::new(None),
            size,
            events,
            generation: AtomicU64::new(0),
            stopping: AtomicBool::new(false),
            log: Mutex::new(None),
            restored: AtomicBool::new(false),
        })
    }

    /// Session id.
    pub fn session(&self) -> &str {
        &self.session
    }

    /// Process state.
    pub fn state(&self) -> SessionState {
        *self.state_tx.borrow()
    }

    /// True while a process runs.
    pub fn is_running(&self) -> bool {
        self.proc.lock().unwrap().is_some()
    }

    /// Process id of the running process.
    pub fn pid(&self) -> Option<u32> {
        self.proc.lock().unwrap().as_ref().and_then(|p| p.pid)
    }

    /// Last OSC title.
    pub fn title(&self) -> String {
        self.title.lock().unwrap().clone()
    }

    /// Current grid size.
    pub fn size(&self) -> (u16, u16) {
        *self.size.lock().unwrap()
    }

    /// Offset just past the newest output byte.
    pub fn end(&self) -> u64 {
        self.ring.lock().unwrap().end()
    }

    /// Watch the end offset (changes whenever output arrives).
    pub fn subscribe_end(&self) -> watch::Receiver<u64> {
        self.end_tx.subscribe()
    }

    /// Watch the process state.
    pub fn subscribe_state(&self) -> watch::Receiver<SessionState> {
        self.state_tx.subscribe()
    }

    /// Where a replay of `from` starts: `(offset, reset)`.
    pub fn resolve(&self, from: Option<u64>) -> (u64, bool) {
        self.ring.lock().unwrap().resolve(from)
    }

    /// Read output from the ring.
    pub fn read(&self, from: u64, max: usize) -> RingRead {
        self.ring.lock().unwrap().read(from, max)
    }

    /// Feed process output: parse (answering queries) and append to the ring (and the log).
    pub fn ingest(&self, data: &[u8]) {
        let end = {
            // The core lock is held until the bytes are in the ring too: a snapshot
            // ([`TermHost::replay_snapshot`]) then always matches a ring offset.
            let mut guard = self.core.lock().unwrap();
            let core = &mut *guard;
            flush_stale_sync(core);
            core.parser.advance(&mut core.term, data);
            let mut ring = self.ring.lock().unwrap();
            ring.push(data);
            // Under the ring lock: the log keeps the ring's order.
            self.log_append(data);
            ring.end()
        };
        self.end_tx.send_replace(end);
    }

    /// For a client whose replay restarts at ring offset `from` after the ring dropped older
    /// output: `(offset, bytes)` to send at `offset` instead of the ring bytes from there up to
    /// the ring's current end (minus a synchronized update still open, which the client gets
    /// from the ring after the snapshot). The snapshot ([`crate::snapshot::screen`]) restores
    /// the screen and the modes the program set in the dropped part. `None` when nothing was
    /// dropped (a replay from the first byte rebuilds everything) or the ring holds too
    /// little after `from` to make room for it.
    pub fn replay_snapshot(&self, from: u64) -> Option<(u64, Vec<u8>)> {
        let mut guard = self.core.lock().unwrap();
        let core = &mut *guard;
        flush_stale_sync(core);
        let ring = self.ring.lock().unwrap();
        if ring.start() == 0 {
            return None;
        }
        use alacritty_terminal::vte::ansi::Timeout;
        let in_sync = core.parser.sync_timeout().pending_timeout();
        // Bytes of an open synchronized update are in the ring but not applied yet.
        let pending = if in_sync { core.parser.sync_bytes_count() as u64 } else { 0 };
        // The size first: the snapshot draws a screen of the Term's size.
        let mut bytes = {
            use alacritty_terminal::grid::Dimensions;
            meninx_proto::term::size_marker(
                core.term.columns() as u16,
                core.term.screen_lines() as u16,
            )
        };
        bytes.extend(crate::snapshot::screen(&core.term, in_sync));
        let at = ring
            .end()
            .checked_sub(pending)?
            .checked_sub(bytes.len() as u64)?;
        (at >= from && at >= ring.start() && bytes.len() <= meninx_proto::term::MAX_CHUNK)
            .then_some((at, bytes))
    }

    /// Put a size marker (`meninx_proto::term::size_marker`) into the ring and the log. The
    /// caller holds the core lock (so the marker sits where the Term changed size).
    fn push_marker(&self, cols: u16, rows: u16) {
        let marker = meninx_proto::term::size_marker(cols, rows);
        let end = {
            let mut ring = self.ring.lock().unwrap();
            ring.push(&marker);
            self.log_append(&marker);
            ring.end()
        };
        self.end_tx.send_replace(end);
    }

    /// A size marker for the size in effect at ring offset `offset`, for a replay that
    /// starts there after older output (and its markers) was dropped.
    pub fn size_marker_at(&self, offset: u64) -> Option<Vec<u8>> {
        let ring = self.ring.lock().unwrap();
        if offset == 0 {
            return None;
        }
        ring.size_at(offset)
            .map(|(c, r)| meninx_proto::term::size_marker(c, r))
    }

    fn log_append(&self, data: &[u8]) {
        let mut log = self.log.lock().unwrap();
        if let Some(l) = log.as_mut()
            && let Err(e) = l.append(data)
        {
            tracing::warn!(
                "session {}: output log {} failed, no longer written: {e}",
                self.session,
                l.path().display()
            );
            *log = None;
        }
    }

    /// Keep a copy of the output in the file at `path` (`sessions/<id>/output.log`, see
    /// [`crate::outlog`]). Output an earlier server wrote there is put into the (still empty)
    /// ring first, so clients replay it as scrollback; the next process start is preceded by
    /// [`RESUME_TRAILER`]. The server-side `Term` does not see the old output (its queries,
    /// titles and bells belong to a process that is gone). A log that cannot be opened is
    /// skipped (logged).
    pub fn attach_log(&self, path: &std::path::Path) {
        self.attach_log_capped(path, LOG_CAP);
    }

    fn attach_log_capped(&self, path: &std::path::Path, cap: usize) {
        let (log, kept) = match OutputLog::open(path, cap) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("session {}: output log {}: {e}", self.session, path.display());
                return;
            }
        };
        let (end, size) = {
            let mut ring = self.ring.lock().unwrap();
            if ring.end() == 0 && !kept.is_empty() {
                ring.push(&kept);
                self.restored.store(true, Ordering::Release);
            }
            *self.log.lock().unwrap() = Some(log);
            (ring.end(), ring.size_at(ring.end()))
        };
        // The session keeps its size across server restarts: the last size marker of the
        // restored output (the marker is in the ring already; the process starts at it).
        if let Some((cols, rows)) = size {
            *self.size.lock().unwrap() = (cols, rows);
            self.core
                .lock()
                .unwrap()
                .term
                .resize(TermSize::new(cols as usize, rows as usize));
        }
        self.end_tx.send_replace(end);
    }

    /// Stop writing the output log (closes the file, e.g. before the session's folder is
    /// removed).
    pub fn detach_log(&self) {
        let _ring = self.ring.lock().unwrap();
        *self.log.lock().unwrap() = None;
    }

    /// The visible screen as text, one string per row (trailing blanks trimmed), for screen
    /// rules (`meninx_agents::screen`).
    pub fn screen_text(&self) -> Vec<String> {
        use alacritty_terminal::grid::Dimensions;
        let core = self.core.lock().unwrap();
        let rows = core.term.grid().screen_lines() as i32;
        (0..rows).map(|r| row_text(&core.term, r)).collect()
    }

    /// The rows that scrolled off above the screen (oldest first, at most the last `max`), and
    /// how many are kept in all. Empty unless made [`TermHost::with_scrollback`].
    pub fn history_text(&self, max: usize) -> (Vec<String>, usize) {
        use alacritty_terminal::grid::Dimensions;
        let core = self.core.lock().unwrap();
        let total = core.term.grid().history_size();
        let n = total.min(max) as i32;
        ((-n..0).map(|r| row_text(&core.term, r)).collect(), total)
    }

    /// Cursor keys are in application mode (`ESC[?1h`): arrows send `ESC O A` instead of
    /// `ESC [ A`.
    pub fn app_cursor(&self) -> bool {
        self.core
            .lock()
            .unwrap()
            .term
            .mode()
            .contains(alacritty_terminal::term::TermMode::APP_CURSOR)
    }

    /// Write to the process' input.
    pub fn write(&self, bytes: Vec<u8>) -> Result<(), ProtoError> {
        match self.input.lock().unwrap().as_ref() {
            Some((_, tx)) => tx
                .send(bytes)
                .map_err(|_| ProtoError::new("session-not-running").arg("id", &self.session)),
            None => Err(ProtoError::new("session-not-running").arg("id", &self.session)),
        }
    }

    /// The program has bracketed paste on (`ESC[?2004h`): a TUI waiting at its input.
    pub fn bracketed_paste(&self) -> bool {
        self.core
            .lock()
            .unwrap()
            .term
            .mode()
            .contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE)
    }

    /// Resize the server-side Term and the PTY (the most recent caller wins).
    pub fn resize(&self, cols: u16, rows: u16) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        {
            let mut s = self.size.lock().unwrap();
            if *s == (cols, rows) {
                return;
            }
            *s = (cols, rows);
        }
        {
            // The Term resizes at the stream position of the marker: clients resize there too.
            let mut core = self.core.lock().unwrap();
            core.term
                .resize(TermSize::new(cols as usize, rows as usize));
            self.push_marker(cols, rows);
        }
        // The PTY follows on the process' `size` thread (`start`): `ResizePseudoConsole` talks
        // to conhost and waits when it does not answer. Called here it held the `proc` lock that
        // `kill`, `is_running` (the session list) and server stop need, on the connection's
        // request loop (`conn.rs`, `TermResize`).
        if let Some(p) = self.proc.lock().unwrap().as_ref() {
            let _ = p.resize_tx.send((cols, rows));
        }
    }

    /// Start a process: `spawn` runs under the host's process lock (so concurrent starts
    /// cannot both spawn). Fails with `session-running` if a process is running.
    pub fn start(
        self: &Arc<Self>,
        spawn: impl FnOnce(u16, u16) -> Result<PtyChild, ProtoError>,
    ) -> Result<(), ProtoError> {
        let mut proc = self.proc.lock().unwrap();
        if proc.is_some() {
            return Err(ProtoError::new("session-running").arg("id", &self.session));
        }
        // Output restored from an earlier server ends here: reset the modes the old process left
        // and push its screen into the scrollback before the new one draws.
        if self.restored.swap(false, Ordering::AcqRel) {
            self.ingest(RESUME_TRAILER);
        }
        let (cols, rows) = self.size();
        // The size the new process draws for, for replays from here on.
        {
            let _core = self.core.lock().unwrap();
            self.push_marker(cols, rows);
        }
        let PtyChild {
            mut reader,
            mut writer,
            master,
            mut child,
        } = spawn(cols, rows)?;
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.stopping.store(false, Ordering::Release);
        let pid = child.process_id();
        let killer = child.clone_killer();
        let master = Arc::new(Mutex::new(Some(master)));

        // Input: one writer thread, so neither clients nor query replies ever block on the PTY.
        let (tx, rx) = std_mpsc::channel::<Vec<u8>>();
        *self.input.lock().unwrap() = Some((generation, tx));
        let name = |what: &str| format!("pty-{what}-{}-{generation}", self.session);
        let spawn_thread = |n: String, f: Box<dyn FnOnce() + Send>| {
            std::thread::Builder::new()
                .name(n)
                .spawn(f)
                .map(|_| ())
                .map_err(ProtoError::internal)
        };
        spawn_thread(
            name("in"),
            Box::new(move || {
                while let Ok(b) = rx.recv() {
                    if writer.write_all(&b).and_then(|_| writer.flush()).is_err() {
                        break;
                    }
                }
            }),
        )?;

        // Size: one thread per process applies the newest size asked for (older ones still
        // queued are skipped). It ends when `Proc` (the sender) goes, at the process' end.
        let (resize_tx, resize_rx) = std_mpsc::channel::<(u16, u16)>();
        {
            let master = master.clone();
            spawn_thread(
                name("size"),
                Box::new(move || {
                    while let Ok(mut size) = resize_rx.recv() {
                        while let Ok(newer) = resize_rx.try_recv() {
                            size = newer;
                        }
                        let (cols, rows) = size;
                        if let Some(m) = master.lock().unwrap().as_ref() {
                            let _ = m.resize(PtySize {
                                rows,
                                cols,
                                pixel_width: 0,
                                pixel_height: 0,
                            });
                        }
                    }
                }),
            )?;
        }

        let reader_done = Arc::new(AtomicBool::new(false));
        {
            let host = self.clone();
            let reader_done = reader_done.clone();
            spawn_thread(
                name("out"),
                Box::new(move || {
                    let mut buf = vec![0u8; 64 * 1024];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => host.ingest(&buf[..n]),
                        }
                    }
                    reader_done.store(true, Ordering::Release);
                }),
            )?;
        }

        // Waiter: child exit -> close the pseudoconsole (ConPTY keeps the output pipe open
        // until then) -> let the reader drain -> state change.
        {
            let host = self.clone();
            let master = master.clone();
            spawn_thread(
                name("wait"),
                Box::new(move || {
                    let code = child.wait().ok().map(|s| s.exit_code());
                    std::thread::sleep(Duration::from_millis(50));
                    drop(master.lock().unwrap().take());
                    let t = Instant::now();
                    while !reader_done.load(Ordering::Acquire)
                        && t.elapsed() < Duration::from_secs(2)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    host.finish(generation, code);
                }),
            )?;
        }

        *proc = Some(Proc {
            generation,
            resize_tx,
            killer,
            pid,
        });
        drop(proc);
        self.set_state(SessionState::Running);
        Ok(())
    }

    fn finish(&self, generation: u64, code: Option<u32>) {
        {
            let mut proc = self.proc.lock().unwrap();
            if proc.as_ref().is_some_and(|p| p.generation == generation) {
                *proc = None;
            }
        }
        {
            let mut input = self.input.lock().unwrap();
            if input.as_ref().is_some_and(|(g, _)| *g == generation) {
                *input = None;
            }
        }
        // The terminal outlives the process: undo the modes it left on (see `MODE_RESET`),
        // unless a newer process already runs.
        if self.proc.lock().unwrap().is_none() {
            self.ingest(MODE_RESET);
        }
        let state = if self.stopping.load(Ordering::Acquire) {
            SessionState::Stopped
        } else {
            SessionState::Exited(code)
        };
        self.set_state(state);
    }

    fn set_state(&self, state: SessionState) {
        self.state_tx.send_replace(state);
        let _ = self.events.send(Notify::State {
            session: self.session.clone(),
            state,
        });
    }

    /// Kill the process (state becomes `Stopped` once it is gone). No-op if not running.
    pub fn kill(&self) {
        if let Some(p) = self.proc.lock().unwrap().as_mut() {
            self.stopping.store(true, Ordering::Release);
            let _ = p.killer.kill();
        }
    }

    /// Kill and wait until the process is gone (up to `timeout`). True if it stopped.
    pub async fn stop(&self, timeout: Duration) -> bool {
        self.kill();
        let mut rx = self.subscribe_state();
        let done = tokio::time::timeout(timeout, async {
            loop {
                if !self.is_running() {
                    return;
                }
                if rx.changed().await.is_err() {
                    return;
                }
            }
        })
        .await;
        done.is_ok() && !self.is_running()
    }

    #[cfg(test)]
    pub(crate) fn set_test_input(&self, tx: std_mpsc::Sender<Vec<u8>>) {
        *self.input.lock().unwrap() = Some((u64::MAX, tx));
    }
}

impl Drop for TermHost {
    fn drop(&mut self) {
        if let Some(p) = self.proc.get_mut().unwrap().as_mut() {
            let _ = p.killer.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host made after a server restart takes the session's size from its restored output.
    #[test]
    fn restored_log_keeps_the_size() {
        let d = crate::jail::testutil::tmp("restored-size");
        let path = d.join("output.log");
        {
            let (ev, _rx) = broadcast::channel(16);
            let host = TermHost::with_capacity("s1", 120, 30, ev, 1 << 20);
            host.attach_log(&path);
            host.ingest(b"hello");
            host.resize(93, 68);
            host.ingest(b" world");
            host.detach_log();
        }
        let (ev, _rx) = broadcast::channel(16);
        let host = TermHost::with_capacity("s1", 120, 30, ev, 1 << 20);
        host.attach_log(&path);
        assert_eq!(host.size(), (93, 68));
        use alacritty_terminal::grid::Dimensions;
        assert_eq!(host.core.lock().unwrap().term.columns(), 93);
    }

    /// A process that ends leaves no modes behind: the next one (a restart, a handoff) starts
    /// on the primary screen without mouse reporting.
    #[test]
    fn process_end_resets_modes() {
        use alacritty_terminal::term::TermMode;
        let (ev, _ev_rx) = broadcast::channel(16);
        let host = TermHost::with_capacity("s1", 20, 5, ev, 1 << 20);
        // A fullscreen TUI: alternate screen, mouse reporting.
        host.ingest(b"\x1b[?1049h\x1b[?1000h\x1b[?1003h\x1b[?1006h\x1b[?2004h");
        let mode = |h: &TermHost| *h.core.lock().unwrap().term.mode();
        assert!(mode(&host).contains(TermMode::ALT_SCREEN | TermMode::MOUSE_MOTION));
        host.finish(1, Some(1));
        let m = mode(&host);
        assert!(!m.intersects(TermMode::ALT_SCREEN | TermMode::MOUSE_MODE | TermMode::SGR_MOUSE | TermMode::BRACKETED_PASTE), "{m:?}");
        // Clients replaying the stream get the reset too.
        assert!(host.read(0, 1 << 20).bytes.ends_with(MODE_RESET));
    }

    /// A resize puts a size marker into the ring where the Term changed size, and only when the
    /// size changes. Output on both sides of it, read by a client that follows the markers,
    /// gives the server's screen.
    #[test]
    fn resize_marks_the_stream() {
        use meninx_proto::term::{MarkerAt, marker_at, size_marker};
        let (ev, _ev_rx) = broadcast::channel(16);
        let host = TermHost::with_capacity("s1", 20, 8, ev, 1 << 20);
        // Absolute rows, like ConPTY: the status line sits on the last row.
        host.ingest(b"\x1b[1;1Hhead\x1b[8;1Hstatus 8");
        host.resize(20, 8);
        assert_eq!(host.end(), host.read(0, 1 << 20).bytes.len() as u64);
        let before = host.end();
        host.resize(20, 5);
        let r = host.read(before, 100);
        assert_eq!(marker_at(&r.bytes), MarkerAt::Size(20, 5, size_marker(20, 5).len()));
        host.ingest(b"\x1b[2J\x1b[1;1Hnew\x1b[5;1Hstatus 5");
        let all = host.read(0, 1 << 20).bytes;
        let mut client = meninx_term_like(20, 8);
        client.feed(&all);
        assert_eq!(client.rows(), host.screen_text());
    }

    /// Minimal stand-in for the app's model: an alacritty Term that resizes at size markers.
    struct ClientTerm {
        term: Term<alacritty_terminal::event::VoidListener>,
        parser: Processor,
    }

    fn meninx_term_like(cols: usize, rows: usize) -> ClientTerm {
        ClientTerm {
            term: Term::new(
                AlacConfig::default(),
                &TermSize::new(cols, rows),
                alacritty_terminal::event::VoidListener,
            ),
            parser: Processor::new(),
        }
    }

    impl ClientTerm {
        fn feed(&mut self, bytes: &[u8]) {
            let mut seg = 0;
            for (at, c, r, len) in meninx_proto::term::size_markers(bytes) {
                self.parser.advance(&mut self.term, &bytes[seg..at]);
                self.term.resize(TermSize::new(c as usize, r as usize));
                seg = at + len;
            }
            self.parser.advance(&mut self.term, &bytes[seg..]);
        }

        fn rows(&self) -> Vec<String> {
            use alacritty_terminal::grid::Dimensions;
            let g = self.term.grid();
            (0..g.screen_lines() as i32)
                .map(|r| {
                    let s: String = (0..g.columns())
                        .map(|c| &g[alacritty_terminal::index::Line(r)][alacritty_terminal::index::Column(c)])
                        .filter(|c| !c.flags.contains(alacritty_terminal::term::cell::Flags::WIDE_CHAR_SPACER))
                        .map(|c| c.c)
                        .collect();
                    s.trim_end().to_owned()
                })
                .collect()
        }
    }

    /// A client that replays a ring whose start was dropped (mode switches included) ends with
    /// the server's screen and modes: ring bytes up to the snapshot, the snapshot, then the
    /// ring after it, including a synchronized update that was still open.
    #[test]
    fn replay_snapshot_restores_dropped_modes_and_screen() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::grid::Dimensions;
        let (ev, _ev_rx) = broadcast::channel(16);
        let host = TermHost::with_capacity("s1", 40, 6, ev, 4096);
        assert!(host.replay_snapshot(0).is_none(), "nothing dropped yet");
        host.ingest(b"\x1b[?1000h\x1b[?1006h\x1b[?2004h");
        for i in 0..400 {
            host.ingest(format!("line {i} \u{1b}[1A\u{1b}[2K\u{1b}[1B\r\n").as_bytes());
        }
        // An open synchronized frame (Ink-like: up, erase, redraw).
        host.ingest("\u{1b}[?2026h\u{1b}[2A\u{1b}[2K?곹깭 7m".as_bytes());
        let start = host.read(0, 0).offset;
        assert!(start > 0);
        let (at, snap) = host.replay_snapshot(start).expect("snapshot");
        let end = host.end();

        let mut term = Term::new(
            AlacConfig::default(),
            &TermSize::new(40, 6),
            VoidListener,
        );
        let mut p: Processor = Processor::new();
        p.advance(&mut term, &host.read(start, (at - start) as usize).bytes);
        p.advance(&mut term, &snap);
        let after = at + snap.len() as u64;
        p.advance(&mut term, &host.read(after, (end - after) as usize).bytes);
        // The frame ends.
        host.ingest(b" done\x1b[?2026l");
        p.advance(&mut term, b" done\x1b[?2026l");

        let rows: Vec<String> = (0..term.screen_lines() as i32)
            .map(|r| {
                let g = term.grid();
                let s: String = (0..g.columns())
                    .map(|c| &g[alacritty_terminal::index::Line(r)][alacritty_terminal::index::Column(c)])
                    .filter(|c| !c.flags.contains(alacritty_terminal::term::cell::Flags::WIDE_CHAR_SPACER))
                    .map(|c| c.c)
                    .collect();
                s.trim_end().to_owned()
            })
            .collect();
        assert_eq!(rows, host.screen_text());
        use alacritty_terminal::term::TermMode;
        assert!(term.mode().contains(TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE | TermMode::BRACKETED_PASTE));
        let server = host.core.lock().unwrap().term.grid().cursor.point;
        assert_eq!(term.grid().cursor.point, server);
    }

    #[test]
    fn answers_queries_without_a_client() {
        let (ev, mut ev_rx) = broadcast::channel(16);
        let host = TermHost::with_capacity("s1", 80, 24, ev, 1024);
        let (tx, rx) = std_mpsc::channel();
        host.set_test_input(tx);
        host.ingest(b"ab\x1b[6n");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[1;3R");
        host.ingest(b"\x1b[c");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[?6c");
        host.ingest(b"\x1b]11;?\x07");
        let reply = String::from_utf8(rx.try_recv().unwrap()).unwrap();
        assert!(reply.starts_with("\x1b]11;rgb:2626/2828/2d2d"), "{reply:?}");
        host.ingest(b"\x1b]0;hello\x07\x07");
        assert_eq!(host.title(), "hello");
        assert_eq!(
            ev_rx.try_recv().unwrap(),
            Notify::Title {
                session: "s1".into(),
                title: "hello".into()
            }
        );
        assert_eq!(
            ev_rx.try_recv().unwrap(),
            Notify::Bell {
                session: "s1".into()
            }
        );
        // Everything (queries included) is in the ring, offsets monotonic.
        let r = host.read(0, 100);
        assert_eq!(&r.bytes[..6], b"ab\x1b[6n");
        assert_eq!(host.end(), r.bytes.len() as u64);
        // Resize is reflected in the size report.
        host.resize(100, 40);
        host.ingest(b"\x1b[18t");
        assert_eq!(rx.try_recv().unwrap(), b"\x1b[8;40;100t");
    }

    #[test]
    fn write_without_process_fails() {
        let (ev, _) = broadcast::channel(4);
        let host = TermHost::new("s2", 80, 24, ev);
        assert_eq!(
            host.write(b"x".to_vec()).unwrap_err().id,
            "session-not-running"
        );
        assert_eq!(host.state(), SessionState::Stopped);
    }

    #[test]
    fn output_log_is_restored_into_the_ring() {
        let dir = std::env::temp_dir().join(format!("meninx-pty-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("output.log");
        let (ev, _) = broadcast::channel(16);
        let old = TermHost::new("s3", 80, 24, ev);
        old.attach_log(&path);
        assert!(!old.restored.load(Ordering::Acquire), "nothing to restore");
        old.ingest(b"line 1\r\nline 2\x07\r\n");
        drop(old);
        // A later server: the old output is in the ring for clients to replay, the server-side
        // Term did not see it (no bell / title again), and the next start writes the trailer.
        let (ev, mut ev_rx) = broadcast::channel(16);
        let new = TermHost::new("s3", 80, 24, ev);
        new.attach_log(&path);
        assert_eq!(new.read(0, 100).bytes, b"line 1\r\nline 2\x07\r\n");
        assert!(new.restored.load(Ordering::Acquire));
        assert!(ev_rx.try_recv().is_err());
        assert_eq!(new.screen_text()[0], "");
        new.ingest(b"more");
        new.detach_log();
        new.ingest(b" not logged");
        assert_eq!(std::fs::read(&path).unwrap(), b"line 1\r\nline 2\x07\r\nmore");
        drop(new);
        // A smaller cap keeps the tail from a line start.
        let (ev, _) = broadcast::channel(16);
        let small = TermHost::new("s3", 80, 24, ev);
        small.attach_log_capped(&path, 12);
        assert_eq!(small.read(0, 100).bytes, b"more");
        drop(small);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trailer_leaves_a_clean_screen_and_default_modes() {
        use alacritty_terminal::term::TermMode;
        let (ev, _) = broadcast::channel(16);
        let host = TermHost::new("s4", 80, 24, ev);
        host.ingest(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?1h\x1b[5;10ralt");
        // The old output may end inside a sequence.
        host.ingest(b"\x1b]0;unterminated");
        host.ingest(RESUME_TRAILER);
        let mode = *host.core.lock().unwrap().term.mode();
        assert!(
            !mode.intersects(
                TermMode::ALT_SCREEN
                    | TermMode::MOUSE_MODE
                    | TermMode::SGR_MOUSE
                    | TermMode::BRACKETED_PASTE
                    | TermMode::APP_CURSOR
            ),
            "{mode:?}"
        );
        assert!(
            host.screen_text().iter().all(String::is_empty),
            "{:?}",
            host.screen_text()
        );
        let core = host.core.lock().unwrap();
        let cursor = core.term.grid().cursor.point;
        assert_eq!((cursor.line.0, cursor.column.0), (0, 0));
    }
}
