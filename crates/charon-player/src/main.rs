//! charon-player: programmatic web client runner.
//!
//! Invoked by the `charon` desktop app, `just` recipes, or CI rather than directly by end users.
//! Stateless with respect to app data and credentials: every cache path and credential input must
//! be passed explicitly.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context as _;
use clap::{Parser, Subcommand};

mod script;
mod window;

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
#[expect(clippy::large_enum_variant, reason = "parsed once at start-up")]
enum Command {
    /// Print the compiled-engine cache file suffix (after `<version>-`): `<hash>.cwasm` for
    /// Wasmtime or `llvm-<key>.so` for LLVM (after falling back when LLVM is unusable).
    CompatHash {
        /// Backend to report for.
        #[arg(long, default_value = "llvm")]
        backend: charon_host::BackendKind,
    },
    /// Exit 0 if the LLVM backend can run here; otherwise print why and exit 1.
    LlvmCheck,
    /// Print the latest production `clientVersionUpload` string.
    LatestVersion,
    /// Summarise a downloaded `WebClient.fsindex.txt`.
    Fsindex {
        /// Path to the index file.
        path: PathBuf,
    },
    /// Boot the engine and join an experience.
    Run {
        /// Place id to join.
        #[arg(long)]
        place: Option<u64>,
        /// `launchData` for the join (`Player:GetJoinData().LaunchData` in game), e.g. the
        /// Styx benchmark place's `{"mode":"auto","scenes":["town"]}`. Needs `--place`.
        #[arg(long, requires = "place")]
        launch_data: Option<String>,
        /// Stop after this many seconds (default: run until the engine exits).
        #[arg(long)]
        seconds: Option<f64>,
        /// Client version (`version-...`); defaults to the current production build.
        #[arg(long)]
        client_version: Option<String>,
        /// Cache directory (required; `charon-player` does not assume a default app data folder).
        #[arg(long)]
        cache: PathBuf,
        /// File holding the `.ROBLOSECURITY` cookie (for `just` / CI; omitted = signed out).
        #[arg(long, conflicts_with = "cookie_stdin")]
        cookie_file: Option<PathBuf>,
        /// Read the `.ROBLOSECURITY` cookie from stdin until EOF (used by `charon`).
        #[arg(long, conflicts_with = "cookie_file")]
        cookie_stdin: bool,
        /// Only download and AOT-compile `WebClient.wasm` into `<cache>/compiled/`, then exit.
        #[arg(long)]
        compile_only: bool,
        /// Only compile and instantiate the engine, then exit (rung 1).
        #[arg(long)]
        instantiate_only: bool,
        /// Emit structured JSON-lines lifecycle events on stderr (used by `charon`).
        #[arg(long)]
        status_json: bool,
        /// Open a window and render with WebGPU (wgpu). Without it the engine runs headless.
        #[arg(long)]
        window: bool,
        /// With `--window`: save the presented frame to this PNG every ~2 s.
        #[arg(long)]
        screenshot: Option<PathBuf>,
        /// Scripted input, repeatable: `"<seconds> <action>"` with actions `move X Y`,
        /// `click X Y [button]`, `key CODE [hold-seconds]`, `down CODE`, `up CODE`,
        /// `wheel DY` (canvas pixels, DOM key codes like `KeyW`). Times count from start-up.
        #[arg(long = "input")]
        input: Vec<String>,
        /// Wasm linear memory cap in MiB (default: 4096 = 4 GiB).
        #[arg(long, default_value_t = 4096)]
        memory_mb: u32,
        /// Disable desktop-graphics `FFlag` overrides and use `WebClient`'s default mobile profile.
        #[arg(long)]
        no_desktop_graphics: bool,
        /// Extra `FFlag` overrides (`KEY=VALUE`), repeatable.
        #[arg(long = "fflag")]
        fflag: Vec<String>,
        /// The in-game Maximum Frame Rate, written to the engine's saved settings before launch,
        /// or `default` to leave the saved setting alone. The engine stops at 240 whatever the
        /// setting, and a fresh cache only takes it from its second launch.
        #[arg(long, default_value = "default", value_parser = parse_max_fps)]
        max_fps: MaxFps,
        /// Collect and print per-import hit counts at exit.
        #[arg(long)]
        stats: bool,
        /// Run a client build even if its ABI breaks against the verified baseline.
        #[arg(long)]
        allow_abi_drift: bool,
        /// With `--window`: draw an FPS / frame-time / memory stats HUD over the game.
        #[arg(long)]
        show_debug: bool,
        /// With `--window`: how frames are presented. `vsync` caps at the refresh rate (frame
        /// rates snap to refresh / n); `mailbox` and `immediate` are uncapped for benchmarks.
        #[arg(long, default_value = "vsync")]
        present_mode: charon_host::gpu::PresentMode,
        /// With `--window`: fixed, non-resizable window size in physical pixels (`WIDTHxHEIGHT`).
        #[arg(long, value_parser = parse_size)]
        window_size: Option<(u32, u32)>,
        /// Time every import call and print a table at exit (inclusive wall time, p50/p99/max).
        #[arg(long)]
        import_timing: bool,
        /// Write a JSON-lines start-up and per-second performance timeline to this file.
        #[arg(long)]
        timeline: Option<PathBuf>,
        /// Describe JIT-compiled wasm to external profilers: `perfmap` (`/tmp/perf-<pid>.map`
        /// for perf/samply) or `jitdump` (`perf inject --jit`; needs the `jitdump` feature).
        #[arg(long, default_value = "none")]
        wasm_profiler: charon_host::prof::WasmProfiler,
        /// Stream `tracing` spans to the Tracy profiler (needs the `tracy` feature).
        #[arg(long)]
        tracy: bool,
        /// Play silence (the engine's audio is still produced and consumed).
        #[arg(long)]
        mute: bool,
        /// Forward WebGPU debug group markers (`pushDebugGroup`/`popDebugGroup`) to `wgpu`.
        #[arg(long)]
        gpu_debug_groups: bool,
        /// Wasm execution backend: `llvm` (direct LLVM AOT, falls back to Wasmtime when LLVM
        /// isn't usable here) or `wasmtime` (Cranelift).
        #[arg(long, default_value = "llvm")]
        backend: charon_host::BackendKind,
    },
}

