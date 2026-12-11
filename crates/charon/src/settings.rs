//! Saved settings and turning them into a `charon-player run` command line.

use std::collections::BTreeMap;
use std::path::Path;

use charon_webclient::graphics::GRAPHICS_OVERRIDES;
use serde::{Deserialize, Serialize};

use crate::versions::VersionStore;

/// Place joined when the user hasn't picked one (Brookhaven RP).
pub(crate) const DEFAULT_PLACE: u64 = 4_924_922_222;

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

/// Which build `charon-player run` should use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Channel {
    /// Whatever production serves right now.
    #[default]
    Latest,
    /// The build that was current before the last update.
    Previous,
}

/// Engine that runs `WebClient.wasm` (`charon-player run --backend`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Backend {
    /// Compiled ahead of time with LLVM: roughly twice the frame rate. The first launch of each
    /// client build compiles for a couple of minutes. Falls back to Wasmtime when unavailable.
    #[default]
    Llvm,
    /// Wasmtime (Cranelift): compiles in seconds with less memory; slower in game.
    Wasmtime,
}

impl Backend {
    pub(crate) fn as_arg(self) -> &'static str {
        match self {
            Self::Llvm => "llvm",
            Self::Wasmtime => "wasmtime",
        }
    }
}

/// Frame-rate targets offered in the UI (`None` = the client's default, which the in-game
/// Maximum Frame Rate setting still changes). The web client stops at 240.
pub(crate) const MAX_FPS_CHOICES: &[Option<u32>] =
    &[None, Some(60), Some(120), Some(144), Some(240)];

/// Wasm memory choices offered in the UI, in MiB.
pub(crate) const MEMORY_CHOICES: &[u32] = &[2048, 3072, 4096];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub(crate) place: u64,
    pub(crate) channel: Channel,
    /// Graphics overrides switched off by the user (absent = on).
    pub(crate) graphics_off: BTreeMap<String, bool>,
    pub(crate) memory_mb: u32,
    /// `--max-fps`; `None` leaves the frame-rate target to the client.
    pub(crate) max_fps: Option<u32>,
    pub(crate) show_debug: bool,
    pub(crate) backend: Backend,
    /// LLVM-unavailable reason the user acknowledged; the notice stays hidden until it changes.
    pub(crate) llvm_notice_dismissed: Option<String>,
    pub(crate) versions: VersionStore,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            place: DEFAULT_PLACE,
            channel: Channel::Latest,
            graphics_off: BTreeMap::new(),
            memory_mb: 4096,
            max_fps: None,
            show_debug: false,
            backend: Backend::default(),
            llvm_notice_dismissed: None,
            versions: VersionStore::default(),
        }
    }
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

    /// Arguments after `charon-player`.
    pub(crate) fn run_args(&self, cache_dir: &Path, cookie_stdin: bool) -> Vec<String> {
        let mut args = vec![
            "run".into(),
            "--window".into(),
            "--cache".into(),
            cache_dir.to_string_lossy().into_owned(),
            "--place".into(),
            self.place.to_string(),
            "--memory-mb".into(),
            self.memory_mb.to_string(),
            "--backend".into(),
            self.backend.as_arg().into(),
        ];
        if cookie_stdin {
            args.push("--cookie-stdin".into());
        }
        if let Some(v) = self.pinned_build() {
            args.extend(["--client-version".into(), v.to_owned()]);
        }
        // All on is charon-player's default. Otherwise turn the set off and re-add the chosen groups.
        if GRAPHICS_OVERRIDES.iter().any(|o| !self.graphics_on(o.id)) {
            args.push("--no-desktop-graphics".into());
            for o in GRAPHICS_OVERRIDES.iter().filter(|o| self.graphics_on(o.id)) {
                for (k, v) in o.flags {
                    args.extend(["--fflag".into(), format!("{k}={v}")]);
                }
            }
        }
        if let Some(fps) = self.max_fps {
            args.extend(["--max-fps".into(), fps.to_string()]);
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
        let args = s.run_args(Path::new("/tmp/cache"), true);
        assert!(args.windows(2).any(|w| w == ["--cache", "/tmp/cache"]));
        assert!(args.iter().any(|a| a == "--cookie-stdin"));
        assert!(!args.iter().any(|a| a == "--no-desktop-graphics"));
        assert!(!args.iter().any(|a| a == "--client-version"));
        assert!(!args.iter().any(|a| a == "--max-fps"));
    }

    #[test]
    fn max_fps_choice_becomes_an_arg() {
        let s = Settings {
            max_fps: Some(240),
            ..Settings::default()
        };
        assert!(
            s.run_args(Path::new("/tmp/cache"), false)
                .join(" ")
                .contains("--max-fps 240")
        );
    }

    #[test]
    fn disabling_one_group_keeps_the_others() {
        let mut s = Settings::default();
        s.set_graphics("native-resolution", false);
        let args = s.run_args(Path::new("/tmp/cache"), false).join(" ");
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
            s.run_args(Path::new("/tmp/cache"), false)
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

    proptest::proptest! {
        #[test]
        fn parse_place_finds_the_id_in_any_paste(id in 1u64..u64::MAX, junk in "[a-zA-Z-]{0,12}") {
            proptest::prop_assert_eq!(parse_place(&format!(" {id} ")), Some(id));
            proptest::prop_assert_eq!(
                parse_place(&format!("https://www.example.com/games/{id}/{junk}")),
                Some(id)
            );
        }

        #[test]
        fn parse_place_never_panics(s in "\\PC{0,40}") {
            let _ = parse_place(&s);
        }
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
