//! Saved manager settings and turning them into a `charon run` command line.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use charon_webclient::graphics::GRAPHICS_OVERRIDES;
use serde::{Deserialize, Serialize};

use crate::versions::VersionStore;

/// Place joined when the user hasn't picked one.
pub(crate) const DEFAULT_PLACE: u64 = 2_551_991_523;

/// Pulls a place ID out of what a user pastes: a bare ID, an experience link
/// (`…/games/<id>/name`) or a launch link with `placeId=<id>`.
pub(crate) fn parse_place(text: &str) -> Option<u64> {
    let text = text.trim();
    let digits_after = |marker: &str| {
        let rest = &text[text.find(marker)? + marker.len()..];
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    };
    text.parse()
        .ok()
        .or_else(|| digits_after("/games/"))
        .or_else(|| digits_after("placeId="))
        .filter(|&id| id > 0)
}

/// Which build `charon run` should use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Channel {
    /// Whatever production serves right now.
    #[default]
    Latest,
    /// The build that was current before the last update.
    Previous,
}

/// Wasm memory choices offered in the UI, in MiB.
pub(crate) const MEMORY_CHOICES: &[u32] = &[2048, 3072, 4096];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    /// Directory `charon run` starts in (holds `.cache/` and `.secrets/`).
    pub(crate) workdir: PathBuf,
    pub(crate) place: u64,
    pub(crate) channel: Channel,
    /// Graphics overrides switched off by the user (absent = on).
    pub(crate) graphics_off: BTreeMap<String, bool>,
    pub(crate) memory_mb: u32,
    pub(crate) show_debug: bool,
    pub(crate) versions: VersionStore,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            workdir: std::env::current_dir().unwrap_or_default(),
            place: DEFAULT_PLACE,
            channel: Channel::Latest,
            graphics_off: BTreeMap::new(),
            memory_mb: 4096,
            show_debug: false,
            versions: VersionStore::default(),
        }
    }
}

impl Settings {
    /// `$XDG_CONFIG_HOME/charon/manager.json` (or `~/.config/...`).
    pub(crate) fn path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("charon").join("manager.json")
    }

    /// Loads saved settings, falling back to defaults when the file is missing or unreadable.
    ///
    /// When launched inside a Charon workspace (`Cargo.toml` + `crates/charon`), `workdir` follows
    /// the current directory rather than staying pinned to a stale worktree.
    pub(crate) fn load(path: &Path) -> Self {
        let mut s: Self = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if let Ok(cwd) = std::env::current_dir()
            && is_charon_workspace(&cwd)
        {
            s.workdir = cwd;
        }
        let cache = s.cache_dir();
        s.versions.sync_with_cache(&cache);
        s
    }

    pub(crate) fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self)?;
        std::fs::write(path, json).with_context(|| format!("writing {}", path.display()))
    }

    pub(crate) fn cache_dir(&self) -> PathBuf {
        self.workdir.join(".cache")
    }
}

fn is_charon_workspace(dir: &Path) -> bool {
    dir.join("Cargo.toml").is_file() && dir.join("crates").join("charon").is_dir()
}

impl Settings {
    pub(crate) fn graphics_on(&self, id: &str) -> bool {
        !self.graphics_off.get(id).copied().unwrap_or(false)
    }

    pub(crate) fn set_graphics(&mut self, id: &str, on: bool) {
        if on {
            self.graphics_off.remove(id);
        } else {
            self.graphics_off.insert(id.to_owned(), true);
        }
    }

    /// Build to pass as `--client-version`; `None` follows production.
    pub(crate) fn pinned_build(&self) -> Option<&str> {
        match self.channel {
            Channel::Latest => None,
            Channel::Previous => self.versions.previous.as_ref().map(|b| b.upload.as_str()),
        }
    }

    /// Arguments after `charon`.
    pub(crate) fn run_args(&self) -> Vec<String> {
        let mut args = vec![
            "run".into(),
            "--window".into(),
            "--place".into(),
            self.place.to_string(),
            "--memory-mb".into(),
            self.memory_mb.to_string(),
        ];
        if let Some(v) = self.pinned_build() {
            args.extend(["--client-version".into(), v.to_owned()]);
        }
        // All on is charon's default. Otherwise turn the set off and re-add the chosen groups.
        if GRAPHICS_OVERRIDES.iter().any(|o| !self.graphics_on(o.id)) {
            args.push("--no-desktop-graphics".into());
            for o in GRAPHICS_OVERRIDES.iter().filter(|o| self.graphics_on(o.id)) {
                for (k, v) in o.flags {
                    args.extend(["--fflag".into(), format!("{k}={v}")]);
                }
            }
        }
        if self.show_debug {
            args.push("--show-debug".into());
        }
        args
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_add_no_flag_args() {
        let s = Settings::default();
        let args = s.run_args();
        assert!(!args.iter().any(|a| a == "--no-desktop-graphics"));
        assert!(!args.iter().any(|a| a == "--client-version"));
    }

    #[test]
    fn disabling_one_group_keeps_the_others() {
        let mut s = Settings::default();
        s.set_graphics("native-resolution", false);
        let args = s.run_args().join(" ");
        assert!(args.contains("--no-desktop-graphics"));
        assert!(args.contains("--fflag FFlagFRMWebUseMobileFrameRateProfile=False"));
        assert!(!args.contains("AutomaticDRS"));
        s.set_graphics("native-resolution", true);
        assert!(s.graphics_off.is_empty());
    }

    #[test]
    fn previous_channel_pins_previous_build() {
        let mut s = Settings::default();
        s.versions.observe("version-old", 1);
        s.versions.observe("version-new", 2);
        s.channel = Channel::Previous;
        assert_eq!(s.pinned_build(), Some("version-old"));
        assert!(
            s.run_args()
                .join(" ")
                .contains("--client-version version-old")
        );
    }

    #[test]
    fn parses_pasted_places() {
        assert_eq!(parse_place(" 2551991523 "), Some(2_551_991_523));
        assert_eq!(
            parse_place("https://www.example.com/games/4924922222/Some-Game?x=1"),
            Some(4_924_922_222)
        );
        assert_eq!(
            parse_place("https://example.com/games/start?placeId=123&launchData=x"),
            Some(123)
        );
        assert_eq!(parse_place("not a place"), None);
        assert_eq!(parse_place("0"), None);
    }

    #[test]
    fn round_trips_through_json() {
        let mut s = Settings::default();
        s.set_graphics("full-quality-level", false);
        s.channel = Channel::Previous;
        let back: Settings =
            serde_json::from_slice(&serde_json::to_vec(&s).expect("serialize")).expect("parse");
        assert_eq!(back, s);
    }
}