/// `--max-fps`: `None` for `default`.
#[derive(Debug, Clone, Copy)]
struct MaxFps(Option<u32>);

/// `default` (no override) or a frame rate of at least 1.
fn parse_max_fps(s: &str) -> Result<MaxFps, String> {
    if s.eq_ignore_ascii_case("default") {
        return Ok(MaxFps(None));
    }
    match s.parse::<u32>() {
        Ok(n) if n > 0 => Ok(MaxFps(Some(n))),
        _ => Err(format!("expected `default` or a frame rate, got {s:?}")),
    }
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("expected WIDTHxHEIGHT, got {s:?}"))?;
    let w: u32 = w.parse().map_err(|e| format!("width: {e}"))?;
    let h: u32 = h.parse().map_err(|e| format!("height: {e}"))?;
    if w == 0 || h == 0 {
        return Err("window size must be non-zero".into());
    }
    Ok((w, h))
}

/// Where a formatted log chunk goes: the terminal (may carry ANSI colour) or the run's log file.
#[derive(Clone, Copy)]
enum Sink {
    Stdout,
    File,
}

enum LogMsg {
    Bytes(Sink, Vec<u8>),
    Flush(std::sync::mpsc::SyncSender<()>),
}

static LOG_TX: std::sync::OnceLock<std::sync::mpsc::SyncSender<LogMsg>> =
    std::sync::OnceLock::new();

#[derive(Clone)]
struct NonBlockingLog {
    tx: std::sync::mpsc::SyncSender<LogMsg>,
    sink: Sink,
}

struct NonBlockingWriter {
    tx: std::sync::mpsc::SyncSender<LogMsg>,
    sink: Sink,
    buf: Vec<u8>,
}

impl std::io::Write for NonBlockingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if !self.buf.is_empty() {
            let chunk = std::mem::take(&mut self.buf);
            let _ = self.tx.send(LogMsg::Bytes(self.sink, chunk));
        }
        Ok(())
    }
}

impl Drop for NonBlockingWriter {
    fn drop(&mut self) {
        let _ = std::io::Write::flush(self);
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for NonBlockingLog {
    type Writer = NonBlockingWriter;

    fn make_writer(&'a self) -> Self::Writer {
        NonBlockingWriter {
            tx: self.tx.clone(),
            sink: self.sink,
            buf: Vec::with_capacity(256),
        }
    }
}

/// Wait for the background logger to drain before `_exit` bypasses `Drop`.
fn flush_logs() {
    if let Some(tx) = LOG_TX.get() {
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
        if tx.send(LogMsg::Flush(done_tx)).is_ok() {
            let _ = done_rx.recv_timeout(std::time::Duration::from_secs(2));
        }
    }
}

/// Log files kept in [`log_dir`]; older ones are deleted at start-up.
const KEEP_LOG_FILES: usize = 10;

/// `$XDG_STATE_HOME/com.kogical.charon/logs` (default `~/.local/state/com.kogical.charon/logs`).
/// The `charon` app shows and opens the same directory.
fn log_dir() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("state"))
        })?;
    Some(state.join("com.kogical.charon").join("logs"))
}

