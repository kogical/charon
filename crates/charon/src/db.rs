//! Embedded SQLite state database (`state.db`, the system `libsqlite3`), versioned SQL
//! migrations, and the shared async Tokio runtime bridge.
//!
//! Stores preferences, cached client build slots, and multi-account metadata.
//! Raw `.ROBLOSECURITY` cookies are never stored here; they live exclusively in
//! `$XDG_DATA_HOME/com.kogical.charon/secrets/<user_id>` (mode `0600`).

use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, anyhow};
use rusqlite::{Connection, OptionalExtension as _, Transaction, params};

use crate::auth::AuthenticatedUser;
use crate::paths;
use crate::settings::{Backend, Channel, Settings};
use crate::versions::Build;

static TOKIO_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Embedded, append-only SQL migrations applied in ascending version order on database open.
const MIGRATIONS: &[(i64, &str, &str)] =
    &[(1, "0001_init", include_str!("../migrations/0001_init.sql"))];

const UPSERT_PREFERENCE: &str = "INSERT INTO preferences (key, value) VALUES (?1, ?2)
     ON CONFLICT(key) DO UPDATE SET value = excluded.value";

/// Shared multi-threaded Tokio runtime used by the state database, `reqwest`, and CDP `WebSockets`.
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

/// Handle to the local state database (`$XDG_DATA_HOME/com.kogical.charon/state.db`).
///
/// `rusqlite` is synchronous, so every call runs on Tokio's blocking pool.
#[derive(Clone)]
pub(crate) struct ManagerDb {
    conn: Arc<Mutex<Connection>>,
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

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

impl ManagerDb {
    /// Default database path: `$XDG_DATA_HOME/com.kogical.charon/state.db`.
    pub(crate) fn default_path() -> PathBuf {
        paths::state_db_path()
    }

    /// Opens (or creates) the local database and applies any pending SQL migrations.
    pub(crate) async fn open(path: &Path) -> anyhow::Result<Self> {
        let path = path.to_path_buf();
        let conn = tokio_handle()
            .spawn_blocking(move || -> anyhow::Result<Connection> {
                if let Some(dir) = path.parent()
                    && !dir.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(dir)
                        .with_context(|| format!("creating {}", dir.display()))?;
                }
                let mut conn = Connection::open(&path)
                    .with_context(|| format!("opening state database at {}", path.display()))?;
                // Files written by earlier releases (Turso) are already in WAL mode.
                conn.pragma_update(None, "journal_mode", "WAL")
                    .context("enabling WAL")?;
                run_migrations(&mut conn)?;
                Ok(conn)
            })
            .await
            .context("state database task panicked")??;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Runs `f` with the connection on Tokio's blocking pool.
    async fn with_conn<T, F>(&self, f: F) -> anyhow::Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio_handle()
            .spawn_blocking(move || {
                let mut conn = conn
                    .lock()
                    .map_err(|_| anyhow!("state database lock poisoned"))?;
                f(&mut conn)
            })
            .await
            .context("state database task panicked")?
    }

    /// Loads saved settings, falling back to defaults for any unset keys.
    pub(crate) async fn load_settings(&self, cache_dir: &Path) -> anyhow::Result<Settings> {
        let mut settings = self.with_conn(load_settings_on).await?;
        settings.versions.sync_with_cache(cache_dir);
        Ok(settings)
    }

    /// Persists all settings and version slots in one transaction.
    pub(crate) async fn save_settings(&self, settings: &Settings) -> anyhow::Result<()> {
        let settings = settings.clone();
        self.with_conn(move |conn| {
            let tx = conn
                .transaction()
                .context("starting settings transaction")?;
            save_settings_on(&tx, &settings)?;
            tx.commit().context("committing settings")
        })
        .await
    }

    /// Lists all stored accounts, active account first, then most recently validated.
    pub(crate) async fn list_accounts(&self) -> anyhow::Result<Vec<StoredAccount>> {
        self.with_conn(|conn| list_accounts_on(conn)).await
    }

    /// Inserts or updates an account and marks it as the sole active account.
    pub(crate) async fn upsert_account_and_activate(
        &self,
        user: &AuthenticatedUser,
    ) -> anyhow::Result<Vec<StoredAccount>> {
        let user = user.clone();
        self.with_conn(move |conn| {
            let tx = conn.transaction().context("starting account transaction")?;
            tx.execute("UPDATE accounts SET is_active = 0", [])
                .context("clearing active account flag")?;
            tx.execute(
                "INSERT INTO accounts (user_id, username, display_name, validated_at, is_active)
                 VALUES (?1, ?2, ?3, ?4, 1)
                 ON CONFLICT(user_id) DO UPDATE SET
                   username = excluded.username,
                   display_name = excluded.display_name,
                   validated_at = excluded.validated_at,
                   is_active = 1",
                params![to_i64(user.id), user.name, user.display_name, unix_now()],
            )
            .context("upserting account metadata")?;
            tx.commit().context("committing account")?;
            list_accounts_on(conn)
        })
        .await
    }

    /// Switches the active account to `user_id`.
    pub(crate) async fn set_active_account(
        &self,
        user_id: u64,
    ) -> anyhow::Result<Vec<StoredAccount>> {
        self.with_conn(move |conn| {
            let tx = conn.transaction().context("starting account transaction")?;
            tx.execute("UPDATE accounts SET is_active = 0", [])
                .context("clearing active account flag")?;
            tx.execute(
                "UPDATE accounts SET is_active = 1 WHERE user_id = ?1",
                [to_i64(user_id)],
            )
            .context("activating account")?;
            tx.commit().context("committing active account")?;
            list_accounts_on(conn)
        })
        .await
    }

