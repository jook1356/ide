//! App script: scroll smoothness of a browser tab (`MENINX_APP_SCRIPT_ONLY=scroll`, windowed with
//! `MENINX_BROWSER_WINDOWED=1`, off-screen with `=0`; `docs/windowed-browser.md`, "Scrolling").
//! A long page is scrolled without OS input: CDP `Input.dispatchMouseEvent` wheel events (one
//! every 16 ms, as a wheel or touchpad sends them) and `window.scrollBy` in every animation
//! frame. Measured per run: the page's `requestAnimationFrame` intervals (frames, percentiles,
//! frames missed against the idle interval), Chromium's own frame trace (`Tracing`, the
//! compositor's `PipelineReporter` / `DrawFrame` events: frames presented and dropped), CDP
//! `Performance.getMetrics` deltas, and the app's work meanwhile (`windowed_counters`: iced draw
//! passes, placement tasks and Win32 calls on the browser window). Results go to `script.log`
//! (`scroll ...` lines); the checks only require that each measurement ran. A child module of
//! `script.rs`: it uses the script's helpers.

use super::*;
use super::browser_steps::BStep;
use crate::pc::Pc;
use serde_json::{Value, json};
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub(super) enum SStep {
    /// Write the long page (`scroll-page.html`); `$URL` is its address.
    WritePage,
    /// The shown browser tab exists (windowed or not).
    WaitTab(u64),
    /// Run one measurement on a helper thread (`wheel`, `scrollBy`, `idle`); `n` rounds.
    Bench(&'static str, u32),
    /// Wait for the measurement and log its results.
    WaitBench(u64),
}

const PAGE_HEAD: &str = r#"<!doctype html><meta charset="utf-8"><title>scroll page</title>
<style>body{font:15px/1.5 "Segoe UI","Malgun Gothic",sans-serif;margin:0;background:#fafafa}
header{position:sticky;top:0;background:#234;color:#fff;padding:10px 16px;z-index:2}
section{margin:12px 16px;padding:12px;background:#fff;border:1px solid #ddd;border-radius:6px;box-shadow:0 1px 3px #0002}
section:nth-child(3n){background:#eef6ff}.tag{display:inline-block;padding:2px 8px;margin:2px;border-radius:10px;background:#dde}
table{border-collapse:collapse;width:100%}td{border:1px solid #ccc;padding:3px 6px}</style>
<header>scroll page (a long document: text, tables, shadows, a sticky header)</header>"#;

fn page() -> String {
    let mut s = String::from(PAGE_HEAD);
    for i in 0..400 {
        s.push_str(&format!(
            "<section><h3>Section {i}</h3><p>Lorem ipsum dolor sit amet, consectetur adipiscing elit. 한글 문장도 섞어서 \
             줄바꿈과 글꼴 그리기를 확인해요. Sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. {i}</p>\
             <span class=tag>tag {i}</span><span class=tag>item</span><span class=tag>scroll</span>"
        ));
        if i % 5 == 0 {
            s.push_str("<table>");
            for r in 0..4 {
                s.push_str(&format!("<tr><td>{i}.{r}</td><td>cell</td><td>value {}</td><td>more text in the row</td></tr>", i * r));
            }
            s.push_str("</table>");
        }
        s.push_str("</section>");
    }
    s
}

/// The measurement's lines (`None`: running), set by the helper thread.
static RESULT: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// The JS recorder: rAF timestamps for `ms`, optionally scrolling by `step` px each frame.
fn recorder(ms: u32, step: u32) -> String {
    format!(
        "window.__bench = new Promise((res) => {{ const ts = []; let scrolls = 0; const on = () => scrolls++; \
         addEventListener('scroll', on); const y0 = scrollY; let t0 = null; \
         function f(t) {{ if (t0 === null) t0 = t; ts.push(t); if ({step} > 0) scrollBy(0, {step}); \
         if (t - t0 < {ms}) requestAnimationFrame(f); else {{ removeEventListener('scroll', on); \
         res(JSON.stringify({{ts, scrolls, dy: scrollY - y0, vis: document.visibilityState}})); }} }} \
         requestAnimationFrame(f); }}); 'started'"
    )
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    futures::executor::block_on(f)
}

fn eval(dt: &meninx_web::DevTools, expr: &str, wait: bool) -> Result<Value, String> {
    let p = json!({"expression": expr, "returnByValue": true, "awaitPromise": wait});
    let r = block(dt.call("Runtime.evaluate", p))?;
    Ok(r.pointer("/result/value").cloned().unwrap_or(Value::Null))
}

/// Interval statistics in ms: (count, mean, p50, p95, p99, max).
fn stats(d: &mut [f64]) -> (usize, f64, f64, f64, f64, f64) {
    if d.is_empty() {
        return (0, 0.0, 0.0, 0.0, 0.0, 0.0);
    }
    d.sort_by(|a, b| a.total_cmp(b));
    let q = |p: f64| d[((p * d.len() as f64) as usize).min(d.len() - 1)];
    (d.len(), d.iter().sum::<f64>() / d.len() as f64, q(0.5), q(0.95), q(0.99), d[d.len() - 1])
}

/// Frames missed in `intervals` against the frame interval `frame` (ms): an interval of about
/// two frames is one missed frame.
fn missed(intervals: &[f64], frame: f64) -> u64 {
    intervals.iter().map(|d| ((d / frame).round() as i64 - 1).max(0) as u64).sum()
}

/// The frame events of a trace (`Tracing.dataCollected` params), summarized.
fn trace_summary(events: &[(String, String)]) -> Vec<String> {
    let mut names: HashMap<String, u64> = HashMap::new();
    let mut states: HashMap<String, u64> = HashMap::new();
    let mut draw_ts: Vec<f64> = Vec::new();
    let mut n = 0u64;
    let mut first: Option<String> = None;
    for (method, params) in events {
        if method != "Tracing.dataCollected" {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(params) else { continue };
        for e in v.get("value").and_then(Value::as_array).into_iter().flatten() {
            n += 1;
            let name = e.get("name").and_then(Value::as_str).unwrap_or("");
            *names.entry(name.to_string()).or_default() += 1;
            if name == "PipelineReporter" && let Some(args) = e.get("args") {
                if first.is_none() {
                    first = Some(args.to_string().chars().take(400).collect::<String>());
                }
                let mut found = Vec::new();
                find_keys(args, &mut found);
                // Per frame source (the page's compositor, the browser window's UI compositor).
                let src = args.pointer("/frame_reporter/frame_source").or_else(|| args.pointer("/chrome_frame_reporter/frame_source")).map(|v| v.to_string()).unwrap_or_default();
                for f in found {
                    *states.entry(format!("{src}:{f}")).or_default() += 1;
                }
            }
            if name == "DrawFrame" && e.get("ph").and_then(Value::as_str) != Some("e")
                && let Some(ts) = e.get("ts").and_then(Value::as_f64)
            {
                draw_ts.push(ts / 1000.0);
            }
        }
    }
    let mut top: Vec<_> = names.into_iter().filter(|(k, _)| {
        ["DrawFrame", "BeginFrame", "DroppedFrame", "PipelineReporter", "Commit", "NeedsBeginFrameChanged", "BeginMainThreadFrame", "Display::DrawAndSwap", "Graphics.Pipeline", "Screenshot"]
            .contains(&k.as_str())
    }).collect();
    top.sort();
    draw_ts.sort_by(|a, b| a.total_cmp(b));
    let mut d: Vec<f64> = draw_ts.windows(2).map(|w| w[1] - w[0]).collect();
    let (c, mean, p50, p95, p99, max) = stats(&mut d);
    let mut st: Vec<_> = states.into_iter().collect();
    st.sort();
    vec![
        format!("trace: {n} events; frame events {top:?}"),
        format!("trace: PipelineReporter states {st:?}; first args {}", first.unwrap_or_default()),
        format!("trace: DrawFrame intervals n={c} mean={mean:.2} p50={p50:.2} p95={p95:.2} p99={p99:.2} max={max:.2} ms, missed vs 16.67 ms: {}", missed(&d, 1000.0 / 60.0)),
    ]
}

/// `state` / `frame_drop_reason` values anywhere in a trace event's args.
fn find_keys(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if (k == "state" || k == "frame_drop_reason") && x.is_string() {
                    out.push(format!("{k}={}", x.as_str().unwrap_or("")));
                } else {
                    find_keys(x, out);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| find_keys(x, out)),
        _ => {}
    }
}

/// One measurement (helper thread: it waits on CDP answers; the app thread keeps pumping).
fn bench(dt: meninx_web::DevTools, kind: &'static str, round: u32) -> Vec<String> {
    let mut out = Vec::new();
    let mut say = |s: String| out.push(format!("scroll {kind} #{round}: {s}"));
    // The idle frame interval first (the display's or CEF's frame rate).
    let _ = eval(&dt, "scrollTo(0, 0); 'top'", false);
    std::thread::sleep(Duration::from_millis(300));
    let _ = eval(&dt, &recorder(1000, 0), false);
    let idle = eval(&dt, "window.__bench", true).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    let ts = |s: &str| -> Vec<f64> {
        serde_json::from_str::<Value>(s).ok().and_then(|v| v.get("ts").cloned()).and_then(|t| serde_json::from_value(t).ok()).unwrap_or_default()
    };
    let idle_ts = ts(&idle);
    let mut idle_d: Vec<f64> = idle_ts.windows(2).map(|w| w[1] - w[0]).collect();
    let (_, _, frame, ..) = stats(&mut idle_d.clone());
    let frame = if frame > 1.0 { frame } else { 1000.0 / 60.0 };
    let (c, mean, p50, p95, ..) = stats(&mut idle_d);
    say(format!("idle rAF n={c} mean={mean:.2} p50={p50:.2} p95={p95:.2} ms -> frame interval {frame:.2} ms ({:.1} Hz)", 1000.0 / frame));
    let metrics = |dt: &meninx_web::DevTools| -> HashMap<String, f64> {
        block(dt.call("Performance.getMetrics", Value::Null))
            .ok()
            .and_then(|v| v.get("metrics").cloned())
            .and_then(|m| m.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|m| Some((m.get("name")?.as_str()?.to_string(), m.get("value")?.as_f64()?)))
            .collect()
    };
    let _ = block(dt.call("Performance.enable", Value::Null));
    let m0 = metrics(&dt);
    meninx_web::testing::collect_cdp_events(Some("Tracing."));
    let cats = "disabled-by-default-devtools.timeline.frame,benchmark,cc,viz,gpu";
    let started = block(dt.call("Tracing.start", json!({"categories": cats, "transferMode": "ReportEvents"})));
    if let Err(e) = &started {
        say(format!("Tracing.start failed: {e}"));
    }
    let c0 = meninx_web::testing::windowed_counters();
    let t0 = Instant::now();
    let (ms, step) = match kind {
        "scrollBy" | "scrollBy+redraw" => (3000, 6),
        _ => (3000, 0),
    };
    let _ = eval(&dt, &recorder(ms, step), false);
    if kind.starts_with("wheel") {
        // One wheel event every 16 ms (CDP: through the browser's input routing, the
        // compositor scrolls; no OS input), 100 px each.
        let mut next = Instant::now();
        while t0.elapsed() < Duration::from_millis(ms as u64 - 100) {
            let p = json!({"type": "mouseWheel", "x": 300, "y": 300, "deltaX": 0, "deltaY": 100, "pointerType": "mouse"});
            // Sent at once (posted to CEF's UI thread); the answer is not awaited.
            drop(dt.call("Input.dispatchMouseEvent", p));
            next += Duration::from_millis(16);
            if let Some(d) = next.checked_duration_since(Instant::now()) {
                std::thread::sleep(d);
            }
        }
    }
    let r = eval(&dt, "window.__bench", true).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    let c1 = meninx_web::testing::windowed_counters();

    let _ = block(dt.call("Tracing.end", Value::Null));
    let wait = Instant::now();
    while wait.elapsed() < Duration::from_secs(15) {
        if trace_done() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut events = std::mem::take(&mut *TAKEN.lock().unwrap());
    events.extend(meninx_web::testing::take_cdp_events());
    meninx_web::testing::collect_cdp_events(None);
    let m1 = metrics(&dt);
    let v: Value = serde_json::from_str(&r).unwrap_or(Value::Null);
    let rts = ts(&r);
    let mut d: Vec<f64> = rts.windows(2).map(|w| w[1] - w[0]).collect();
    let miss = missed(&d, frame);
    let (c, mean, p50, p95, p99, max) = stats(&mut d);
    let secs = t0.elapsed().as_secs_f64();
    say(format!(
        "rAF n={c} mean={mean:.2} p50={p50:.2} p95={p95:.2} p99={p99:.2} max={max:.2} ms, missed {miss} of {} expected frames ({:.1}%), scrolled {} px, {} scroll events, page {}",
        c + miss as usize,
        100.0 * miss as f64 / (c as f64 + miss as f64).max(1.0),
        v.get("dy").unwrap_or(&Value::Null),
        v.get("scrolls").unwrap_or(&Value::Null),
        v.get("vis").unwrap_or(&Value::Null),
    ));
    say(format!(
        "app over {secs:.1} s: page widget draws {} ({:.1}/s), host draw passes {}, placement tasks {}, SetWindowPos {}, SetWindowRgn {}, ShowWindow {}",
        c1.widget_draws - c0.widget_draws,
        (c1.widget_draws - c0.widget_draws) as f64 / secs,
        c1.host_frames - c0.host_frames,
        c1.posted - c0.posted,
        c1.place - c0.place,
        c1.region - c0.region,
        c1.show - c0.show,
    ));
    let delta = |k: &str| m1.get(k).copied().unwrap_or(0.0) - m0.get(k).copied().unwrap_or(0.0);
    say(format!(
        "metrics delta: TaskDuration {:.3} s, ScriptDuration {:.3} s, LayoutDuration {:.3} s, RecalcStyleDuration {:.3} s, LayoutCount {}",
        delta("TaskDuration"),
        delta("ScriptDuration"),
        delta("LayoutDuration"),
        delta("RecalcStyleDuration"),
        delta("LayoutCount"),
    ));
    for line in trace_summary(&events) {
        say(line);
    }
    out
}

/// The trace finished (`Tracing.tracingComplete` seen).
pub(super) fn trace_done() -> bool {
    // `take_cdp_events` empties the list: what is taken here is kept for `bench`.
    let ev = meninx_web::testing::take_cdp_events();
    let done = ev.iter().any(|(m, _)| m == "Tracing.tracingComplete");
    TAKEN.lock().unwrap().extend(ev);
    done
}

/// Events taken by [`trace_done`] while waiting.
static TAKEN: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

pub(super) fn steps_only() -> Vec<Step> {
    use BStep::{Call, Expect, SaveTab};
    use Step::*;
    let t = 20_000;
    let s = |x: SStep| Step::Scroll(x);
    let mut v = vec![
        Log("--- startup (scroll measurement only)"),
        SetLang(LanguagePref::Fixed(Lang::En)),
        WaitReady(30_000),
        MarkDaemon,
        EnsureRepo,
        GoPage(Page::Repos),
        RegisterTyped(Repo::Test),
        WaitRepoRegistered(Repo::Test, 15_000),
        GoPage(Page::Work),
        FillNew { repo: Repo::Test, provider: "shell", title: "scroll" },
        Submit,
        WaitCreated(90_000),
        MarkP2,
        WaitText(P2, ">", 15_000),
        s(SStep::WritePage),
        Step::Browser(Call(1, "meninx_browser_open", r#"{"url":"$URL"}"#)),
        Step::Browser(Expect(1, true, "\"tab\":\"tab-", t)),
        Step::Browser(SaveTab(1)),
        s(SStep::WaitTab(t)),
        Wait(3_000),
        Log("--- scroll measurements"),
    ];
    for round in 1..=3 {
        for kind in ["idle", "wheel", "scrollBy", "wheel+redraw", "scrollBy+redraw"] {
            v.push(s(SStep::Bench(kind, round)));
            v.push(s(SStep::WaitBench(60_000)));
            v.push(Wait(500));
        }
    }
    v.extend([
        GoPage(Page::Settings),
        AskStopServer,
        ConfirmStopServer,
        WaitDisconnected(15_000),
        WaitDaemonGone(10_000),
        Exit,
    ]);
    v
}

pub(super) fn run(_pc: &mut Pc, sc: &mut Script, app: &mut ServerApp, st: SStep, el: Duration) -> (bool, Task<Message>) {
    let next = match st {
        SStep::WritePage => {
            let data = std::env::var("MENINX_DATA_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
            let path = data.join("scroll-page.html");
            let r = std::fs::write(&path, page());
            let url = format!("file:///{}", path.display().to_string().replace('\\', "/").trim_start_matches('/'));
            sc.check(r.is_ok(), &format!("scroll page written to {url} ({r:?})"));
            super::browser_steps::set_url(url);
            true
        }
        SStep::WaitTab(ms) => {
            let view = app.shown_browser().and_then(|id| app.browser_view_of(id));
            match view {
                Some(v) if v.is_created() => {
                    sc.check(true, &format!("scroll tab created, windowed {}", v.is_windowed()));
                    true
                }
                _ if el > Duration::from_millis(ms) => {
                    sc.check(false, "timeout: no browser tab created");
                    true
                }
                _ => false,
            }
        }
        SStep::Bench(kind, round) => {
            let view = app.shown_browser().and_then(|id| app.browser_view_of(id));
            match view {
                Some(v) => {
                    *RESULT.lock().unwrap() = None;
                    TAKEN.lock().unwrap().clear();
                    let dt = v.devtools();
                    // `+redraw`: the app window redraws every frame meanwhile.
                    meninx_web::testing::force_redraws(&v, kind.ends_with("+redraw"));
                    std::thread::spawn(move || {
                        let lines = bench(dt, kind, round);
                        *RESULT.lock().unwrap() = Some(lines);
                    });
                }
                None => sc.check(false, "scroll: no browser tab shown"),
            }
            true
        }
        SStep::WaitBench(ms) => {
            if let Some(lines) = RESULT.lock().unwrap().take() {
                if let Some(v) = app.shown_browser().and_then(|id| app.browser_view_of(id)) {
                    meninx_web::testing::force_redraws(&v, false);
                }
                let ok = lines.iter().any(|l| l.contains("rAF n="));
                for l in &lines {
                    log(l);
                }
                sc.check(ok, "scroll measurement ran");
                true
            } else if el > Duration::from_millis(ms) {
                sc.check(false, "timeout: scroll measurement");
                true
            } else {
                false
            }
        }
    };
    (next, Task::none())
}