/// Create this run's log file (`player-<unix secs>-<pid>.log`), point `latest.log` at it, and
/// delete all but the newest [`KEEP_LOG_FILES`]. Logging to a file is best effort: any failure
/// returns `None` and the run continues with terminal output only.
fn open_log_file() -> Option<(PathBuf, std::fs::File)> {
    let dir = log_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let path = dir.join(format!("player-{secs}-{}.log", std::process::id()));
    let file = std::fs::File::create(&path).ok()?;

    let latest = dir.join("latest.log");
    let _ = std::fs::remove_file(&latest);
    if let Some(name) = path.file_name() {
        let _ = std::os::unix::fs::symlink(name, &latest);
    }

    let mut old: Vec<PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|e| e == "log")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("player-"))
        })
        .collect();
    // Names sort by start time (fixed-width unix seconds until 2286).
    old.sort();
    let excess = old.len().saturating_sub(KEEP_LOG_FILES);
    for p in old.into_iter().take(excess) {
        let _ = std::fs::remove_file(p);
    }
    Some((path, file))
}

/// Spawn the thread that writes log chunks to stdout and to `file`, so engine threads never
/// block on a slow terminal or disk.
fn spawn_log_writer(mut file: Option<std::fs::File>) -> std::sync::mpsc::SyncSender<LogMsg> {
    use std::io::Write as _;
    let (tx, rx) = std::sync::mpsc::sync_channel::<LogMsg>(4096);
    let _ = LOG_TX.set(tx.clone());
    let _ = std::thread::Builder::new()
        .name("charon-log".into())
        .spawn(move || {
            let stdout = std::io::stdout();
            let mut to_stdout = Vec::with_capacity(64 * 1024);
            let mut to_file = Vec::with_capacity(64 * 1024);
            let mut flush_waiters = Vec::new();
            while let Ok(msg) = rx.recv() {
                to_stdout.clear();
                to_file.clear();
                flush_waiters.clear();
                take_log_msg(msg, &mut flush_waiters, &mut to_stdout, &mut to_file);
                while let Ok(next) = rx.try_recv() {
                    take_log_msg(next, &mut flush_waiters, &mut to_stdout, &mut to_file);
                }
                if !to_stdout.is_empty() || !flush_waiters.is_empty() {
                    let mut out = stdout.lock();
                    let _ = out.write_all(&to_stdout);
                    let _ = out.flush();
                }
                if let Some(f) = file.as_mut()
                    && (!to_file.is_empty() || !flush_waiters.is_empty())
                {
                    let _ = f.write_all(&to_file);
                    let _ = f.flush();
                }
                for done in flush_waiters.drain(..) {
                    let _ = done.send(());
                }
            }
        });
    tx
}

/// Sort one queued [`LogMsg`] into the stdout buffer, the file buffer or the flush waiters.
fn take_log_msg(
    msg: LogMsg,
    waiters: &mut Vec<std::sync::mpsc::SyncSender<()>>,
    to_stdout: &mut Vec<u8>,
    to_file: &mut Vec<u8>,
) {
    match msg {
        LogMsg::Bytes(Sink::Stdout, b) => to_stdout.extend_from_slice(&b),
        LogMsg::Bytes(Sink::File, b) => to_file.extend_from_slice(&b),
        LogMsg::Flush(done) => waiters.push(done),
    }
}

