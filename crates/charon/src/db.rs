//! Pure-Rust embedded Turso state database (`state.db`), versioned SQL migrations, and shared
//! async Tokio runtime bridge.
//!
//! Stores preferences, cached client build slots, and multi-account metadata.
//! Raw `.ROBLOSECURITY` cookies are never stored here; they live exclusively in
//! `$XDG_DATA_HOME/com.kogical.charon/secrets/<user_id>` (mode `0600`).

use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, anyhow};
use turso::Builder;

use crate::auth::AuthenticatedUser;
use crate::paths;
use crate::settings::{Backend, Channel, Settings};
use crate::versions::Build;

static TOKIO_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Embedded, append-only SQL migrations applied in ascending version order on database open.
const MIGRATIONS: &[(i64, &str, &str)] =
    &[(1, "0001_init", include_str!("../migrations/0001_init.sql"))];

/// Shared multi-threaded Tokio runtime used by `turso`, `reqwest`, and CDP `WebSockets`.
pub(crate) fn tokio_handle() -> &'static tokio::runtime::Handle {
    TOKIO_RT
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .thread_name("charon-io")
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

/// Account metadata persisted in `state.db` (cookie is stored separately under `secrets/<user_id>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredAccount {
    pub(crate) user: AuthenticatedUser,
    pub(crate) validated_at: u64,
    pub(crate) is_active: bool,
}

/// Handle to the local Turso database (`$XDG_DATA_HOME/com.kogical.charon/state.db`).
#[derive(Clone)]
pub(crate) struct ManagerDb {
    db: Arc<turso::Database>,
}

impl std::fmt::Debug for ManagerDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagerDb").finish_non_exhaustive()
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

impl ManagerDb {
    /// Default database path: `$XDG_DATA_HOME/com.kogical.charon/state.db`.
    pub(crate) fn default_path() -> PathBuf {
        paths::state_db_path()
    }

