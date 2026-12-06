//! Start-up and steady-state timeline written as JSON lines (`--timeline PATH`).
//!
//! Every line has `t_ms` (milliseconds since [`start`]) and `event`. Lifecycle [`StatusEvent`]s
//! (wasm ready, first frame, …), selected engine log lines (`STYX …` from the benchmark place)
//! and the effective frame-rate flags are written as they happen; a `tick` line every second
//! summarises frame times, shader/pipeline compiles, VFS asset reads and HTTP fetches over that
//! second. At exit [`finish`] appends the per-import timing table when `--import-timing` is on.
//!
//! When disabled (the default) every hook is a single relaxed atomic load.
//!
//! [`StatusEvent`]: crate::status::StatusEvent

use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::runtime::Runtime;

static ON: AtomicBool = AtomicBool::new(false);
static START: OnceLock<Instant> = OnceLock::new();
static OUT: Mutex<Option<BufWriter<File>>> = Mutex::new(None);
static FRAMES: Mutex<FrameWindow> = Mutex::new(FrameWindow::new());

static VFS_READS: AtomicU64 = AtomicU64::new(0);
static VFS_MISSES: AtomicU64 = AtomicU64::new(0);
static VFS_BYTES: AtomicU64 = AtomicU64::new(0);
static VFS_BLOCKED_US: AtomicU64 = AtomicU64::new(0);
static HTTP_STARTED: AtomicU64 = AtomicU64::new(0);
static HTTP_DONE: AtomicU64 = AtomicU64::new(0);
static HTTP_BYTES: AtomicU64 = AtomicU64::new(0);

/// Frame durations presented since the last tick.
#[derive(Debug)]
struct FrameWindow {
    last: Option<Instant>,
    durations_ms: Vec<f32>,
}

