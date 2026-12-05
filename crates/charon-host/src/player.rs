//! The `WasmPlayer.js` part of booting: gather everything the page fetches before starting the
//! engine (version, fast flags, fsindex, account locales, user id), then configure the engine
//! in `onRuntimeInitialized` order. See `docs/webclient/boot-chain.md` and `engine-api.md`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use wasmtime::Store;
use wasmtime::error::Context as _;

use crate::embind::{self, Arg};
use crate::net::Net;
use crate::runtime::{Ctx, handle_call, host_alloc_bytes, host_alloc_cstr, host_free};

/// What the user asked for.
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// Experience to join (`?placeId=`).
    pub place_id: Option<u64>,
    /// Root of the on-disk cache (`.cache`).
    pub cache_dir: PathBuf,
    /// Client version (`version-...`); current production if `None`.
    pub version: Option<String>,
    /// Stop after this long (headless test runs).
    pub run_for: Option<Duration>,
    /// Offer a WebGPU device to the engine.
    pub gpu: bool,
}

/// Everything the engine host needs, resolved.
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

async fn download(net: &Net, url: &str, path: &Path) -> wasmtime::Result<()> {
    if path.exists() {
        return Ok(());
    }
    tracing::info!("downloading {url}");
    net.get_cached(url, Some(path.to_path_buf())).await?;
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
    let base = charon_webclient::engine_base_url(&version);
    tracing::info!("web client {version}, engine base {base}");
    let dir = opts.cache_dir.join("webclient").join(&version);
    let wasm_path = dir.join("WebClient.wasm");
    let fsindex_path = dir.join("WebClient.fsindex.txt");
    download(net, &format!("{base}/WebClient.wasm"), &wasm_path).await?;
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
        launch_json: None,
        authenticated_user_id: None,
        ixp_cache: Some(opts.cache_dir.join("ixp-settings.json")),
        run_for: opts.run_for,
        gpu: opts.gpu,
    };
    // The page only passes the user id when realtime-on-startup is enabled.
    if cfg.fflag("WebClientStartRealtimeOnStartup") {
        cfg.authenticated_user_id = user;
    }
    Ok(cfg)
}

/// `cwrap(name, ..., ["string"])`: call an export taking one C string.
fn call_with_cstr(store: &mut Store<Ctx>, name: &str, s: &str) -> wasmtime::Result<i32> {
    let p = host_alloc_cstr(store, s)?;
    let inst_fn = export_fn(store, name)?;
    let mut out = [wasmtime::Val::I32(0)];
    let n = inst_fn.ty(&*store).results().len();
    let r = inst_fn.call(&mut *store, &[wasmtime::Val::I32(p as i32)], &mut out[..n]);
    host_free(store, p)?;
    r?;
    Ok(out[0].i32().unwrap_or(0))
}

fn export_fn(store: &mut Store<Ctx>, name: &str) -> wasmtime::Result<wasmtime::Func> {
    let inst = store.data().instance.context("no instance")?;
    inst.get_func(&mut *store, name)
        .with_context(|| format!("export {name}"))
}

/// `onRuntimeInitialized`: load the fsindex, write `appStorage.json`, call the embind setters.
pub fn on_runtime_initialized(store: &mut Store<Ctx>) -> wasmtime::Result<()> {
    let cfg = store.data().rt.config.clone();
    call_with_cstr(store, "rbx_fs_set_base_url", &cfg.engine_base_url)?;

    let p = host_alloc_bytes(store, &cfg.fsindex)?;
    let load = export_fn(store, "rbx_fs_load_index")?.typed::<(u32, u32), i32>(&*store)?;
    let n = load.call(&mut *store, (p, u32::try_from(cfg.fsindex.len())?))?;
    host_free(store, p)?;
    wasmtime::ensure!(n >= 0, "WebClient.fsindex.txt is malformed");
    tracing::info!("Indexed {n} assets");

    let app_storage = serde_json::json!({
        "WebLogin": "2",
        "RobloxLocaleId": cfg.roblox_locale,
        "GameLocaleId": cfg.game_locale,
    })
    .to_string();
    let add_file = export_fn(store, "rbx_fs_add_file")?.typed::<(u32, u32, u32), i32>(&*store)?;
    for path in [
        "/appData/LocalStorage/appStorage.json",
        "/appData/LocalStorage/sitetest1.robloxlabs.com_appStorage.json",
        "/appData/LocalStorage/sitetest2.robloxlabs.com_appStorage.json",
        "/appData/LocalStorage/sitetest3.robloxlabs.com_appStorage.json",
    ] {
        let pp = host_alloc_cstr(store, path)?;
        let dp = host_alloc_bytes(store, app_storage.as_bytes())?;
        add_file.call(&mut *store, (pp, dp, u32::try_from(app_storage.len())?))?;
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
pub fn call_main(store: &mut Store<Ctx>) -> wasmtime::Result<Option<i32>> {
    let ex = store.data().ex()?;
    let mem = store.data().rt.mem;
    let prog = b"./this.program\0";
    let s = ex
        .stack_alloc
        .call(&mut *store, u32::try_from(prog.len())?)?;
    mem.write_bytes(s, prog)?;
    let argv = ex.stack_alloc.call(&mut *store, 8)?;
    mem.set_u32(argv, s)?;
    mem.set_u32(argv + 4, 0)?;
    let r = ex.main.call(&mut *store, (1, argv));
    handle_call(store, "main", r)
}
