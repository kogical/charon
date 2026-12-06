//! Pure-Rust embedded Turso database (`manager.db`) and shared async Tokio runtime bridge.
//!
//! Stores manager preferences, cached client build slots, and last-validated account metadata.
//! Raw `.ROBLOSECURITY` cookies are never stored here; they live exclusively in
//! `<workdir>/.secrets/roblosecurity` (mode `0600`).

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, anyhow};
use turso::Builder;

use crate::auth::AuthenticatedUser;
use crate::settings::{Channel, Settings, is_charon_workspace};
use crate::versions::Build;

static TOKIO_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Shared multi-threaded Tokio runtime used by `turso`, `reqwest`, and CDP `WebSockets`.
pub(crate) fn tokio_handle() -> &'static tokio::runtime::Handle {
    TOKIO_RT
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .thread_name("charon-manager-io")
                .build()
                .unwrap_or_else(|e| panic!("failed to start tokio runtime: {e}"))
        })
        .handle()
}

/// Runs a future on the shared Tokio runtime and returns a future that can be awaited from
/// GPUI's `cx.spawn(...)` without blocking the UI thread.
pub(crate) fn spawn_tokio<F, T>(fut: F) -> impl Future<Output = anyhow::Result<T>>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio_handle().spawn(async move {
        let _ = tx.send(fut.await);
    });
    async move {
        rx.await
            .map_err(|_| anyhow!("background async task dropped before completing"))
    }
}

/// Blocks on a short startup future on the shared Tokio runtime.
pub(crate) fn block_on_tokio<F: Future>(fut: F) -> F::Output {
    tokio_handle().block_on(fut)
}

/// Handle to the local Turso database (`$XDG_CONFIG_HOME/charon/manager.db`).
#[derive(Clone)]
pub(crate) struct ManagerDb {
    db: Arc<turso::Database>,
}

impl std::fmt::Debug for ManagerDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagerDb").finish_non_exhaustive()
    }
}