    /// Opens (or creates) the local Turso database and applies any pending SQL migrations.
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
        this.run_migrations().await?;
        Ok(this)
    }

    async fn run_migrations(&self) -> anyhow::Result<()> {
        let conn = self.db.connect().context("connecting to turso db")?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                applied_at INTEGER NOT NULL
            )",
            (),
        )
        .await
        .context("creating schema_migrations table")?;

        let mut applied = HashSet::new();
        let mut rows = conn
            .query("SELECT version FROM schema_migrations", ())
            .await
            .context("querying schema_migrations")?;
        while let Some(row) = rows.next().await.context("reading migration row")? {
            let version: i64 = row.get(0).context("reading migration version")?;
            applied.insert(version);
        }

        for &(version, name, sql) in MIGRATIONS {
            if applied.contains(&version) {
                continue;
            }
            conn.execute("BEGIN", ())
                .await
                .with_context(|| format!("starting transaction for migration {name}"))?;
            let result: anyhow::Result<()> = async {
                for stmt in split_sql_statements(sql) {
                    conn.execute(stmt, ())
                        .await
                        .with_context(|| format!("applying migration {name}: {stmt}"))?;
                }
                conn.execute(
                    "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
                    (version, name, unix_now()),
                )
                .await
                .with_context(|| format!("recording migration {name}"))?;
                Ok(())
            }
            .await;

            match result {
                Ok(()) => {
                    conn.execute("COMMIT", ())
                        .await
                        .with_context(|| format!("committing migration {name}"))?;
                }
                Err(e) => {
                    let _ = conn.execute("ROLLBACK", ()).await;
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// Loads saved settings from Turso, falling back to defaults for any unset keys.
    pub(crate) async fn load_settings(&self, cache_dir: &Path) -> anyhow::Result<Settings> {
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
                "max_fps" => settings.max_fps = value.parse::<u32>().ok(),
                "backend" => {
                    settings.backend = match value.as_str() {
                        "wasmtime" => Backend::Wasmtime,
                        _ => Backend::Llvm,
                    };
                }
                "llvm_notice_dismissed" => settings.llvm_notice_dismissed = Some(value),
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

        settings.versions.sync_with_cache(cache_dir);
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
            ("place", settings.place.to_string()),
            ("channel", channel.to_owned()),
            ("memory_mb", settings.memory_mb.to_string()),
            (
                "show_debug",
                if settings.show_debug { "true" } else { "false" }.to_owned(),
            ),
            ("graphics_off", graphics_off),
            ("backend", settings.backend.as_arg().to_owned()),
        ];
        // Optional preferences: a `None` deletes the row, so loading leaves the default.
        let optional: [(&str, Option<String>); 2] = [
            ("max_fps", settings.max_fps.map(|fps| fps.to_string())),
            (
                "llvm_notice_dismissed",
                settings.llvm_notice_dismissed.clone(),
            ),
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
        for (key, value) in optional {
            let result = match value {
                Some(value) => {
                    conn.execute(
                        "INSERT INTO preferences (key, value) VALUES (?1, ?2)
                         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                        (key, value),
                    )
                    .await
                }
                None => {
                    conn.execute("DELETE FROM preferences WHERE key = ?1", [key])
                        .await
                }
            };
            result.with_context(|| format!("saving preference {key}"))?;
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

    /// Lists all stored accounts, active account first, then most recently validated.
    pub(crate) async fn list_accounts(&self) -> anyhow::Result<Vec<StoredAccount>> {
        let conn = self.db.connect().context("connecting to turso db")?;
        Self::list_accounts_on(&conn).await
    }

    async fn list_accounts_on(conn: &turso::Connection) -> anyhow::Result<Vec<StoredAccount>> {
        let mut rows = conn
            .query(
                "SELECT user_id, username, display_name, validated_at, is_active
                 FROM accounts
                 ORDER BY is_active DESC, validated_at DESC",
                (),
            )
            .await
            .context("querying accounts")?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await.context("reading account row")? {
            let user_id: i64 = row.get(0).context("reading user_id")?;
            let username: String = row.get(1).context("reading username")?;
            let display_name: String = row.get(2).context("reading display_name")?;
            let validated_at: i64 = row.get(3).context("reading validated_at")?;
            let is_active: i64 = row.get(4).context("reading is_active")?;
            out.push(StoredAccount {
                user: AuthenticatedUser {
                    id: u64::try_from(user_id).unwrap_or(0),
                    name: username,
                    display_name,
                },
                validated_at: u64::try_from(validated_at).unwrap_or(0),
                is_active: is_active != 0,
            });
        }
        Ok(out)
    }

    /// Inserts or updates an account and marks it as the sole active account.
    pub(crate) async fn upsert_account_and_activate(
        &self,
        user: &AuthenticatedUser,
    ) -> anyhow::Result<Vec<StoredAccount>> {
        let conn = self.db.connect().context("connecting to turso db")?;
        let now = unix_now();
        let user_id = i64::try_from(user.id).unwrap_or(i64::MAX);
        conn.execute("UPDATE accounts SET is_active = 0", ())
            .await
            .context("clearing active account flag")?;
        conn.execute(
            "INSERT INTO accounts (user_id, username, display_name, validated_at, is_active)
             VALUES (?1, ?2, ?3, ?4, 1)
             ON CONFLICT(user_id) DO UPDATE SET
               username = excluded.username,
               display_name = excluded.display_name,
               validated_at = excluded.validated_at,
               is_active = 1",
            (user_id, user.name.as_str(), user.display_name.as_str(), now),
        )
        .await
        .context("upserting account metadata")?;
        Self::list_accounts_on(&conn).await
    }

    /// Switches the active account to `user_id`.
    pub(crate) async fn set_active_account(
        &self,
        user_id: u64,
    ) -> anyhow::Result<Vec<StoredAccount>> {
        let conn = self.db.connect().context("connecting to turso db")?;
        let uid = i64::try_from(user_id).unwrap_or(i64::MAX);
        conn.execute("UPDATE accounts SET is_active = 0", ())
            .await
            .context("clearing active account flag")?;
        conn.execute(
            "UPDATE accounts SET is_active = 1 WHERE user_id = ?1",
            [uid],
        )
        .await
        .context("activating account")?;
        Self::list_accounts_on(&conn).await
    }

    /// Removes an account from `state.db`. If it was active and another account exists, the most
    /// recently validated remaining account becomes active.
    pub(crate) async fn remove_account(&self, user_id: u64) -> anyhow::Result<Vec<StoredAccount>> {
        let conn = self.db.connect().context("connecting to turso db")?;
        let uid = i64::try_from(user_id).unwrap_or(i64::MAX);
        conn.execute("DELETE FROM accounts WHERE user_id = ?1", [uid])
            .await
            .context("removing account metadata")?;

        let accounts = Self::list_accounts_on(&conn).await?;
        if !accounts.iter().any(|a| a.is_active)
            && let Some(next) = accounts.first()
        {
            let next_uid = i64::try_from(next.user.id).unwrap_or(i64::MAX);
            conn.execute(
                "UPDATE accounts SET is_active = 1 WHERE user_id = ?1",
                [next_uid],
            )
            .await
            .context("promoting fallback active account")?;
            return Self::list_accounts_on(&conn).await;
        }
        Ok(accounts)
    }
}

#[cfg(test)]
fn s_with_synced_versions(s: &Settings, cache_dir: &Path) -> Settings {
    let mut s = s.clone();
    s.versions.sync_with_cache(cache_dir);
    s
}

fn split_sql_statements(sql: &str) -> Vec<&str> {
    sql.split(';')
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.lines()
                    .any(|l| !l.trim().is_empty() && !l.trim().starts_with("--"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn round_trips_settings_and_multi_account_in_turso() {
        let dir = std::env::temp_dir().join(format!("charon-turso-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("state.db");
        let cache_dir = dir.join("cache");

        drop(ManagerDb::open(&path).await.expect("open db"));
        // Opening a second time must be idempotent with migrations already applied.
        let db = ManagerDb::open(&path).await.expect("reopen db");

        let mut s = Settings {
            place: 4_924_922_222,
            channel: Channel::Previous,
            memory_mb: 3072,
            show_debug: true,
            max_fps: Some(144),
            backend: Backend::Wasmtime,
            llvm_notice_dismissed: Some("no ld.lld".into()),
            ..Settings::default()
        };
        s.set_graphics("full-quality-level", false);
        s.versions.observe("version-old", 100);
        s.versions.observe("version-new", 200);

        db.save_settings(&s).await.expect("save settings");
        let loaded = db.load_settings(&cache_dir).await.expect("load settings");
        assert_eq!(loaded.place, 4_924_922_222);
        assert_eq!(loaded.channel, Channel::Previous);
        assert_eq!(loaded.memory_mb, 3072);
        assert!(loaded.show_debug);
        assert!(!loaded.graphics_on("full-quality-level"));
        assert_eq!(loaded, s_with_synced_versions(&s, &cache_dir));

        // Clearing optional preferences must not leave the old values behind.
        let cleared = Settings {
            max_fps: None,
            llvm_notice_dismissed: None,
            ..loaded
        };
        db.save_settings(&cleared)
            .await
            .expect("save cleared settings");
        let loaded = db.load_settings(&cache_dir).await.expect("reload settings");
        assert_eq!(loaded.max_fps, None);
        assert_eq!(loaded.llvm_notice_dismissed, None);
        assert_eq!(loaded.backend, Backend::Wasmtime);

        let alice = AuthenticatedUser {
            id: 42,
            name: "alice".into(),
            display_name: "Alice".into(),
        };
        let bob = AuthenticatedUser {
            id: 99,
            name: "bob".into(),
            display_name: "Bob".into(),
        };

        let list = db
            .upsert_account_and_activate(&alice)
            .await
            .expect("add alice");
        assert_eq!(list.len(), 1);
        assert!(list[0].is_active);
        assert_eq!(list[0].user.id, 42);

        let list = db.upsert_account_and_activate(&bob).await.expect("add bob");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].user.id, 99);
        assert!(list[0].is_active);
        assert!(!list[1].is_active);

        let list = db.set_active_account(42).await.expect("switch to alice");
        assert_eq!(list[0].user.id, 42);
        assert!(list[0].is_active);

        let list = db.remove_account(42).await.expect("remove alice");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].user.id, 99);
        assert!(list[0].is_active);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