    /// Removes an account from `state.db`. If it was active and another account exists, the most
    /// recently validated remaining account becomes active.
    pub(crate) async fn remove_account(&self, user_id: u64) -> anyhow::Result<Vec<StoredAccount>> {
        self.with_conn(move |conn| {
            let tx = conn.transaction().context("starting account transaction")?;
            tx.execute("DELETE FROM accounts WHERE user_id = ?1", [to_i64(user_id)])
                .context("removing account metadata")?;
            let has_active = tx
                .query_row(
                    "SELECT 1 FROM accounts WHERE is_active = 1 LIMIT 1",
                    [],
                    |_| Ok(()),
                )
                .optional()
                .context("checking active account")?
                .is_some();
            if !has_active {
                tx.execute(
                    "UPDATE accounts SET is_active = 1 WHERE user_id =
                       (SELECT user_id FROM accounts ORDER BY validated_at DESC LIMIT 1)",
                    [],
                )
                .context("promoting fallback active account")?;
            }
            tx.commit().context("committing account removal")?;
            list_accounts_on(conn)
        })
        .await
    }
}

fn run_migrations(conn: &mut Connection) -> anyhow::Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            applied_at INTEGER NOT NULL
        )",
        [],
    )
    .context("creating schema_migrations table")?;

    let applied: HashSet<i64> = conn
        .prepare("SELECT version FROM schema_migrations")
        .context("querying schema_migrations")?
        .query_map([], |row| row.get(0))
        .context("querying schema_migrations")?
        .collect::<Result<_, _>>()
        .context("reading migration versions")?;

    for &(version, name, sql) in MIGRATIONS {
        if applied.contains(&version) {
            continue;
        }
        let tx = conn
            .transaction()
            .with_context(|| format!("starting transaction for migration {name}"))?;
        tx.execute_batch(sql)
            .with_context(|| format!("applying migration {name}"))?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            params![version, name, unix_now()],
        )
        .with_context(|| format!("recording migration {name}"))?;
        tx.commit()
            .with_context(|| format!("committing migration {name}"))?;
    }
    Ok(())
}

fn load_settings_on(conn: &mut Connection) -> anyhow::Result<Settings> {
    let mut settings = Settings::default();

    let prefs: Vec<(String, String)> = conn
        .prepare("SELECT key, value FROM preferences")
        .context("querying preferences")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .context("querying preferences")?
        .collect::<Result<_, _>>()
        .context("reading preference rows")?;
    for (key, value) in prefs {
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

    let slots: Vec<(String, String, i64)> = conn
        .prepare("SELECT slot, upload, seen_at FROM client_versions")
        .context("querying client_versions")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .context("querying client_versions")?
        .collect::<Result<_, _>>()
        .context("reading version rows")?;
    for (slot, upload, seen_at) in slots {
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
    Ok(settings)
}

fn save_settings_on(tx: &Transaction<'_>, settings: &Settings) -> anyhow::Result<()> {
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
    for (key, value) in pairs {
        tx.execute(UPSERT_PREFERENCE, params![key, value])
            .with_context(|| format!("saving preference {key}"))?;
    }

    // Optional preferences: a `None` deletes the row, so loading leaves the default.
    let optional: [(&str, Option<String>); 2] = [
        ("max_fps", settings.max_fps.map(|fps| fps.to_string())),
        (
            "llvm_notice_dismissed",
            settings.llvm_notice_dismissed.clone(),
        ),
    ];
    for (key, value) in optional {
        match value {
            Some(value) => tx.execute(UPSERT_PREFERENCE, params![key, value]),
            None => tx.execute("DELETE FROM preferences WHERE key = ?1", [key]),
        }
        .with_context(|| format!("saving preference {key}"))?;
    }

    for (slot, build) in [
        ("current", settings.versions.current.as_ref()),
        ("previous", settings.versions.previous.as_ref()),
    ] {
        match build {
            Some(b) => tx.execute(
                "INSERT INTO client_versions (slot, upload, seen_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(slot) DO UPDATE SET upload = excluded.upload, seen_at = excluded.seen_at",
                params![slot, b.upload, to_i64(b.seen_at)],
            ),
            None => tx.execute("DELETE FROM client_versions WHERE slot = ?1", [slot]),
        }
        .with_context(|| format!("saving version slot {slot}"))?;
    }
    Ok(())
}

fn list_accounts_on(conn: &Connection) -> anyhow::Result<Vec<StoredAccount>> {
    conn.prepare(
        "SELECT user_id, username, display_name, validated_at, is_active
         FROM accounts
         ORDER BY is_active DESC, validated_at DESC",
    )
    .context("querying accounts")?
    .query_map([], |row| {
        Ok(StoredAccount {
            user: AuthenticatedUser {
                id: u64::try_from(row.get::<_, i64>(0)?).unwrap_or(0),
                name: row.get(1)?,
                display_name: row.get(2)?,
            },
            validated_at: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
            is_active: row.get::<_, i64>(4)? != 0,
        })
    })
    .context("querying accounts")?
    .collect::<Result<_, _>>()
    .context("reading account rows")
}

#[cfg(test)]
fn s_with_synced_versions(s: &Settings, cache_dir: &Path) -> Settings {
    let mut s = s.clone();
    s.versions.sync_with_cache(cache_dir);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn round_trips_settings_and_multi_account() {
        let dir = std::env::temp_dir().join(format!("charon-state-db-test-{}", std::process::id()));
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
