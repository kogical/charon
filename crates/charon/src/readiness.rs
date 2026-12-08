//! Startup and post-build readiness checks for `charon`.
//!
//! Checks:
//! 1. `git` and `cargo` on `PATH` (when building from a local Cargo workspace)
//! 2. Whether the `charon-player` engine binary is built and matches the current workspace
//! 3. Whether the active channel's `WebClient.wasm` is downloaded and has a matching compiled
//!    compiled engine in `<cache_dir>/compiled/` for the chosen backend (`charon-player
//!    compat-hash --backend <b>` prints the exact file suffix: `<hash>.cwasm` or `llvm-<key>.so`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use crate::auth::{AuthenticatedUser, has_account_cookie};
use crate::settings::{Backend, Channel, Settings};

/// Status of the stored `.ROBLOSECURITY` session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AuthStatus {
    /// Cookie file exists; currently verifying against `users.roblox.com`.
    Checking,
    /// No `.secrets/roblosecurity` file found.
    Missing,
    /// Cookie was rejected by Roblox (expired or revoked).
    Invalid,
    /// Temporary network or upstream failure while checking the cookie.
    NetworkError(String),
    /// Verified authenticated Roblox account.
    SignedIn(AuthenticatedUser),
}

/// Status of the `charon` native engine binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EngineStatus {
    /// Binary exists and is at least as new as the workspace sources (or not in a workspace).
    Ready(PathBuf),
    /// Binary exists, but workspace sources are newer than it.
    Outdated(PathBuf),
    /// No `charon` binary found.
    Missing,
}

impl EngineStatus {
    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Self::Ready(p) | Self::Outdated(p) => Some(p.as_path()),
            Self::Missing => None,
        }
    }
}

/// Status of the active channel's `WebClient.wasm` + compiled `.cwasm`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClientStatus {
    /// Downloaded and compiled `.cwasm` matches the current engine's compatibility hash.
    Ready { version: String },
    /// Current build is compiled, but production has a newer `clientVersionUpload`.
    UpdateAvailable { current: String, latest: String },
    /// Either `WebClient.wasm` or its matching `.cwasm` is missing.
    NeedsCompile,
}

/// What the Home launch console should offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LaunchAction {
    /// `git` or `cargo` is missing from `PATH`.
    MissingTools { missing: Vec<&'static str> },
    /// First-time install or missing engine/client artifact.
    Install {
        build_engine: bool,
        compile_client: bool,
    },
    /// Workspace sources changed or a newer production client build is available.
    Update {
        build_engine: bool,
        compile_client: bool,
        reason: String,
    },
    /// Engine and client are ready, but the user needs to sign in (or re-authenticate).
    SignIn { expired: bool },
    /// Everything is built, compiled, and authenticated; ready to launch immediately.
    Play,
}

/// Snapshot of everything needed to launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Readiness {
    pub(crate) has_git: bool,
    pub(crate) has_cargo: bool,
    pub(crate) engine: EngineStatus,
    pub(crate) client: ClientStatus,
    pub(crate) auth: AuthStatus,
    pub(crate) compat_hash: Option<String>,
    pub(crate) remote_latest: Option<String>,
    /// Why the selected LLVM engine can't run here (Charon then uses Wasmtime).
    pub(crate) llvm_missing: Option<String>,
}

impl Default for Readiness {
    fn default() -> Self {
        Self {
            has_git: true,
            has_cargo: true,
            engine: EngineStatus::Missing,
            client: ClientStatus::NeedsCompile,
            auth: AuthStatus::Missing,
            compat_hash: None,
            remote_latest: None,
            llvm_missing: None,
        }
    }
}

