//! Background execution for the Install / Update / Warmup pipeline:
//! - Queries `cargo metadata --format-version 1` for the exact `charon-player` dependency unit count.
//! - Runs `cargo build -p charon-player --message-format=json-render-diagnostics` and parses
//!   `compiler-artifact` messages into live wafer events.
//! - Runs `charon-player run --compile-only --status-json --cache <dir>` (or `--window` for Play)
//!   and parses structured JSON lines from stderr into download, Cranelift AOT, and WebGPU shader
//!   events.
//! - Tracks the active child process PID so Cancel or window close kills it cleanly.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Deserialize;

use crate::readiness::is_release_profile;

/// A single step in the visible pipeline (`Step X/Y`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PipelineStep {
    CompileEngine,
    CompileClient,
    WarmShaders,
}

/// Handle for cancelling a running child process cleanly (on Cancel click or window drop).
#[derive(Debug, Default, Clone)]
pub(crate) struct CancelHandle {
    cancelled: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl CancelHandle {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub(crate) fn set_child(&self, child: Child) -> Option<Child> {
        if self.is_cancelled() {
            let mut c = child;
            let _ = c.kill();
            let _ = c.wait();
            return None;
        }
        if let Ok(mut guard) = self.child.lock() {
            *guard = Some(child);
        }
        None
    }

    pub(crate) fn take_child(&self) -> Option<Child> {
        self.child.lock().ok().and_then(|mut g| g.take())
    }

    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock()
            && let Some(child) = guard.as_mut()
        {
            let _ = child.kill();
        }
    }
}

/// Structured status event emitted on stderr by `charon --status-json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub(crate) enum CharonStatusEvent {
    ClientVersion {
        #[allow(dead_code)]
        version: String,
    },
    Downloading {
        bytes: u64,
        total_bytes: Option<u64>,
    },
    PatchingWasm,
    CompilingWasm {
        wasm_bytes: u64,
        threads: usize,
        /// `llvm` or `wasmtime`; missing from older players.
        #[serde(default)]
        backend: Option<String>,
    },
    WasmReady {
        elapsed_ms: u64,
        cached: bool,
    },
    ShaderCompiled {
        shaders: u64,
        pipelines: u64,
    },
    PipelineCompiled {
        #[allow(dead_code)]
        kind: String,
        shaders: u64,
        pipelines: u64,
    },
    FirstFrame {
        #[allow(dead_code)]
        width: u32,
        #[allow(dead_code)]
        height: u32,
        shaders: u64,
        pipelines: u64,
    },
}

/// Events streamed from a background build / compile / launch runner to the UI entity.
#[derive(Debug, Clone)]
pub(crate) enum PipelineEvent {
    /// Moving to step index `index` (0-based).
    StepStarted { index: usize, step: PipelineStep },
    /// Exact Cargo unit count discovered via `cargo metadata`.
    RustUnitCount(usize),
    /// A Cargo compiler artifact finished (or was fresh/cached).
    RustArtifact {
        crate_name: String,
        fresh: bool,
        is_final_bin: bool,
    },
    /// A structured event from `charon --status-json`.
    Charon(CharonStatusEvent),
    /// Pipeline completed cleanly.
    Finished,
    /// User cancelled the pipeline.
    Cancelled,
    /// A step failed with a human-readable error summary.
    Failed(String),
}

// --- Cargo metadata unit count --------------------------------------------------------------

#[derive(Deserialize)]
struct CargoMetadata {
    packages: Vec<MetaPackage>,
    resolve: Option<MetaResolve>,
}

#[derive(Deserialize)]
struct MetaPackage {
    id: String,
    name: String,
    targets: Vec<MetaTarget>,
}

