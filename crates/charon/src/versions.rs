//! Which client builds the manager knows about.
//!
//! charon keeps exactly two builds: the current one and the one it replaced. When a newer build
//! shows up, the current build becomes the previous one and the old previous build is dropped,
//! so users can always roll back one step but the cache never grows.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A downloaded client build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Build {
    /// `clientVersionUpload`, e.g. `version-aef21dbbee1e453e`.
    pub(crate) upload: String,
    /// When the manager first saw this build (Unix seconds).
    pub(crate) seen_at: u64,
}

/// The current build and the one before it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct VersionStore {
    pub(crate) current: Option<Build>,
    pub(crate) previous: Option<Build>,
}

impl VersionStore {
    /// Records that `upload` is the newest build. Returns the build that fell out of the store
    /// (whose cache can be deleted), if any.
    pub(crate) fn observe(&mut self, upload: &str, now: u64) -> Option<Build> {
        if self.current.as_ref().is_some_and(|b| b.upload == upload) {
            return None;
        }
        // Rolling forward onto what was the previous build: swap instead of losing the current.
        if self.previous.as_ref().is_some_and(|b| b.upload == upload) {
            std::mem::swap(&mut self.current, &mut self.previous);
            return None;
        }
        let new = Build {
            upload: upload.to_owned(),
            seen_at: now,
        };
        let evicted = self.previous.take();
        self.previous = self.current.replace(new);
        evicted
    }

    /// Catches up with the builds `charon run` has downloaded into `<cache>/webclient`.
    ///
    /// An empty store takes the two newest builds. Otherwise a build newer than the current one
    /// counts as an update: it becomes current and the build that falls out is deleted from the
    /// cache, so only the current and previous builds stay on disk.
    pub(crate) fn sync_with_cache(&mut self, cache_dir: &Path) {
        let mut builds = cached_builds(cache_dir);
        builds.sort_by_key(|b| std::cmp::Reverse(b.seen_at));
        if self.current.is_none() {
            let mut builds = builds.into_iter();
            self.current = builds.next();
            self.previous = builds.next();
            return;
        }
        let Some(newest) = builds.iter().find(|b| {
            ![&self.current, &self.previous]
                .into_iter()
                .flatten()
                .any(|known| known.upload == b.upload)
        }) else {
            return;
        };
        let newer = self
            .current
            .as_ref()
            .is_some_and(|c| newest.seen_at > c.seen_at);
        if !newer {
            return;
        }
        if let Some(evicted) = self.observe(&newest.upload, newest.seen_at) {
            let dir = cache_dir.join("webclient").join(&evicted.upload);
            // Best effort: a missing directory is already what we want.
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Build directories under `<cache>/webclient`, with their modification time as `seen_at`.
fn cached_builds(cache_dir: &Path) -> Vec<Build> {
    let Ok(entries) = std::fs::read_dir(cache_dir.join("webclient")) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let upload = e.file_name().into_string().ok()?;
            if !upload.starts_with("version-") || !e.file_type().ok()?.is_dir() {
                return None;
            }
            let seen_at = e.metadata().and_then(|m| m.modified()).map_or(0, unix_secs);
            Some(Build { upload, seen_at })
        })
        .collect()
}

pub(crate) fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// "3 days ago"-style age of a Unix timestamp.
pub(crate) fn age(then: u64, now: u64) -> String {
    let s = now.saturating_sub(then);
    match s {
        0..60 => "just now".into(),
        60..3_600 => plural(s / 60, "minute"),
        3_600..86_400 => plural(s / 3_600, "hour"),
        _ => plural(s / 86_400, "day"),
    }
}

fn plural(n: u64, unit: &str) -> String {
    if n == 1 {
        format!("1 {unit} ago")
    } else {
        format!("{n} {unit}s ago")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uploads(s: &VersionStore) -> (Option<&str>, Option<&str>) {
        (
            s.current.as_ref().map(|b| b.upload.as_str()),
            s.previous.as_ref().map(|b| b.upload.as_str()),
        )
    }

    #[test]
    fn keeps_only_one_previous_build() {
        let mut s = VersionStore::default();
        assert_eq!(s.observe("version-a", 1), None);
        assert_eq!(s.observe("version-b", 2), None);
        assert_eq!(uploads(&s), (Some("version-b"), Some("version-a")));
        let evicted = s.observe("version-c", 3);
        assert_eq!(evicted.map(|b| b.upload), Some("version-a".into()));
        assert_eq!(uploads(&s), (Some("version-c"), Some("version-b")));
    }

    #[test]
    fn same_build_is_a_no_op_and_rollback_swaps() {
        let mut s = VersionStore::default();
        s.observe("version-a", 1);
        s.observe("version-b", 2);
        assert_eq!(s.observe("version-b", 3), None);
        assert_eq!(s.observe("version-a", 4), None);
        assert_eq!(uploads(&s), (Some("version-a"), Some("version-b")));
    }

    #[test]
    fn sync_promotes_a_newer_cached_build_and_drops_the_oldest() {
        let dir = std::env::temp_dir().join(format!("charon-manager-test-{}", std::process::id()));
        let web = dir.join("webclient");
        let _ = std::fs::remove_dir_all(&dir);
        for v in ["version-a", "version-b"] {
            std::fs::create_dir_all(web.join(v)).expect("mkdir");
        }
        let mut s = VersionStore::default();
        s.observe("version-a", 0);
        s.observe("version-b", 1);
        // version-c has a real mtime, far newer than seen_at 1.
        std::fs::create_dir_all(web.join("version-c")).expect("mkdir");
        s.sync_with_cache(&dir);
        assert_eq!(uploads(&s), (Some("version-c"), Some("version-b")));
        assert!(!web.join("version-a").exists());
        assert!(web.join("version-b").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    proptest::proptest! {
        /// Whatever order builds show up in, the store holds two different builds at most, and
        /// every build that leaves it is returned, so its cache directory gets deleted.
        #[test]
        fn no_build_leaks_out_of_the_store(seq in proptest::collection::vec(0u8..5, 0..40)) {
            let mut s = VersionStore::default();
            let held = |s: &VersionStore| -> Vec<String> {
                [&s.current, &s.previous].into_iter().flatten().map(|b| b.upload.clone()).collect()
            };
            for (t, v) in seq.iter().enumerate() {
                let upload = format!("version-{v}");
                let before = held(&s);
                let evicted = s.observe(&upload, t as u64);
                let after = held(&s);

                proptest::prop_assert_eq!(after.first(), Some(&upload));
                proptest::prop_assert!(after.len() < 2 || after[0] != after[1]);
                let lost: Vec<_> = before.iter().filter(|b| !after.contains(b)).collect();
                proptest::prop_assert_eq!(lost, evicted.iter().map(|b| &b.upload).collect::<Vec<_>>());
            }
        }
    }
}
