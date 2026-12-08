//! The `WasmPlayer.js` part of booting: gather everything the page fetches before starting the
//! engine (version, fast flags, fsindex, account locales, user id), then configure the engine
//! in `onRuntimeInitialized` order. See `docs/webclient/boot-chain.md` and `engine-api.md`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use wasmtime::error::Context as _;

use crate::embind::{self, Arg};
use crate::net::Net;
use crate::runtime::{handle_call, host_alloc_bytes, host_alloc_cstr, host_free};

/// What the user (or a GUI frontend) asked for.
#[allow(clippy::struct_excessive_bools)] // independent launch switches
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// Experience to join (`?placeId=`).
    pub place_id: Option<u64>,
    /// `launchData` string passed with the join (`?launchData=`), readable in game through
    /// `Player:GetJoinData().LaunchData`. Needs `place_id`.
    pub launch_data: Option<String>,
    /// Root of the on-disk cache (`.cache`).
    pub cache_dir: PathBuf,
    /// Client version (`version-...`); current production if `None`.
    pub version: Option<String>,
    /// Stop after this long (headless test runs).
    pub run_for: Option<Duration>,
    /// Offer a WebGPU device to the engine.
    pub gpu: bool,
    /// Wasm linear memory size in MiB (e.g. `Some(4096)` for 4 GiB; `None` uses the remote
    /// `FIntWasmMemoryPages` flag). Clamped to the wasm32 safe ceiling (65,535 pages ≈ 4 GiB).
    pub memory_mb: Option<u32>,
    /// Override WebClient's mobile-profile / DRS flags so rendering matches the desktop client
    /// (does not modify FPS caps).
    pub desktop_graphics: bool,
    /// Additional FFlag overrides (`KEY` → `VALUE`) applied on top of fetched flags.
    pub fflags: HashMap<String, String>,
    /// The in-game Maximum Frame Rate setting (`FramerateCap` in the engine's saved settings),
    /// written before launch. `None` leaves the saved setting alone.
    pub max_fps: Option<u32>,
    /// Record per-import hit counts (off by default to avoid atomic contention on hot imports).
    pub collect_stats: bool,
    /// Run a build even if its ABI has breaking changes against `compat/baseline.json`.
    pub allow_abi_drift: bool,
    /// Render the Vello + Parley FPS and runtime debug stats HUD (`--show-debug`).
    pub show_debug: bool,
    /// Time every import call (implies `collect_stats`; see `stats.rs`).
    pub import_timing: bool,
    /// How frames are presented to the window (vsync by default).
    pub present_mode: crate::gpu::PresentMode,
    /// Profiling agent that describes JIT code to `perf`/`samply`.
    pub wasm_profiler: crate::prof::WasmProfiler,
    /// Execution backend (`wasmtime` or `llvm`).
    pub backend: crate::backend::BackendKind,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            place_id: None,
            launch_data: None,
            cache_dir: PathBuf::from(".cache"),
            version: None,
            run_for: None,
            gpu: true,
            memory_mb: Some(4096),
            desktop_graphics: true,
            fflags: HashMap::new(),
            max_fps: None,
            collect_stats: false,
            allow_abi_drift: false,
            show_debug: false,
            import_timing: false,
            present_mode: crate::gpu::PresentMode::default(),
            wasm_profiler: crate::prof::WasmProfiler::default(),
            backend: crate::backend::BackendKind::default(),
        }
    }
}

/// Everything the engine host needs, resolved.
#[allow(clippy::struct_excessive_bools)] // independent launch switches
#[derive(Debug, Clone)]
pub struct HostConfig {
    pub version: String,
    pub engine_base_url: String,
    pub wasm_path: PathBuf,
    pub fsindex: Vec<u8>,
    /// `EM_ASM` code address → JS source, from `WebClient.js` (see `asmconst.rs`).
    pub asm_consts: Arc<HashMap<u32, String>>,
    pub cache_dir: PathBuf,
    /// Cache directory for this version's CDN assets.
    pub asset_dir: PathBuf,
    /// Full `/v2/settings/application/WebClientApp` response, `BaseUrl` added.
    pub flags: Value,
    pub roblox_locale: String,
    pub game_locale: String,
    pub place_id: Option<u64>,
    pub launch_json: Option<String>,
    pub authenticated_user_id: Option<u64>,
    pub ixp_cache: Option<PathBuf>,
    pub run_for: Option<Duration>,
    pub gpu: bool,
    pub memory_mb: Option<u32>,
    pub collect_stats: bool,
    pub show_debug: bool,
    pub import_timing: bool,
    pub present_mode: crate::gpu::PresentMode,
    pub wasm_profiler: crate::prof::WasmProfiler,
    pub backend: crate::backend::BackendKind,
}