impl FrameWindow {
    const fn new() -> Self {
        Self {
            last: None,
            durations_ms: Vec::new(),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the timeline is being recorded.
#[inline]
#[must_use]
pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

fn t_ms() -> f64 {
    START
        .get()
        .map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0)
}

fn write(mut line: Value) {
    if let Value::Object(map) = &mut line {
        // Round to 0.1 ms; `t_ms` goes first for readability.
        let mut out = serde_json::Map::new();
        out.insert("t_ms".into(), json!((t_ms() * 10.0).round() / 10.0));
        out.append(map);
        line = Value::Object(out);
    }
    let mut guard = lock(&OUT);
    if let Some(w) = guard.as_mut() {
        let _ = serde_json::to_writer(&mut *w, &line);
        let _ = w.write_all(b"\n");
        let _ = w.flush();
    }
}

/// Start recording to `path` (truncated). Call as early as possible: `t_ms` counts from here.
pub fn start(path: &Path) -> std::io::Result<()> {
    let file = File::create(path)?;
    let _ = START.set(Instant::now());
    *lock(&OUT) = Some(BufWriter::new(file));
    ON.store(true, Ordering::SeqCst);
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    write(json!({
        "event": "start",
        "pid": std::process::id(),
        "unix_ms": unix_ms,
        "host_version": env!("CARGO_PKG_VERSION"),
    }));
    std::thread::Builder::new()
        .name("charon-timeline".into())
        .spawn(ticker)?;
    Ok(())
}

/// Record a named event with extra fields (an object, or `Value::Null` for none).
pub fn mark(event: &str, fields: Value) {
    if !enabled() {
        return;
    }
    let mut line = json!({ "event": event });
    if let (Value::Object(dst), Value::Object(src)) = (&mut line, fields) {
        dst.extend(src);
    }
    write(line);
}

/// Record a lifecycle status event (progress-style events are summarised in ticks instead).
pub(crate) fn status(event: &Value) {
    if !enabled() {
        return;
    }
    let name = event["event"].as_str().unwrap_or("");
    if matches!(
        name,
        "downloading" | "shader_compiled" | "pipeline_compiled"
    ) {
        return;
    }
    write(event.clone());
}

/// Record an engine log line when it is one the timeline keeps (benchmark-place `STYX` lines).
pub(crate) fn engine_log(line: &str) {
    if !enabled() {
        return;
    }
    if let Some(data) = styx_payload(line) {
        mark("styx", json!({ "data": data }));
    }
}

/// The payload of a `STYX {json}` line. Luau `print()` reaches the log with the engine's FLog
/// prefix (`… [FLog::CreatorOutput] STYX {…}`), so the marker may be anywhere in the line.
/// Unparseable payloads are kept as a string.
fn styx_payload(line: &str) -> Option<Value> {
    let at = line.find("STYX ")?;
    let payload = &line[at + 5..];
    Some(
        serde_json::from_str::<Value>(payload.trim())
            .unwrap_or_else(|_| Value::String(payload.to_owned())),
    )
}

/// Record a presented frame.
pub(crate) fn frame() {
    if !enabled() {
        return;
    }
    let now = Instant::now();
    let mut w = lock(&FRAMES);
    if let Some(prev) = w.last {
        w.durations_ms.push((now - prev).as_secs_f32() * 1000.0);
    }
    w.last = Some(now);
}

/// Record a synchronous VFS asset read (`js_fetch_file`).
pub(crate) fn vfs_read(miss: bool, bytes: usize, blocked: Duration) {
    if !enabled() {
        return;
    }
    VFS_READS.fetch_add(1, Ordering::Relaxed);
    if miss {
        VFS_MISSES.fetch_add(1, Ordering::Relaxed);
    }
    VFS_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    VFS_BLOCKED_US.fetch_add(
        u64::try_from(blocked.as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
}

/// Record an `emscripten_fetch` request starting.
pub(crate) fn http_started() {
    if enabled() {
        HTTP_STARTED.fetch_add(1, Ordering::Relaxed);
    }
}

/// Record an `emscripten_fetch` request completing with `bytes` of body.
pub(crate) fn http_done(bytes: usize) {
    if enabled() {
        HTTP_DONE.fetch_add(1, Ordering::Relaxed);
        HTTP_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

/// Frame-time summary of one tick: `(frames, avg, p50, p99, max)` in milliseconds.
fn summarize(durations_ms: &mut [f32]) -> (usize, f32, f32, f32, f32) {
    let n = durations_ms.len();
    if n == 0 {
        return (0, 0.0, 0.0, 0.0, 0.0);
    }
    durations_ms.sort_by(f32::total_cmp);
    #[expect(clippy::cast_precision_loss, reason = "frame counts are small")]
    let avg = durations_ms.iter().sum::<f32>() / n as f32;
    let at = |q: usize| durations_ms[((n - 1) * q).div_ceil(100)];
    (n, avg, at(50), at(99), durations_ms[n - 1])
}

fn round2(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

fn ticker() {
    let mut prev_shaders = 0;
    let mut prev_pipelines = 0;
    let mut last = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let mut durations = std::mem::take(&mut lock(&FRAMES).durations_ms);
        let secs = last.elapsed().as_secs_f64();
        last = Instant::now();
        let (frames, avg, p50, p99, max) = summarize(&mut durations);
        let (shaders, pipelines) = crate::status::compiled_totals();
        #[expect(clippy::cast_precision_loss, reason = "frame counts are small")]
        let fps = frames as f64 / secs;
        write(json!({
            "event": "tick",
            "frames": frames,
            "fps": (fps * 10.0).round() / 10.0,
            "avg_ms": round2(avg),
            "p50_ms": round2(p50),
            "p99_ms": round2(p99),
            "max_ms": round2(max),
            "shaders": shaders - prev_shaders,
            "pipelines": pipelines - prev_pipelines,
            "vfs_reads": VFS_READS.swap(0, Ordering::Relaxed),
            "vfs_misses": VFS_MISSES.swap(0, Ordering::Relaxed),
            "vfs_bytes": VFS_BYTES.swap(0, Ordering::Relaxed),
            "vfs_blocked_ms": VFS_BLOCKED_US.swap(0, Ordering::Relaxed) / 1000,
            "http_started": HTTP_STARTED.swap(0, Ordering::Relaxed),
            "http_done": HTTP_DONE.swap(0, Ordering::Relaxed),
            "http_bytes": HTTP_BYTES.swap(0, Ordering::Relaxed),
            "rss_mib": rss_mib(),
        }));
        prev_shaders = shaders;
        prev_pipelines = pipelines;
    }
}

fn rss_mib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kib: u64 = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kib / 1024)
}

/// Write the closing `end` event (with the import timing table when `--import-timing` is on).
pub fn finish(rt: &Runtime) {
    if !enabled() {
        return;
    }
    let mut fields = json!({ "uptime_ms": rt.started.elapsed().as_millis() });
    if rt.stats.timing() {
        fields["imports"] = rt.stats.timings_json();
    }
    mark("end", fields);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_reports_percentiles() {
        let mut d: Vec<f32> = (1..=100).map(|i| i as f32).collect();
        let (n, avg, p50, p99, max) = summarize(&mut d);
        assert_eq!(n, 100);
        assert!((avg - 50.5).abs() < 1e-3);
        assert!((p50 - 51.0).abs() < 1e-3);
        assert!((p99 - 100.0).abs() < 1e-3);
        assert!((max - 100.0).abs() < 1e-3);
        assert_eq!(summarize(&mut []).0, 0);
    }

    #[test]
    fn styx_payload_from_print_output() {
        // Format of a game script's print() as the web client logs it.
        let line = r#"[6] 2026-12-06T19:19:24.549Z,5.549686,1dcfe28,6,Info [FLog::CreatorOutput] STYX {"event":"done","t":1.5}"#;
        let v = styx_payload(line).unwrap();
        assert_eq!(v["event"], "done");
        assert_eq!(styx_payload("[FLog::CreatorOutput] hello"), None);
        assert_eq!(
            styx_payload("STYX not json"),
            Some(Value::String("not json".into()))
        );
    }
}