#[derive(Deserialize)]
struct MetaTarget {
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct MetaResolve {
    nodes: Vec<MetaNode>,
}

#[derive(Deserialize)]
struct MetaNode {
    id: String,
    dependencies: Vec<String>,
}

/// Queries `cargo metadata --format-version 1` and counts the exact compile units reachable from
/// the `charon-player` package (libs + build scripts + the `charon-player` binary).
pub(crate) fn query_cargo_unit_count(workspace_dir: &Path) -> usize {
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1"])
        .current_dir(workspace_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = output else {
        return 250;
    };
    if !output.status.success() {
        return 250;
    }
    parse_cargo_unit_count(&output.stdout).unwrap_or(250)
}

fn parse_cargo_unit_count(json: &[u8]) -> Option<usize> {
    let meta: CargoMetadata = serde_json::from_slice(json).ok()?;
    let resolve = meta.resolve?;
    let pkg_map: HashMap<&str, &MetaPackage> =
        meta.packages.iter().map(|p| (p.id.as_str(), p)).collect();
    let node_map: HashMap<&str, &MetaNode> =
        resolve.nodes.iter().map(|n| (n.id.as_str(), n)).collect();

    let root = meta.packages.iter().find(|p| p.name == "charon-player")?;
    let mut visited: HashSet<&str> = HashSet::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    visited.insert(root.id.as_str());
    queue.push_back(root.id.as_str());

    let mut units: usize = 0;
    while let Some(id) = queue.pop_front() {
        if let Some(pkg) = pkg_map.get(id) {
            let has_build_script = pkg
                .targets
                .iter()
                .any(|t| t.kind.iter().any(|k| k == "custom-build"));
            // Each dependency contributes its library crate (+ build script if present).
            units += 1;
            if has_build_script {
                units += 1;
            }
        }
        if let Some(node) = node_map.get(id) {
            for dep in &node.dependencies {
                if visited.insert(dep.as_str()) {
                    queue.push_back(dep.as_str());
                }
            }
        }
    }
    Some(units.max(1))
}

// --- Cargo build runner ---------------------------------------------------------------------

#[derive(Deserialize)]
struct CargoMessage {
    reason: String,
    #[serde(default)]
    fresh: bool,
    target: Option<CargoTarget>,
    message: Option<CargoDiagnostic>,
}

#[derive(Deserialize)]
struct CargoTarget {
    name: String,
    #[serde(default)]
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct CargoDiagnostic {
    #[serde(default)]
    level: String,
    #[serde(default)]
    message: String,
}

/// Runs `cargo build -p charon-player --message-format=json-render-diagnostics` synchronously on a
/// background thread, pushing [`PipelineEvent`]s into `send`.
pub(crate) fn run_cargo_build(
    workspace_dir: &Path,
    cancel: &CancelHandle,
    mut send: impl FnMut(PipelineEvent),
) -> Result<(), String> {
    let unit_count = query_cargo_unit_count(workspace_dir);
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    send(PipelineEvent::RustUnitCount(unit_count));

    let mut cmd = Command::new("cargo");
    cmd.args([
        "build",
        "-p",
        "charon-player",
        "--message-format=json-render-diagnostics",
    ]);
    if is_release_profile() {
        cmd.arg("--release");
    }
    cmd.current_dir(workspace_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start cargo: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture cargo stdout".to_owned())?;
    let stderr = child.stderr.take();
    cancel.set_child(child);

    // Drain stderr on a helper thread so Cargo can never block on a full pipe buffer.
    let stderr_handle = std::thread::spawn(move || {
        let mut last_lines = VecDeque::with_capacity(8);
        if let Some(err) = stderr {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                if last_lines.len() == 8 {
                    last_lines.pop_front();
                }
                last_lines.push_back(line);
            }
        }
        last_lines
    });

    let mut first_error: Option<String> = None;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if cancel.is_cancelled() {
            break;
        }
        let Ok(msg) = serde_json::from_str::<CargoMessage>(&line) else {
            continue;
        };
        match msg.reason.as_str() {
            "compiler-artifact" => {
                if let Some(target) = msg.target {
                    let is_final_bin =
                        target.name == "charon-player" && target.kind.iter().any(|k| k == "bin");
                    send(PipelineEvent::RustArtifact {
                        crate_name: target.name,
                        fresh: msg.fresh,
                        is_final_bin,
                    });
                }
            }
            "compiler-message" => {
                if first_error.is_none()
                    && let Some(diag) = msg.message
                    && diag.level == "error"
                    && !diag.message.is_empty()
                {
                    first_error = Some(diag.message);
                }
            }
            _ => {}
        }
    }

    let status = cancel.take_child().and_then(|mut c| c.wait().ok());
    let stderr_tail = stderr_handle.join().unwrap_or_default();

    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    match status {
        Some(s) if s.success() => Ok(()),
        _ => {
            if let Some(err) = first_error {
                Err(format!("cargo build failed: {err}"))
            } else if let Some(line) = stderr_tail.iter().rev().find(|l| !l.trim().is_empty()) {
                Err(format!("cargo build failed: {}", line.trim()))
            } else {
                Err("cargo build failed".into())
            }
        }
    }
}

/// Runs `charon-player run --compile-only --status-json --cache <cache_dir>` (for client
/// install/update) and streams [`CharonStatusEvent`]s from stderr.
pub(crate) fn run_client_compile(
    player_bin: &Path,
    cache_dir: &Path,
    client_version: Option<&str>,
    backend: crate::settings::Backend,
    cancel: &CancelHandle,
    mut send: impl FnMut(PipelineEvent),
) -> Result<(), String> {
    std::fs::create_dir_all(cache_dir)
        .map_err(|e| format!("Failed to create cache dir {}: {e}", cache_dir.display()))?;
    let mut cmd = Command::new(player_bin);
    cmd.args(["run", "--compile-only", "--status-json", "--cache"])
        .arg(cache_dir)
        .args(["--backend", backend.as_arg()]);
    if let Some(v) = client_version {
        cmd.args(["--client-version", v]);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start charon-player: {e}"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed to capture charon-player stderr".to_owned())?;
    cancel.set_child(child);

    let mut error_line: Option<String> = None;
    let mut last_non_json: Option<String> = None;
    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
        if cancel.is_cancelled() {
            break;
        }
        if let Ok(ev) = serde_json::from_str::<CharonStatusEvent>(&line) {
            send(PipelineEvent::Charon(ev));
        } else if !line.trim().is_empty() {
            let trimmed = line.trim();
            if error_line.is_none()
                && (trimmed.starts_with("error:") || trimmed.starts_with("Error:"))
            {
                error_line = Some(trimmed.to_owned());
            }
            last_non_json = Some(trimmed.to_owned());
        }
    }

    let status = cancel.take_child().and_then(|mut c| c.wait().ok());
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    match status {
        Some(s) if s.success() => Ok(()),
        _ => {
            let detail = error_line
                .or(last_non_json)
                .map_or_default(|l| format!(": {l}"));
            Err(format!("Client compilation failed{detail}"))
        }
    }
}
