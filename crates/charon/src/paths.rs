//! Standard XDG paths and Freedesktop application IDs for Charon (`com.kogical.charon`).
//!
//! `charon` always stores its own state, credentials, and caches in XDG standard locations
//! regardless of the current working directory. A local Cargo workspace is detected only to
//! support developer rebuilds of `charon-player`.

use std::path::{Path, PathBuf};

/// Freedesktop / Wayland application ID for the `charon` desktop app.
pub(crate) const APP_ID: &str = "com.kogical.charon";

/// Freedesktop / Wayland application ID for the `charon-player` game window.
pub(crate) const PLAYER_APP_ID: &str = "com.kogical.charon.player";

fn xdg_dir(env_var: &str, home_fallback: &[&str]) -> PathBuf {
    if let Some(val) = std::env::var_os(env_var).filter(|v| !v.is_empty()) {
        return PathBuf::from(val);
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let mut path = PathBuf::from(home);
        for part in home_fallback {
            path.push(part);
        }
        return path;
    }
    PathBuf::from(".")
}

/// Persistent app data directory: `$XDG_DATA_HOME/com.kogical.charon`
/// (default `~/.local/share/com.kogical.charon`).
pub(crate) fn data_dir() -> PathBuf {
    xdg_dir("XDG_DATA_HOME", &[".local", "share"]).join(APP_ID)
}

/// Regenerable cache directory: `$XDG_CACHE_HOME/com.kogical.charon`
/// (default `~/.cache/com.kogical.charon`).
pub(crate) fn cache_dir() -> PathBuf {
    xdg_dir("XDG_CACHE_HOME", &[".cache"]).join(APP_ID)
}

/// Player log files: `$XDG_STATE_HOME/com.kogical.charon/logs`
/// (default `~/.local/state/com.kogical.charon/logs`). `charon-player run` writes one file per run
/// there plus a `latest.log` link; keep the two in sync.
pub(crate) fn logs_dir() -> PathBuf {
    xdg_dir("XDG_STATE_HOME", &[".local", "state"])
        .join(APP_ID)
        .join("logs")
}

/// Embedded Turso state database: `$XDG_DATA_HOME/com.kogical.charon/state.db`.
pub(crate) fn state_db_path() -> PathBuf {
    data_dir().join("state.db")
}

/// Directory holding per-account `.ROBLOSECURITY` files (mode `0700`).
pub(crate) fn secrets_dir() -> PathBuf {
    data_dir().join("secrets")
}

/// User config directory (`$XDG_CONFIG_HOME`, default `~/.config`), home of `mimeapps.list`.
pub(crate) fn xdg_config_home() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", &[".config"])
}

/// Per-user Freedesktop `.desktop` entries directory (`$XDG_DATA_HOME/applications`).
pub(crate) fn xdg_applications_dir() -> PathBuf {
    xdg_dir("XDG_DATA_HOME", &[".local", "share"]).join("applications")
}

/// Returns `true` if `dir` is the root of a Charon Cargo workspace checkout.
pub(crate) fn is_charon_workspace(dir: &Path) -> bool {
    dir.join("Cargo.toml").is_file() && dir.join("crates").join("charon-player").is_dir()
}

/// Returns the local Charon Cargo workspace root if `charon` was launched from inside one.
/// Used strictly for developer rebuild checks of `charon-player`, never for app data or caches.
pub(crate) fn workspace_dir() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    is_charon_workspace(&cwd).then_some(cwd)
}