/// Log to stdout and, for `log_to_file`, to a per-run file under [`log_dir`].
fn init_tracing(tracy: bool, log_to_file: bool) -> anyhow::Result<()> {
    use tracing_subscriber::Layer as _;
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;

    let mut filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        tracing_subscriber::EnvFilter::new("info,cranelift=warn,wasmtime=warn")
    });
    if tracy {
        filter = filter.add_directive(format!("{}=trace", charon_host::prof::TARGET).parse()?);
    }
    let log_file = log_to_file.then(open_log_file).flatten();
    let (log_path, file) = log_file.map_or((None, None), |(p, f)| (Some(p), Some(f)));
    let tx = spawn_log_writer(file);
    let fmt = tracing_subscriber::fmt::layer()
        .with_writer(NonBlockingLog {
            tx: tx.clone(),
            sink: Sink::Stdout,
        })
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()));
    let file_fmt = log_path.is_some().then(|| {
        tracing_subscriber::fmt::layer()
            .with_writer(NonBlockingLog {
                tx,
                sink: Sink::File,
            })
            .with_ansi(false)
            .boxed()
    });
    let registry = tracing_subscriber::registry()
        .with(filter)
        .with(fmt)
        .with(file_fmt);
    #[cfg(feature = "tracy")]
    if tracy {
        registry.with(tracing_tracy::TracyLayer::default()).init();
    } else {
        registry.init();
    }
    #[cfg(not(feature = "tracy"))]
    {
        if tracy {
            anyhow::bail!("--tracy needs a build with `--features tracy`");
        }
        registry.init();
    }
    if let Some(p) = &log_path {
        tracing::info!(
            "charon-player {} logging to {}",
            env!("CARGO_PKG_VERSION"),
            p.display()
        );
    }
    Ok(())
}

fn compat_hash(backend: charon_host::BackendKind) -> anyhow::Result<()> {
    let suffix = charon_host::compiled_suffix(backend)?;
    #[expect(
        clippy::print_stdout,
        reason = "CLI command outputs the suffix to stdout"
    )]
    {
        println!("{suffix}");
    }
    Ok(())
}