const WEBSITE_HOST: &str = "www.roblox.com";
const FLAGS_URL: &str = "https://clientsettingscdn.roblox.com/v2/settings/application/WebClientApp";
const LOCALES_URL: &str =
    "https://locale.roblox.com/v1/locales/user-localization-locus-supported-locales";
const AUTH_URL: &str = "https://users.roblox.com/v1/users/authenticated";

impl HostConfig {
    /// A fast flag as the page reads it (`"true"`/`"True"` → true).
    #[must_use]
    pub fn fflag(&self, name: &str) -> bool {
        self.flags["applicationSettings"][format!("FFlag{name}")]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    }
}

/// The `set_launch_params` JSON the page builds from its URL parameters, when there is
/// `launchData` to pass. Without it the engine joins from `set_place_id` alone, as before.
fn launch_json(place_id: Option<u64>, launch_data: Option<&str>) -> Option<String> {
    let (place_id, data) = (place_id?, launch_data?);
    Some(serde_json::json!({ "placeId": place_id, "launchData": data }).to_string())
}

/// Effective flags that can cap or pace the frame rate (`FRM*`, `*FrameRate*`, `*Fps*`), so a
/// benchmark records any engine-side limiter next to its numbers.
fn frame_rate_flags(flags: &Value) -> Value {
    let Some(map) = flags["applicationSettings"].as_object() else {
        return Value::Object(serde_json::Map::new());
    };
    map.iter()
        .filter(|(k, _)| {
            let l = k.to_ascii_lowercase();
            l.contains("frm") || l.contains("framerate") || l.contains("fps")
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

async fn download(net: &Net, url: &str, path: &Path) -> wasmtime::Result<()> {
    if path.exists() {
        return Ok(());
    }
    tracing::info!("downloading {url}");
    net.get_cached(url, Some(path.to_path_buf())).await?;
    Ok(())
}

async fn download_with_status(net: &Net, url: &str, path: &Path) -> wasmtime::Result<()> {
    if path.exists() {
        return Ok(());
    }
    tracing::info!("downloading {url}");
    net.get_cached_with_progress(url, Some(path.to_path_buf()), |bytes, total_bytes| {
        crate::status::emit(&crate::status::StatusEvent::Downloading { bytes, total_bytes });
    })
    .await?;
    Ok(())
}

/// Resolve the client version and fetch flags, fsindex, locales and the signed-in user.
pub async fn prepare(net: &Net, opts: &LaunchOptions) -> wasmtime::Result<HostConfig> {
    let version = if let Some(v) = &opts.version {
        v.clone()
    } else {
        let v = net.get_json(charon_webclient::CLIENT_VERSION_URL).await?;
        v["clientVersionUpload"]
            .as_str()
            .context("clientVersionUpload missing")?
            .to_owned()
    };
    crate::status::emit(&crate::status::StatusEvent::ClientVersion {
        version: version.clone(),
    });
    let base = charon_webclient::engine_base_url(&version);
    tracing::info!("web client {version}, engine base {base}");
    let dir = opts.cache_dir.join("webclient").join(&version);
    let wasm_path = dir.join("WebClient.wasm");
    let fsindex_path = dir.join("WebClient.fsindex.txt");
    download_with_status(net, &format!("{base}/WebClient.wasm"), &wasm_path).await?;
    download(net, &format!("{base}/WebClient.fsindex.txt"), &fsindex_path).await?;
    let fsindex = tokio::fs::read(&fsindex_path).await?;
    let js_path = dir.join("WebClient.js");
    download(net, &format!("{base}/WebClient.js"), &js_path).await?;
    let asm_consts =
        charon_webclient::parse_asm_consts(&tokio::fs::read_to_string(&js_path).await?);
    wasmtime::ensure!(
        !asm_consts.is_empty(),
        "no EM_ASM table (ASM_CONSTS) found in {}",
        js_path.display()
    );
    tracing::info!("{} EM_ASM blocks in WebClient.js", asm_consts.len());
    crate::abi::preflight(
        &version,
        &wasm_path,
        asm_consts.values().map(String::as_str),
        opts.allow_abi_drift,
    )?;

    let (flags, locales, auth) = tokio::join!(
        net.get_json(FLAGS_URL),
        net.get_json(LOCALES_URL),
        net.get_json(AUTH_URL)
    );
    let mut flags = flags.unwrap_or_else(|e| {
        tracing::warn!("[Flags] fetch failed; using engine defaults: {e:#}");
        serde_json::json!({ "applicationSettings": {} })
    });
    let n = flags["applicationSettings"]
        .as_object()
        .map_or(0, serde_json::Map::len);
    tracing::info!("[Flags] fetched {n} preloaded flags");
    // Same tweak the page makes on desktop.
    flags["applicationSettings"]["FFlagHideCursorForNonMouseUsers"] = "False".into();
    flags["applicationSettings"]["BaseUrl"] = format!("https://{WEBSITE_HOST}").into();
    if opts.desktop_graphics {
        let mut n = 0;
        for (k, v) in charon_webclient::graphics::all_graphics_flags() {
            flags["applicationSettings"][k] = v.into();
            n += 1;
        }
        tracing::info!("[Flags] applied {n} desktop-graphics overrides");
    }
    if let Some(mb) = opts.memory_mb {
        let pages = crate::memory_pages_from_mb(mb);
        flags["applicationSettings"]["FIntWasmMemoryPages"] = pages.to_string().into();
    }
    for (k, v) in &opts.fflags {
        flags["applicationSettings"][k] = v.as_str().into();
    }
    if let Some(fps) = opts.max_fps {
        crate::opfs::set_framerate_cap(&opts.cache_dir, fps);
    }
    if !opts.fflags.is_empty() {
        tracing::info!("[Flags] applied {} custom overrides", opts.fflags.len());
    }
    let frame_flags = frame_rate_flags(&flags);
    tracing::debug!("[Flags] frame-rate flags: {frame_flags}");
    crate::timeline::mark(
        "frame_rate_flags",
        serde_json::json!({ "flags": frame_flags }),
    );

    let (roblox_locale, game_locale) = match locales {
        Ok(v) => {
            let get = |k: &str| v[k]["locale"].as_str().unwrap_or("").trim().to_owned();
            (get("generalExperience"), get("ugc"))
        }
        Err(e) => {
            tracing::warn!(
                "[Locale] account locale fetch failed; engine defaults will be used: {e:#}"
            );
            (String::new(), String::new())
        }
    };
    tracing::info!(
        "[Locale] Roblox={roblox_locale}, UGC={}",
        if game_locale.is_empty() {
            "<fallback>"
        } else {
            &game_locale
        }
    );
    let user = match auth {
        Ok(v) => v["id"].as_u64(),
        Err(e) => {
            tracing::warn!(
                "[Auth] not signed in ({e:#}); the engine will not be able to join a game"
            );
            None
        }
    };
    if let Some(id) = user {
        tracing::info!("[Auth] signed in as user {id}");
    }

    let mut cfg = HostConfig {
        asset_dir: dir.join("assets"),
        version,
        engine_base_url: base,
        wasm_path,
        fsindex,
        asm_consts: Arc::new(asm_consts),
        cache_dir: opts.cache_dir.clone(),
        flags,
        roblox_locale,
        game_locale,
        place_id: opts.place_id,
        launch_json: launch_json(opts.place_id, opts.launch_data.as_deref()),
        authenticated_user_id: None,
        ixp_cache: Some(opts.cache_dir.join("ixp-settings.json")),
        run_for: opts.run_for,
        gpu: opts.gpu,
        memory_mb: opts.memory_mb,
        collect_stats: opts.collect_stats,
        show_debug: opts.show_debug,
        import_timing: opts.import_timing,
        present_mode: opts.present_mode,
        wasm_profiler: opts.wasm_profiler,
        backend: opts.backend,
    };
    // The page only passes the user id when realtime-on-startup is enabled.
    if cfg.fflag("WebClientStartRealtimeOnStartup") {
        cfg.authenticated_user_id = user;
    }
    Ok(cfg)
}

/// `cwrap(name, ..., ["string"])`: call an export taking one C string.
fn call_with_cstr(
    store: &mut crate::backend::HostStore,
    name: &str,
    s: &str,
) -> wasmtime::Result<i32> {
    let p = host_alloc_cstr(store, s)?;
    let inst_fn =
        crate::backend::get_export_dyn(store, name)?.with_context(|| format!("export {name}"))?;
    let mut out = [wasmtime::Val::I32(0)];
    let n = inst_fn.result_count(&store.as_cx());
    let r = inst_fn.call_vals(store, &[wasmtime::Val::I32(p as i32)], &mut out[..n]);
    host_free(store, p)?;
    r?;
    Ok(out[0].i32().unwrap_or(0))
}

/// `onRuntimeInitialized`: load the fsindex, write `appStorage.json`, call the embind setters.
pub fn on_runtime_initialized(store: &mut crate::backend::HostStore) -> wasmtime::Result<()> {
    let cfg = store.data().rt.config.clone();
    call_with_cstr(store, "rbx_fs_set_base_url", &cfg.engine_base_url)?;

    let p = host_alloc_bytes(store, &cfg.fsindex)?;
    let load = crate::backend::get_export_typed::<(u32, u32), i32>(store, "rbx_fs_load_index")?;
    let n = load.call(store, (p, u32::try_from(cfg.fsindex.len())?))?;
    host_free(store, p)?;
    wasmtime::ensure!(n >= 0, "WebClient.fsindex.txt is malformed");
    tracing::info!("Indexed {n} assets");

    let app_storage = serde_json::json!({
        "WebLogin": "2",
        "RobloxLocaleId": cfg.roblox_locale,
        "GameLocaleId": cfg.game_locale,
    })
    .to_string();
    let add_file =
        crate::backend::get_export_typed::<(u32, u32, u32), i32>(store, "rbx_fs_add_file")?;
    for path in [
        "/appData/LocalStorage/appStorage.json",
        "/appData/LocalStorage/sitetest1.robloxlabs.com_appStorage.json",
        "/appData/LocalStorage/sitetest2.robloxlabs.com_appStorage.json",
        "/appData/LocalStorage/sitetest3.robloxlabs.com_appStorage.json",
    ] {
        let pp = host_alloc_cstr(store, path)?;
        let dp = host_alloc_bytes(store, app_storage.as_bytes())?;
        add_file.call(store, (pp, dp, u32::try_from(app_storage.len())?))?;
        host_free(store, pp)?;
        host_free(store, dp)?;
    }

    embind::call(
        store,
        "set_roblox_base_url",
        &[format!("https://{WEBSITE_HOST}/").as_str().into()],
    )?;
    embind::call(store, "set_channel", &["".into()])?;
    embind::call(store, "set_pretend_platform", &["desktop".into()])?;
    embind::call(
        store,
        "set_preloaded_flags",
        &[Arg::Str(cfg.flags.to_string())],
    )?;
    if let Some(ixp) = cfg
        .ixp_cache
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
    {
        embind::call(store, "set_cached_ixp_settings", &[Arg::Str(ixp)])?;
    }
    embind::call(
        store,
        "set_account_locales",
        &[
            cfg.roblox_locale.as_str().into(),
            cfg.game_locale.as_str().into(),
        ],
    )?;
    if let Some(id) = cfg.place_id {
        embind::call(store, "set_place_id", &[Arg::Int(i64::try_from(id)?)])?;
    }
    if let Some(j) = &cfg.launch_json {
        embind::call(store, "set_launch_params", &[Arg::Str(j.clone())])?;
    }
    if let Some(id) = cfg.authenticated_user_id {
        embind::call(
            store,
            "set_authenticated_user_id",
            &[Arg::Int(i64::try_from(id)?)],
        )?;
    }
    embind::call(store, "set_browser_tracker_id", &["".into()])?;
    if cfg.fflag("WebSessionTrackingPersistence2") {
        embind::call(store, "set_can_store_telemetry", &[Arg::Bool(false)])?;
    }
    Ok(())
}

/// `callMain()`: `main(1, ["./this.program"])` with argv on the wasm stack.
pub fn call_main(store: &mut crate::backend::HostStore) -> wasmtime::Result<Option<i32>> {
    let ex = store.data().ex()?;
    let mem = store.data().rt.mem;
    let prog = b"./this.program\0";
    let s = ex.stack_alloc.call(store, u32::try_from(prog.len())?)?;
    mem.write_bytes(s, prog)?;
    let argv = ex.stack_alloc.call(store, 8)?;
    mem.set_u32(argv, s)?;
    mem.set_u32(argv + 4, 0)?;
    let r = ex.main.call(store, (1, argv));
    handle_call(store, "main", r)
}

#[cfg(test)]
mod tests {
    use super::launch_json;

    #[test]
    fn launch_json_needs_place_and_data() {
        assert_eq!(launch_json(None, Some("x")), None);
        assert_eq!(launch_json(Some(1), None), None);
        let json: serde_json::Value =
            serde_json::from_str(&launch_json(Some(42), Some(r#"{"mode":"auto"}"#)).unwrap())
                .unwrap();
        assert_eq!(json["placeId"], 42);
        assert_eq!(json["launchData"], r#"{"mode":"auto"}"#);
    }
}