impl ManagerDb {
    /// Default database path: `$XDG_CONFIG_HOME/charon/manager.db` (or `~/.config/...`).
    pub(crate) fn default_path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("charon").join("manager.db")
    }

    /// Opens (or creates) the local Turso database and ensures all tables exist.
    pub(crate) async fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(dir)
                .await
                .with_context(|| format!("creating {}", dir.display()))?;
        }
        let path_str = path.to_string_lossy().into_owned();
        let db = Builder::new_local(&path_str)
            .build()
            .await
            .with_context(|| format!("opening turso database at {}", path.display()))?;

        let this = Self { db: Arc::new(db) };
        this.init_schema().await?;
        Ok(this)
    }

    async fn init_schema(&self) -> anyhow::Result<()> {
        let conn = self.db.connect().context("connecting to turso db")?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS preferences (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL
            )",
            (),
        )
        .await
        .context("creating preferences table")?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS client_versions (
                slot TEXT PRIMARY KEY NOT NULL,
                upload TEXT NOT NULL,
                seen_at INTEGER NOT NULL
            )",
            (),
        )
        .await
        .context("creating client_versions table")?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS account (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                user_id INTEGER NOT NULL,
                username TEXT NOT NULL,
                display_name TEXT NOT NULL,
                validated_at INTEGER NOT NULL
            )",
            (),
        )
        .await
        .context("creating account table")?;
        Ok(())
    }

    /// Loads saved settings from Turso, falling back to defaults for any unset keys.
    pub(crate) async fn load_settings(&self) -> anyhow::Result<Settings> {
        let conn = self.db.connect().context("connecting to turso db")?;
        let mut settings = Settings::default();

        let mut rows = conn
            .query("SELECT key, value FROM preferences", ())
            .await
            .context("querying preferences")?;
        while let Some(row) = rows.next().await.context("reading preference row")? {
            let key: String = row.get(0).context("reading preference key")?;
            let value: String = row.get(1).context("reading preference value")?;
            match key.as_str() {
                "workdir" if !value.is_empty() => settings.workdir = PathBuf::from(value),
                "place" => {
                    if let Ok(place) = value.parse::<u64>()
                        && place > 0
                    {
                        settings.place = place;
                    }
                }
                "channel" => {
                    settings.channel = match value.as_str() {
                        "previous" => Channel::Previous,
                        _ => Channel::Latest,
                    };
                }
                "memory_mb" => {
                    if let Ok(mb) = value.parse::<u32>() {
                        settings.memory_mb = mb;
                    }
                }
                "show_debug" => settings.show_debug = value == "true",
                "graphics_off" => {
                    if let Ok(map) = serde_json::from_str::<BTreeMap<String, bool>>(&value) {
                        settings.graphics_off = map;
                    }
                }
                _ => {}
            }
        }

        let mut vrows = conn
            .query("SELECT slot, upload, seen_at FROM client_versions", ())
            .await
            .context("querying client_versions")?;
        while let Some(row) = vrows.next().await.context("reading version row")? {
            let slot: String = row.get(0).context("reading version slot")?;
            let upload: String = row.get(1).context("reading version upload")?;
            let seen_at: i64 = row.get(2).context("reading version seen_at")?;
            let build = Build {
                upload,
                seen_at: u64::try_from(seen_at).unwrap_or(0),
            };
            match slot.as_str() {
                "current" => settings.versions.current = Some(build),
                "previous" => settings.versions.previous = Some(build),
                _ => {}
            }
        }

        if let Ok(cwd) = std::env::current_dir()
            && is_charon_workspace(&cwd)
        {
            settings.workdir = cwd;
        }
        let cache = settings.cache_dir();
        settings.versions.sync_with_cache(&cache);
        Ok(settings)
    }

    /// Persists all settings and version slots into Turso.
    pub(crate) async fn save_settings(&self, settings: &Settings) -> anyhow::Result<()> {
        let conn = self.db.connect().context("connecting to turso db")?;
        let channel = match settings.channel {
            Channel::Latest => "latest",
            Channel::Previous => "previous",
        };
        let graphics_off =
            serde_json::to_string(&settings.graphics_off).context("serializing graphics_off")?;

        let pairs: [(&str, String); 6] = [
            ("workdir", settings.workdir.to_string_lossy().into_owned()),
            ("place", settings.place.to_string()),
            ("channel", channel.to_owned()),
            ("memory_mb", settings.memory_mb.to_string()),
            (
                "show_debug",
                if settings.show_debug { "true" } else { "false" }.to_owned(),
            ),
            ("graphics_off", graphics_off),
        ];

        for (key, value) in pairs {
            conn.execute(
                "INSERT INTO preferences (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                (key, value),
            )
            .await
            .with_context(|| format!("saving preference {key}"))?;
        }

        self.save_version_slot(&conn, "current", settings.versions.current.as_ref())
            .await?;
        self.save_version_slot(&conn, "previous", settings.versions.previous.as_ref())
            .await?;
        Ok(())
    }

    async fn save_version_slot(
        &self,
        conn: &turso::Connection,
        slot: &str,
        build: Option<&Build>,
    ) -> anyhow::Result<()> {
        match build {
            Some(b) => {
                let seen_at = i64::try_from(b.seen_at).unwrap_or(i64::MAX);
                conn.execute(
                    "INSERT INTO client_versions (slot, upload, seen_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(slot) DO UPDATE SET upload = excluded.upload, seen_at = excluded.seen_at",
                    (slot, b.upload.as_str(), seen_at),
                )
                .await
                .with_context(|| format!("saving version slot {slot}"))?;
            }
            None => {
                conn.execute("DELETE FROM client_versions WHERE slot = ?1", [slot])
                    .await
                    .with_context(|| format!("clearing version slot {slot}"))?;
            }
        }
        Ok(())
    }

    /// Saves the last validated Roblox account metadata (never stores the cookie).
    pub(crate) async fn save_account(&self, user: &AuthenticatedUser) -> anyhow::Result<()> {
        let conn = self.db.connect().context("connecting to turso db")?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        let user_id = i64::try_from(user.id).unwrap_or(i64::MAX);
        conn.execute(
            "INSERT INTO account (id, user_id, username, display_name, validated_at)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
               user_id = excluded.user_id,
               username = excluded.username,
               display_name = excluded.display_name,
               validated_at = excluded.validated_at",
            (user_id, user.name.as_str(), user.display_name.as_str(), now),
        )
        .await
        .context("saving account metadata")?;
        Ok(())
    }

    /// Clears cached account metadata (e.g. on sign out or expired session).
    pub(crate) async fn clear_account(&self) -> anyhow::Result<()> {
        let conn = self.db.connect().context("connecting to turso db")?;
        conn.execute("DELETE FROM account WHERE id = 1", ())
            .await
            .context("clearing account metadata")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn round_trips_settings_and_account_in_turso() {
        let dir = std::env::temp_dir().join(format!("charon-turso-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("manager.db");

        let db = ManagerDb::open(&path).await.expect("open db");
        let mut s = Settings {
            place: 4_924_922_222,
            channel: Channel::Previous,
            memory_mb: 3072,
            show_debug: true,
            ..Settings::default()
        };
        s.set_graphics("full-quality-level", false);
        s.versions.observe("version-old", 100);
        s.versions.observe("version-new", 200);

        db.save_settings(&s).await.expect("save settings");
        let loaded = db.load_settings().await.expect("load settings");
        assert_eq!(loaded.place, 4_924_922_222);
        assert_eq!(loaded.channel, Channel::Previous);
        assert_eq!(loaded.memory_mb, 3072);
        assert!(loaded.show_debug);
        assert!(!loaded.graphics_on("full-quality-level"));

        let user = AuthenticatedUser {
            id: 42,
            name: "testuser".into(),
            display_name: "Test User".into(),
        };
        db.save_account(&user).await.expect("save account");
        db.clear_account().await.expect("clear account");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