fn llvm_check() {
    if let Some(reason) = charon_host::llvm_unavailable_reason() {
        #[expect(clippy::print_stdout, reason = "CLI command outputs the reason")]
        {
            println!("{reason}");
        }
        std::process::exit(1);
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let (tracy, timeline, is_run) = match &cli.command {
        Command::Run {
            tracy, timeline, ..
        } => (*tracy, timeline.clone(), true),
        _ => (false, None, false),
    };
    init_tracing(tracy, is_run)?;
    if let Some(path) = timeline {
        charon_host::timeline::start(&path)
            .with_context(|| format!("creating timeline {}", path.display()))?;
    }

    match cli.command {
        Command::CompatHash { backend } => compat_hash(backend),
        Command::LlvmCheck => {
            llvm_check();
            Ok(())
        }
        Command::LatestVersion => latest_version(),
        Command::Fsindex { path } => fsindex(&path),
        Command::Run {
            place,
            launch_data,
            seconds,
            client_version,
            cache,
            cookie_file,
            cookie_stdin,
            compile_only,
            instantiate_only,
            status_json,
            window,
            screenshot,
            input,
            memory_mb,
            no_desktop_graphics,
            fflag,
            max_fps,
            stats,
            allow_abi_drift,
            show_debug,
            present_mode,
            window_size,
            import_timing,
            timeline: _,
            wasm_profiler,
            tracy: _,
            mute,
            gpu_debug_groups,
            backend,
        } => {
            charon_host::audio::set_muted(mute);
            if status_json {
                charon_host::status::enable_json();
            }
            let input = script::parse(&input)?;
            let mut fflags = HashMap::new();
            for entry in fflag {
                let (k, v) = entry
                    .split_once('=')
                    .with_context(|| format!("--fflag must be KEY=VALUE, got {entry:?}"))?;
                fflags.insert(k.to_owned(), v.to_owned());
            }
            let opts = charon_host::LaunchOptions {
                place_id: place,
                launch_data,
                cache_dir: cache,
                version: client_version,
                run_for: seconds.map(Duration::from_secs_f64),
                gpu: window,
                memory_mb: Some(memory_mb),
                desktop_graphics: !no_desktop_graphics,
                fflags,
                max_fps: max_fps.0,
                collect_stats: stats,
                allow_abi_drift,
                show_debug,
                import_timing,
                present_mode,
                wasm_profiler,
                backend,
            };
            let cookie = read_cookie(cookie_file.as_deref(), cookie_stdin)?;
            run(
                &opts,
                cookie,
                compile_only,
                instantiate_only,
                screenshot,
                input,
                window_size,
                gpu_debug_groups,
            )
        }
    }
}

/// Read the login cookie from stdin or an explicit file. Its value is never logged or put in errors.
fn read_cookie(path: Option<&Path>, from_stdin: bool) -> anyhow::Result<Option<String>> {
    if from_stdin {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .context("reading login cookie from stdin")?;
        let trimmed = buf.trim();
        return Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()));
    }
    let Some(path) = path else {
        return Ok(None);
    };
    match std::fs::read_to_string(path) {
        Ok(s) if !s.trim().is_empty() => Ok(Some(s.trim().to_owned())),
        _ => {
            tracing::warn!("no login cookie at {}; running signed out", path.display());
            Ok(None)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    opts: &charon_host::LaunchOptions,
    cookie: Option<String>,
    compile_only: bool,
    instantiate_only: bool,
    screenshot: Option<PathBuf>,
    input: Vec<script::Step>,
    window_size: Option<(u32, u32)>,
    gpu_debug_groups: bool,
) -> anyhow::Result<()> {
    // The main thread is reserved for the window event loop, so tokio is built by hand and the
    // engine's main thread is a dedicated OS thread.
    let io_workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
    let tokio = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(io_workers)
        .enable_all()
        .thread_name("charon-io")
        .build()?;
    if compile_only {
        let net = charon_host::net::Net::new(tokio.handle().clone(), cookie)?;
        let config = tokio.block_on(charon_host::prepare(&net, opts))?;
        match charon_host::effective_backend(opts.backend) {
            charon_host::BackendKind::Wasmtime => {
                let engine = charon_host::module::engine(opts.wasm_profiler)?;
                let _module = charon_host::module::load_or_compile(
                    &engine,
                    &config.wasm_path,
                    &config.version,
                    &config.cache_dir.join("compiled"),
                )?;
            }
            charon_host::BackendKind::Llvm => {
                let _so = charon_host::compile_llvm_aot(&config)?;
            }
        }
        flush_logs();
        return Ok(());
    }
    let session = charon_host::Session::launch_blocking(opts, cookie, tokio.handle())?;
    let rt = session.runtime();
    if instantiate_only {
        let t = std::time::Instant::now();
        let store = charon_host::runtime::instantiate(
            rt,
            rt.main_queue.clone(),
            true,
            std::sync::Arc::default(),
            "main".into(),
        )?;
        tracing::info!(
            "instantiated in {:?}; {} globals exported",
            t.elapsed(),
            store.data().ex()?.globals.len()
        );
        return Ok(());
    }
    if gpu_debug_groups {
        rt.gpu.set_debug_groups(true);
    }
    if let Some(path) = screenshot {
        rt.gpu.set_screenshot(path);
    }
    if !input.is_empty() {
        script::spawn(rt, input)?;
    }
    let result = if opts.gpu {
        window::run(session, tokio.handle(), window_size)?
    } else {
        session
            .start(|_| {})?
            .join()
            .map_err(|_| anyhow::anyhow!("engine main thread panicked"))?
    };
    if opts.collect_stats || opts.import_timing {
        tracing::info!("{}", charon_host::import_report(rt));
    }
    charon_host::timeline::finish(rt);
    match result {
        Ok(()) => {
            tracing::info!(
                "engine stopped cleanly after {:.1}s",
                rt.started.elapsed().as_secs_f64()
            );
            // Engine pthreads are blocked inside wasm and the window is kept alive for the GPU
            // surface; exit immediately without running C atexit handlers that can deadlock.
            flush_logs();
            charon_host::exit_process(0);
        }
        Err(e) => {
            tracing::error!(
                "engine failed after {:.1}s: {e:?}",
                rt.started.elapsed().as_secs_f64()
            );
            flush_logs();
            charon_host::exit_process(1);
        }
    }
}

fn latest_version() -> anyhow::Result<()> {
    let tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let net = charon_host::net::Net::new(tokio.handle().clone(), None)?;
    let v = tokio
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(5),
                net.get_json(charon_webclient::CLIENT_VERSION_URL),
            )
            .await
        })
        .context("timed out checking latest client version")??;
    let upload = v["clientVersionUpload"]
        .as_str()
        .context("clientVersionUpload missing")?;
    #[expect(clippy::print_stdout, reason = "CLI command outputs version to stdout")]
    {
        println!("{upload}");
    }
    Ok(())
}

fn fsindex(path: &std::path::Path) -> anyhow::Result<()> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let entries = charon_webclient::parse_fsindex(&data)?;
    let total: u64 = entries.iter().map(|e| e.size).sum();
    tracing::info!("{} assets, {total} bytes", entries.len());
    let mut largest: Vec<_> = entries.iter().collect();
    largest.sort_by_key(|e| std::cmp::Reverse(e.size));
    for e in largest.iter().take(10) {
        tracing::info!("{:>12}  {}", e.size, e.path);
    }
    Ok(())
}