impl Readiness {
    /// Runs local synchronous readiness checks (no network I/O).
    pub(crate) fn probe(
        settings: &Settings,
        cache_dir: &Path,
        workspace_dir: Option<&Path>,
        active_account_id: Option<u64>,
        secrets_dir: &Path,
        remote_latest: Option<String>,
    ) -> Self {
        let has_git = tool_on_path("git");
        let has_cargo = tool_on_path("cargo");
        let engine = probe_engine(workspace_dir);
        let compat_hash = engine
            .path()
            .and_then(|bin| query_compat_hash(bin, settings.backend));
        let client = probe_client(
            settings,
            cache_dir,
            compat_hash.as_deref(),
            remote_latest.as_deref(),
        );
        let llvm_missing = if settings.backend == Backend::Llvm {
            engine.path().and_then(query_llvm_missing)
        } else {
            None
        };
        let auth = match active_account_id {
            Some(uid) if has_account_cookie(secrets_dir, uid) => AuthStatus::Checking,
            _ => AuthStatus::Missing,
        };
        Self {
            has_git,
            has_cargo,
            engine,
            client,
            auth,
            compat_hash,
            remote_latest,
            llvm_missing,
        }
    }

    /// Re-evaluates `client` once an asynchronous remote version check returns.
    pub(crate) fn with_remote_latest(
        mut self,
        settings: &Settings,
        cache_dir: &Path,
        remote_latest: Option<String>,
    ) -> Self {
        self.remote_latest = remote_latest;
        self.client = probe_client(
            settings,
            cache_dir,
            self.compat_hash.as_deref(),
            self.remote_latest.as_deref(),
        );
        self
    }

    /// Derives the primary Home action from the current readiness state.
    pub(crate) fn action(&self) -> LaunchAction {
        let build_engine = !matches!(self.engine, EngineStatus::Ready(_));
        if build_engine {
            let mut missing = Vec::new();
            if !self.has_git {
                missing.push("git");
            }
            if !self.has_cargo {
                missing.push("cargo");
            }
            if !missing.is_empty() {
                return LaunchAction::MissingTools { missing };
            }
        }

        let compile_client = !matches!(self.client, ClientStatus::Ready { .. });

        if !build_engine && !compile_client {
            return match self.auth {
                AuthStatus::Missing => LaunchAction::SignIn { expired: false },
                AuthStatus::Invalid => LaunchAction::SignIn { expired: true },
                AuthStatus::Checking | AuthStatus::NetworkError(_) | AuthStatus::SignedIn(_) => {
                    LaunchAction::Play
                }
            };
        }

        // Distinguish Install (first-time / missing artifacts) from Update (already have a working
        // build, but engine sources or production client moved forward).
        match (&self.engine, &self.client) {
            (EngineStatus::Missing, _) | (_, ClientStatus::NeedsCompile) => LaunchAction::Install {
                build_engine,
                compile_client,
            },
            (EngineStatus::Outdated(_), ClientStatus::UpdateAvailable { latest, .. }) => {
                LaunchAction::Update {
                    build_engine: true,
                    compile_client: true,
                    reason: format!("Engine sources changed and {latest} is available"),
                }
            }
            (EngineStatus::Outdated(_), _) => LaunchAction::Update {
                build_engine: true,
                compile_client,
                reason: "Engine sources changed since last build".to_owned(),
            },
            (_, ClientStatus::UpdateAvailable { latest, .. }) => LaunchAction::Update {
                build_engine,
                compile_client: true,
                reason: format!("Newer client build {latest} available"),
            },
            (EngineStatus::Ready(_), ClientStatus::Ready { .. }) => LaunchAction::Play,
        }
    }

    /// Best path to invoke `charon-player`.
    pub(crate) fn player_bin(&self) -> PathBuf {
        self.engine
            .path()
            .map_or_else(default_player_bin, Path::to_path_buf)
    }
}

/// Checks whether an executable named `tool` exists on `PATH`.
pub(crate) fn tool_on_path(tool: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    let name = format!("{tool}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&path_var).any(|dir| dir.join(&name).is_file())
}

/// Whether `charon` itself was built in release mode.
pub(crate) fn is_release_profile() -> bool {
    !cfg!(debug_assertions)
}

/// Locates `charon-player` next to this executable, in the workspace `target/`, or on `PATH`.
pub(crate) fn default_player_bin() -> PathBuf {
    let bin_name = format!("charon-player{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let sibling = exe.with_file_name(&bin_name);
            sibling.is_file().then_some(sibling)
        })
        .unwrap_or_else(|| PathBuf::from(bin_name))
}

