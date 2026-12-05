//! charon: run the web client natively.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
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
enum Command {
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
        /// Stop after this many seconds (default: run until the engine exits).
        #[arg(long)]
        seconds: Option<f64>,
        /// Client version (`version-...`); defaults to the current production build.
        #[arg(long)]
        client_version: Option<String>,
        /// Cache directory.
        #[arg(long, default_value = ".cache")]
        cache: PathBuf,
        /// File holding the `.ROBLOSECURITY` cookie.
        #[arg(long, default_value = ".secrets/roblosecurity")]
        cookie_file: PathBuf,
        /// Only compile and instantiate the engine, then exit (rung 1).
        #[arg(long)]
        instantiate_only: bool,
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
        /// Collect and print per-import hit counts at exit.
        #[arg(long)]
        stats: bool,
        /// Run a client build even if its ABI breaks against the verified baseline.
        #[arg(long)]
        allow_abi_drift: bool,
        /// With `--window`: draw an FPS / frame-time / memory stats HUD over the game.
        #[arg(long)]
        show_debug: bool,
    },
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stdout)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new("info,cranelift=warn,wasmtime=warn")
            }),
        )
        .init();

    match Cli::parse().command {
        Command::Fsindex { path } => fsindex(&path),
        Command::Run {
            place,
            seconds,
            client_version,
            cache,
            cookie_file,
            instantiate_only,
            window,
            screenshot,
            input,
            memory_mb,
            no_desktop_graphics,
            fflag,
            stats,
            allow_abi_drift,
            show_debug,
        } => {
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
                cache_dir: cache,
                version: client_version,
                run_for: seconds.map(Duration::from_secs_f64),
                gpu: window,
                memory_mb: Some(memory_mb),
                desktop_graphics: !no_desktop_graphics,
                fflags,
                collect_stats: stats,
                allow_abi_drift,
                show_debug,
            };
            run(&opts, &cookie_file, instantiate_only, screenshot, input)
        }
    }
}

/// Read the login cookie. Its value is never logged or put in errors.
fn read_cookie(path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        _ => {
            tracing::warn!("no login cookie at {}; running signed out", path.display());
            None
        }
    }
}

fn run(
    opts: &charon_host::LaunchOptions,
    cookie_file: &Path,
    instantiate_only: bool,
    screenshot: Option<PathBuf>,
    input: Vec<script::Step>,
) -> anyhow::Result<()> {
    // The main thread is reserved for the window event loop, so tokio is built by hand and the
    // engine's main thread is a dedicated OS thread.
    let tokio = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("charon-io")
        .build()?;
    let session =
        charon_host::Session::launch_blocking(opts, read_cookie(cookie_file), tokio.handle())?;
    let rt = Arc::clone(session.runtime());
    if instantiate_only {
        let t = std::time::Instant::now();
        let store = charon_host::runtime::instantiate(
            &rt,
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
    if let Some(path) = screenshot {
        rt.gpu.set_screenshot(path);
    }
    if !input.is_empty() {
        script::spawn(&rt, input)?;
    }
    let result = if opts.gpu {
        window::run(session, tokio.handle())?
    } else {
        session
            .start(|_| {})?
            .join()
            .map_err(|_| anyhow::anyhow!("engine main thread panicked"))?
    };
    if opts.collect_stats {
        tracing::info!("{}", charon_host::import_report(&rt));
    }
    match result {
        Ok(()) => {
            tracing::info!(
                "engine stopped cleanly after {:.1}s",
                rt.started.elapsed().as_secs_f64()
            );
            // Engine pthreads are blocked inside wasm and the window is kept alive for the GPU
            // surface; exit immediately without running C atexit handlers that can deadlock.
            charon_host::exit_process(0);
        }
        Err(e) => {
            tracing::error!(
                "engine failed after {:.1}s: {e:?}",
                rt.started.elapsed().as_secs_f64()
            );
            charon_host::exit_process(1);
        }
    }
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