pub(crate) fn find_player_bin(workspace_dir: Option<&Path>) -> Option<PathBuf> {
    let bin_name = format!("charon-player{}", std::env::consts::EXE_SUFFIX);
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name(&bin_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    if let Some(workspace) = workspace_dir {
        let profile = if is_release_profile() {
            "release"
        } else {
            "debug"
        };
        let workspace_bin = workspace.join("target").join(profile).join(&bin_name);
        if workspace_bin.is_file() {
            return Some(workspace_bin);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(&bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn probe_engine(workspace_dir: Option<&Path>) -> EngineStatus {
    let Some(bin) = find_player_bin(workspace_dir) else {
        return EngineStatus::Missing;
    };
    let Some(workspace) = workspace_dir else {
        return EngineStatus::Ready(bin);
    };
    let Ok(bin_mtime) = std::fs::metadata(&bin).and_then(|m| m.modified()) else {
        return EngineStatus::Ready(bin);
    };
    if let Some(src_mtime) = newest_engine_source_mtime(workspace)
        && src_mtime > bin_mtime
    {
        return EngineStatus::Outdated(bin);
    }
    EngineStatus::Ready(bin)
}

/// Newest modification time among `Cargo.toml`, `Cargo.lock`, and the `charon-player` engine crates.
fn newest_engine_source_mtime(workspace: &Path) -> Option<SystemTime> {
    let mut newest: Option<SystemTime> = None;
    let mut consider = |path: &Path| {
        if let Ok(mtime) = std::fs::metadata(path).and_then(|m| m.modified()) {
            newest = Some(newest.map_or(mtime, |cur| cur.max(mtime)));
        }
    };
    consider(&workspace.join("Cargo.toml"));
    consider(&workspace.join("Cargo.lock"));
    for crate_name in [
        "charon-player",
        "charon-host",
        "charon-llvm",
        "charon-webclient",
    ] {
        let dir = workspace.join("crates").join(crate_name);
        consider(&dir.join("Cargo.toml"));
        visit_rs_files(&dir.join("src"), &mut consider);
    }
    newest
}

fn visit_rs_files(dir: &Path, f: &mut impl FnMut(&Path)) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            visit_rs_files(&path, f);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            f(&path);
        }
    }
}

/// Calls `<charon-player> compat-hash --backend <b>` to get the compiled engine's file suffix
/// (`<hash>.cwasm` or `llvm-<key>.so`).
fn query_compat_hash(charon_bin: &Path, backend: Backend) -> Option<String> {
    let output = Command::new(charon_bin)
        .args(["compat-hash", "--backend", backend.as_arg()])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let suffix = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let ext = Path::new(&suffix)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let valid = matches!(ext, "cwasm" | "so")
        && suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    valid.then_some(suffix)
}

/// Calls `<charon-player> llvm-check`: exit 1 prints why LLVM can't run. Anything else (success,
/// an older player without the command) counts as available.
fn query_llvm_missing(charon_bin: &Path) -> Option<String> {
    let output = Command::new(charon_bin).arg("llvm-check").output().ok()?;
    if output.status.code() != Some(1) {
        return None;
    }
    let reason = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Some(if reason.is_empty() {
        "unknown reason".to_owned()
    } else {
        reason
    })
}

/// Calls `<charon> latest-version` to check whether a newer production build exists.
pub(crate) fn query_remote_latest(charon_bin: &Path) -> Option<String> {
    let output = Command::new(charon_bin)
        .arg("latest-version")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    version.starts_with("version-").then_some(version)
}

fn probe_client(
    settings: &Settings,
    cache_dir: &Path,
    compat_hash: Option<&str>,
    remote_latest: Option<&str>,
) -> ClientStatus {
    let build = match settings.channel {
        Channel::Latest => settings.versions.current.as_ref(),
        Channel::Previous => settings.versions.previous.as_ref(),
    };
    let Some(build) = build else {
        return ClientStatus::NeedsCompile;
    };

    let wasm = cache_dir
        .join("webclient")
        .join(&build.upload)
        .join("WebClient.wasm");
    if !wasm.is_file() {
        return ClientStatus::NeedsCompile;
    }

    let compiled_dir = cache_dir.join("compiled");
    let has_cwasm = match compat_hash {
        Some(suffix) => compiled_dir
            .join(format!("{}-{suffix}", build.upload))
            .is_file(),
        None => has_any_cwasm_for(&compiled_dir, &build.upload),
    };
    if !has_cwasm {
        return ClientStatus::NeedsCompile;
    }

    if settings.channel == Channel::Latest
        && let Some(latest) = remote_latest
        && latest != build.upload
    {
        return ClientStatus::UpdateAvailable {
            current: build.upload.clone(),
            latest: latest.to_owned(),
        };
    }

    ClientStatus::Ready {
        version: build.upload.clone(),
    }
}

fn has_any_cwasm_for(compiled_dir: &Path, version: &str) -> bool {
    let prefix = format!("{version}-");
    let Ok(entries) = std::fs::read_dir(compiled_dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return false;
        };
        name.starts_with(&prefix)
            && Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("cwasm") || ext == "so")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_tools_takes_precedence() {
        let r = Readiness {
            has_git: false,
            has_cargo: true,
            engine: EngineStatus::Missing,
            client: ClientStatus::NeedsCompile,
            auth: AuthStatus::Missing,
            compat_hash: None,
            llvm_missing: None,
            remote_latest: None,
        };
        assert_eq!(
            r.action(),
            LaunchAction::MissingTools {
                missing: vec!["git"]
            }
        );
    }

    #[test]
    fn packaged_ready_engine_does_not_require_git_or_cargo() {
        let r = Readiness {
            has_git: false,
            has_cargo: false,
            engine: EngineStatus::Ready(PathBuf::from("/usr/bin/charon")),
            client: ClientStatus::NeedsCompile,
            auth: AuthStatus::Missing,
            compat_hash: Some("0123456789abcdef".into()),
            llvm_missing: None,
            remote_latest: None,
        };
        assert_eq!(
            r.action(),
            LaunchAction::Install {
                build_engine: false,
                compile_client: true,
            }
        );
    }

    #[test]
    fn ready_engine_and_client_gives_play() {
        let r = Readiness {
            has_git: true,
            has_cargo: true,
            engine: EngineStatus::Ready(PathBuf::from("charon")),
            client: ClientStatus::Ready {
                version: "version-abc".into(),
            },
            auth: AuthStatus::SignedIn(AuthenticatedUser {
                id: 1,
                name: "tester".into(),
                display_name: "Tester".into(),
            }),
            compat_hash: Some("0123456789abcdef".into()),
            llvm_missing: None,
            remote_latest: Some("version-abc".into()),
        };
        assert_eq!(r.action(), LaunchAction::Play);
    }

    #[test]
    fn missing_auth_prompts_sign_in() {
        let r = Readiness {
            has_git: true,
            has_cargo: true,
            engine: EngineStatus::Ready(PathBuf::from("charon")),
            client: ClientStatus::Ready {
                version: "version-abc".into(),
            },
            auth: AuthStatus::Missing,
            compat_hash: Some("0123456789abcdef".into()),
            llvm_missing: None,
            remote_latest: Some("version-abc".into()),
        };
        assert_eq!(r.action(), LaunchAction::SignIn { expired: false });
    }

    #[test]
    fn newer_remote_build_gives_update() {
        let r = Readiness {
            has_git: true,
            has_cargo: true,
            engine: EngineStatus::Ready(PathBuf::from("charon")),
            client: ClientStatus::UpdateAvailable {
                current: "version-old".into(),
                latest: "version-new".into(),
            },
            auth: AuthStatus::Missing,
            compat_hash: Some("0123456789abcdef".into()),
            llvm_missing: None,
            remote_latest: Some("version-new".into()),
        };
        assert!(matches!(
            r.action(),
            LaunchAction::Update {
                build_engine: false,
                compile_client: true,
                ..
            }
        ));
    }
}
