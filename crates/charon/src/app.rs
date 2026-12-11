//! The manager window: state, actions, install/update pipeline orchestration, and shared chrome.

mod home;
mod llvm_notice;
mod quick_login;
mod settings_view;
mod sidebar;

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use charon_webclient::graphics::GRAPHICS_OVERRIDES;
use gpui::{
    ClipboardItem, Context, FocusHandle, Image, ImageFormat, IntoElement, KeyBinding, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement as _, Render, ScrollEvent, SharedString,
    Styled as _, Window, actions, div, prelude::*, px,
};

use self::quick_login::{QuickLoginModal, QuickLoginUiState};
use crate::auth::{self, AuthCheck, AuthenticatedUser, BrowserLoginOutcome, QuickLoginStatus};
use crate::db::{ManagerDb, StoredAccount, block_on_tokio, spawn_tokio, tokio_handle};
use crate::paths;
use crate::pipeline::{
    CancelHandle, CharonStatusEvent, PipelineEvent, PipelineStep, run_cargo_build,
    run_client_compile,
};
use crate::protocol::{self, LaunchUri};
use crate::readiness::{
    AuthStatus, ClientStatus, EngineStatus, LaunchAction, Readiness, find_player_bin,
    query_remote_latest,
};
use crate::scroll::SmoothScroll;
use crate::settings::{Channel, Settings, parse_place};
use crate::theme;
use crate::visualizer::{RustBuildVisual, ShaderWarmupVisual, StepVisual, WasmBuildVisual};
use crate::widgets::{Glide, brand_mark, display, enter_progress, meta, scrollbar};

actions!(manager, [Launch, ToggleSettings, CloseSettings]);

/// Key bindings, registered once at start-up.
pub(crate) fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-enter", Launch, None),
        KeyBinding::new("ctrl-,", ToggleSettings, None),
        KeyBinding::new("escape", CloseSettings, None),
    ]);
}

const STATUS_TTL: Duration = Duration::from_secs(4);
const COPIED_TTL: Duration = Duration::from_millis(1500);
const SWITCH_TIME: Duration = Duration::from_millis(140);
const VIEW_ENTER_TIME: Duration = Duration::from_millis(200);
const NAV_GLIDE_TIME: Duration = Duration::from_millis(160);
const DISCLOSURE_TIME: Duration = Duration::from_millis(150);
const PROGRESS_GLIDE_TIME: Duration = Duration::from_millis(180);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Home,
    Settings,
}

/// Optional deterministic preview state for visual verification (`--demo-step=...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DemoStep {
    Rust,
    Download,
    WasmCompile,
    Shaders,
    MissingDeps,
    InstallReady,
    UpdateReady,
    Error,
}

/// Settings sections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Graphics,
    Client,
    Launch,
}

/// A one-line message shown under the launch console.
#[derive(Debug, Clone)]
enum Status {
    Info(SharedString),
    Error(SharedString),
}

/// Live state for an in-flight Install, Update, or Shader Warmup pipeline.
#[derive(Debug)]
pub(super) struct ActivePipeline {
    pub(super) steps: Vec<PipelineStep>,
    pub(super) step_index: usize,
    pub(super) visual: StepVisual,
    pub(super) hovered_cell: Option<usize>,
    pub(super) error: Option<SharedString>,
    pub(super) retry_kind: RetryKind,
    cancel: CancelHandle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetryKind {
    InstallOrUpdate,
    Launch,
}

impl ActivePipeline {
    pub(super) fn current_step(&self) -> PipelineStep {
        self.steps
            .get(self.step_index)
            .copied()
            .unwrap_or(PipelineStep::CompileEngine)
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent UI toggle states on the root view"
)]
pub(crate) struct Manager {
    settings: Settings,
    db: Option<ManagerDb>,
    data_dir: PathBuf,
    cache_dir: PathBuf,
    secrets_dir: PathBuf,
    workspace_dir: Option<PathBuf>,
    accounts: Vec<StoredAccount>,
    view: View,
    section: Section,
    main_scroll: SmoothScroll,
    /// Timestamp when the active main view or pipeline stage entered (for 200ms surface-enter).
    view_entered_at: Instant,
    /// Smoothly gliding sidebar active indicator (`0.0..=3.0`).
    nav_indicator_glide: Option<Glide>,
    /// Whether the sidebar account switcher popover is open.
    account_menu_open: bool,
    account_menu_opened_at: Instant,
    /// Whether the pipeline build output drawer is expanded.
    show_build_output: bool,
    output_glide: Option<Glide>,
    /// Smoothly gliding horizontal step progress bar fraction.
    progress_glide: Option<Glide>,
    progress_last_target: f32,
    root_focus: FocusHandle,
    place_focus: FocusHandle,
    /// Text in the place field while it is being edited.
    place_text: String,
    place_selected_all: bool,
    place_error: Option<SharedString>,
    /// Switches mid-slide, by id.
    switch_glides: HashMap<&'static str, Glide>,
    /// Number of running `charon-player` child processes started from this window.
    running_clients: usize,
    readiness: Readiness,
    active_pipeline: Option<ActivePipeline>,
    /// Active browser sign-in cancel handle.
    login_cancel: Option<Arc<AtomicBool>>,
    /// Active Quick Login modal state, if open.
    quick_login: Option<QuickLoginModal>,
    /// "LLVM unavailable, using Wasmtime" notice, if open.
    llvm_notice: Option<llvm_notice::LlvmNotice>,
    /// True while verifying `.ROBLOSECURITY` right before launching `charon-player run`.
    verifying_launch: bool,
    /// Whether `com.kogical.charon.desktop` is registered for `roblox-player:`.
    protocol_registered: bool,
    status: Option<Status>,
    /// Bumped on every new status so an old timer can't clear a newer message.
    status_generation: u64,
    copied_at: Option<Instant>,
}

impl Drop for Manager {
    fn drop(&mut self) {
        if let Some(pipe) = &self.active_pipeline {
            pipe.cancel.cancel();
        }
        if let Some(cancel) = &self.login_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(ql) = &self.quick_login {
            ql.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl std::fmt::Debug for Manager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Manager")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

// State changes.
impl Manager {
    #[expect(clippy::too_many_lines, reason = "one field per piece of window state")]
    pub(crate) fn new(
        initial_view: View,
        initial_section: Section,
        demo_step: Option<DemoStep>,
        launch_uri: Option<LaunchUri>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let data_dir = paths::data_dir();
        let cache_dir = paths::cache_dir();
        let secrets_dir = paths::secrets_dir();
        let workspace_dir = paths::workspace_dir();
        let db_path = ManagerDb::default_path();
        let cache_for_load = cache_dir.clone();
        let (db, mut settings, accounts, db_err) = block_on_tokio(async move {
            match ManagerDb::open(&db_path).await {
                Ok(db) => {
                    let settings_res = db.load_settings(&cache_for_load).await;
                    let accounts = db.list_accounts().await.unwrap_or_default();
                    match settings_res {
                        Ok(settings) => (Some(db), settings, accounts, None),
                        Err(e) => (
                            Some(db),
                            Settings::default(),
                            accounts,
                            Some(format!("Couldn't load settings: {e:#}")),
                        ),
                    }
                }
                Err(e) => (
                    None,
                    Settings::default(),
                    Vec::new(),
                    Some(format!("Couldn't open database: {e:#}")),
                ),
            }
        });

        if let Some(place_id) = launch_uri.as_ref().and_then(|u| u.place_id) {
            settings.place = place_id;
        }

        let root_focus = cx.focus_handle();
        // Actions dispatch from the focused element up, so start with the root focused.
        window.focus(&root_focus, cx);

        let active_account_id = accounts
            .iter()
            .find(|a| a.is_active)
            .or_else(|| accounts.first())
            .map(|a| a.user.id);
        let readiness = Readiness::probe(
            &settings,
            &cache_dir,
            workspace_dir.as_deref(),
            active_account_id,
            &secrets_dir,
            None,
        );
        let now = Instant::now();
        let mut manager = Self {
            place_text: settings.place.to_string(),
            place_selected_all: false,
            place_error: None,
            settings,
            db,
            data_dir,
            cache_dir,
            secrets_dir,
            workspace_dir,
            accounts,
            view: initial_view,
            section: initial_section,
            main_scroll: SmoothScroll::default(),
            view_entered_at: now,
            nav_indicator_glide: None,
            account_menu_open: false,
            account_menu_opened_at: now,
            show_build_output: false,
            output_glide: None,
            progress_glide: None,
            progress_last_target: 0.0,
            root_focus,
            place_focus: cx.focus_handle(),
            switch_glides: HashMap::new(),
            running_clients: 0,
            readiness,
            active_pipeline: None,
            login_cancel: None,
            quick_login: None,
            llvm_notice: None,
            verifying_launch: false,
            protocol_registered: false,
            status: None,
            status_generation: 0,
            copied_at: None,
        };

        if let Some(err) = db_err {
            manager.set_status(Status::Error(err.into()), cx);
        }

        if let Some(demo) = demo_step {
            manager.apply_demo(demo);
        } else {
            manager.sync_llvm_notice();
            manager.check_remote_latest(cx);
            Self::check_protocol_registration(cx);
            if let Some(uri) = launch_uri {
                manager.handle_launch_uri(uri, cx);
            } else {
                manager.check_auth(cx);
            }
        }
        manager
    }

    #[expect(
        clippy::too_many_lines,
        reason = "demo preview state table for visual verification"
    )]
    fn apply_demo(&mut self, demo: DemoStep) {
        match demo {
            DemoStep::Rust => {
                let mut vis = RustBuildVisual::new(670);
                let sample_crates = [
                    "proc-macro2",
                    "syn",
                    "quote",
                    "serde",
                    "tokio",
                    "wasmtime-cranelift",
                    "wgpu-core",
                    "wgpu-hal",
                    "naga",
                    "vello_cpu",
                    "parley",
                    "winit",
                    "charon-webclient",
                    "charon-host",
                ];
                for i in 0..282 {
                    let name = sample_crates[i % sample_crates.len()].to_owned();
                    let fresh = i < 64;
                    vis.record_unit(name, fresh, false);
                }
                self.active_pipeline = Some(ActivePipeline {
                    steps: vec![
                        PipelineStep::CompileEngine,
                        PipelineStep::CompileClient,
                        PipelineStep::WarmShaders,
                    ],
                    step_index: 0,
                    visual: StepVisual::Rust(vis),
                    hovered_cell: None,
                    error: None,
                    retry_kind: RetryKind::InstallOrUpdate,
                    cancel: CancelHandle::new(),
                });
            }
            DemoStep::Download => {
                self.active_pipeline = Some(ActivePipeline {
                    steps: vec![PipelineStep::CompileEngine, PipelineStep::CompileClient],
                    step_index: 1,
                    visual: StepVisual::Wasm(WasmBuildVisual::Downloading {
                        bytes: 34_800_000,
                        total_bytes: Some(54_945_000),
                        started_at: Instant::now(),
                    }),
                    hovered_cell: None,
                    error: None,
                    retry_kind: RetryKind::InstallOrUpdate,
                    cancel: CancelHandle::new(),
                });
            }
            DemoStep::WasmCompile => {
                self.active_pipeline = Some(ActivePipeline {
                    steps: vec![PipelineStep::CompileEngine, PipelineStep::CompileClient],
                    step_index: 1,
                    visual: StepVisual::Wasm(WasmBuildVisual::Compiling {
                        wasm_bytes: 54_945_000,
                        threads: 16,
                        llvm: true,
                        started_at: Instant::now()
                            .checked_sub(Duration::from_millis(14_200))
                            .unwrap_or_else(Instant::now),
                    }),
                    hovered_cell: None,
                    error: None,
                    retry_kind: RetryKind::InstallOrUpdate,
                    cancel: CancelHandle::new(),
                });
            }
            DemoStep::Shaders => {
                let mut vis = ShaderWarmupVisual::new();
                let mut shaders = 0;
                let mut pipelines = 0;
                for i in 0..160 {
                    if i % 4 == 0 {
                        shaders += 1;
                        vis.record_shader(shaders, pipelines);
                    } else {
                        pipelines += 1;
                        vis.record_pipeline(shaders, pipelines);
                    }
                }
                self.active_pipeline = Some(ActivePipeline {
                    steps: vec![PipelineStep::WarmShaders],
                    step_index: 0,
                    visual: StepVisual::Shaders(vis),
                    hovered_cell: None,
                    error: None,
                    retry_kind: RetryKind::Launch,
                    cancel: CancelHandle::new(),
                });
            }
            DemoStep::MissingDeps => {
                self.readiness.has_cargo = false;
                self.readiness.engine = EngineStatus::Missing;
            }
            DemoStep::InstallReady => {
                self.readiness.engine = EngineStatus::Missing;
                self.readiness.client = ClientStatus::NeedsCompile;
            }
            DemoStep::UpdateReady => {
                self.readiness.engine = EngineStatus::Ready(PathBuf::from("charon"));
                self.readiness.client = ClientStatus::UpdateAvailable {
                    current: "version-7a1b2c3d4e5f".into(),
                    latest: "version-9f8e7d6c5b4a".into(),
                };
            }
            DemoStep::Error => {
                let mut vis = RustBuildVisual::new(144);
                for i in 0..42 {
                    vis.record_unit("charon-host".into(), i < 30, false);
                }
                self.active_pipeline = Some(ActivePipeline {
                    steps: vec![PipelineStep::CompileEngine, PipelineStep::CompileClient],
                    step_index: 0,
                    visual: StepVisual::Rust(vis),
                    hovered_cell: None,
                    error: Some(
                        "cargo build failed: could not compile `charon-host` due to 1 previous error"
                            .into(),
                    ),
                    retry_kind: RetryKind::InstallOrUpdate,
                    cancel: CancelHandle::new(),
                });
            }
        }
    }

    /// Saves settings asynchronously into the state database after a change and re-renders.
    fn changed(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(db) = self.db.clone() {
            let settings = self.settings.clone();
            cx.spawn(async move |this, cx| {
                let res = spawn_tokio(async move { db.save_settings(&settings).await }).await;
                let err = match res {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) | Err(e) => Some(format!("Couldn't save settings: {e:#}")),
                };
                if let Some(msg) = err {
                    this.update(cx, |this, cx| {
                        this.set_status(Status::Error(msg.into()), cx);
                    })
                    .ok();
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn set_status(&mut self, status: Status, cx: &mut Context<'_, Self>) {
        self.status = Some(status);
        self.status_generation += 1;
        let generation = self.status_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STATUS_TTL).await;
            this.update(cx, |this, cx| {
                if this.status_generation == generation {
                    this.status = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn active_nav_index(&self) -> usize {
        match self.view {
            View::Home => 0,
            View::Settings => match self.section {
                Section::Client => 1,
                Section::Graphics => 2,
                Section::Launch => 3,
            },
        }
    }

    #[expect(clippy::cast_precision_loss, reason = "nav index is 0..=3")]
    pub(super) fn nav_indicator_pos(&self, window: &Window) -> f32 {
        let target = self.active_nav_index() as f32;
        let (pos, moving) = Glide::value(self.nav_indicator_glide.as_ref(), target);
        if moving {
            window.request_animation_frame();
        }
        pos
    }

    #[expect(clippy::cast_precision_loss, reason = "nav index is 0..=3")]
    pub(super) fn navigate_to(
        &mut self,
        view: View,
        section: Section,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.place_focus.is_focused(window) {
            self.blur_place(window, cx);
        }
        self.account_menu_open = false;
        let prev_idx = self.active_nav_index();
        let (cur_pos, _) = Glide::value(self.nav_indicator_glide.as_ref(), prev_idx as f32);
        self.view = view;
        self.section = section;
        let next_idx = self.active_nav_index();
        if next_idx != prev_idx {
            self.nav_indicator_glide = Some(Glide::start(cur_pos, NAV_GLIDE_TIME));
            self.view_entered_at = Instant::now();
            self.main_scroll = SmoothScroll::default();
        }
        cx.notify();
    }

    fn open_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.navigate_to(View::Settings, section, window, cx);
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.navigate_to(View::Home, self.section, window, cx);
        window.focus(&self.root_focus, cx);
    }

    pub(super) fn toggle_account_menu(&mut self, cx: &mut Context<'_, Self>) {
        self.account_menu_open = !self.account_menu_open;
        if self.account_menu_open {
            self.account_menu_opened_at = Instant::now();
        }
        cx.notify();
    }

    pub(super) fn toggle_build_output(&mut self, cx: &mut Context<'_, Self>) {
        let was_open = f32::from(u8::from(self.show_build_output));
        let (cur, _) = Glide::value(self.output_glide.as_ref(), was_open);
        self.show_build_output = !self.show_build_output;
        self.output_glide = Some(Glide::start(cur, DISCLOSURE_TIME));
        cx.notify();
    }

    pub(super) fn output_disclosure_t(&self, window: &Window) -> f32 {
        let target = f32::from(u8::from(self.show_build_output));
        let (x, moving) = Glide::value(self.output_glide.as_ref(), target);
        if moving {
            window.request_animation_frame();
        }
        x
    }

    pub(super) fn pipeline_progress(&self, pipe: &ActivePipeline, window: &Window) -> f32 {
        let target = pipe.visual.progress_fraction();
        let (x, moving) = Glide::value(self.progress_glide.as_ref(), target);
        if moving {
            window.request_animation_frame();
        }
        x.clamp(0.0, 1.0)
    }

    pub(super) fn select_place(&mut self, place_id: u64, cx: &mut Context<'_, Self>) {
        self.place_text = place_id.to_string();
        self.place_selected_all = false;
        self.place_error = None;
        self.settings.place = place_id;
        self.changed(cx);
    }

    pub(super) fn active_account(&self) -> Option<&StoredAccount> {
        self.accounts
            .iter()
            .find(|a| a.is_active)
            .or_else(|| self.accounts.first())
    }

    pub(super) fn active_account_id(&self) -> Option<u64> {
        self.active_account().map(|a| a.user.id)
    }

    fn refresh_cache(&mut self, cx: &mut Context<'_, Self>) {
        let before = self.settings.versions.clone();
        self.settings.versions.sync_with_cache(&self.cache_dir);
        let remote = self.readiness.remote_latest.clone();
        let auth = self.readiness.auth.clone();
        self.readiness = Readiness::probe(
            &self.settings,
            &self.cache_dir,
            self.workspace_dir.as_deref(),
            self.active_account_id(),
            &self.secrets_dir,
            remote,
        );
        self.readiness.auth = auth;
        self.sync_llvm_notice();
        if self.settings.versions == before {
            cx.notify();
        } else {
            self.changed(cx);
        }
        self.check_remote_latest(cx);
    }

    fn recheck_readiness(&mut self, cx: &mut Context<'_, Self>) {
        self.settings.versions.sync_with_cache(&self.cache_dir);
        let auth = self.readiness.auth.clone();
        self.readiness = Readiness::probe(
            &self.settings,
            &self.cache_dir,
            self.workspace_dir.as_deref(),
            self.active_account_id(),
            &self.secrets_dir,
            self.readiness.remote_latest.clone(),
        );
        self.readiness.auth = auth;
        self.sync_llvm_notice();
        cx.notify();
        self.check_remote_latest(cx);
    }

    /// Validates the active account's `.ROBLOSECURITY` cookie against Roblox asynchronously.
    pub(super) fn check_auth(&mut self, cx: &mut Context<'_, Self>) {
        let Some(user_id) = self.active_account_id() else {
            self.readiness.auth = AuthStatus::Missing;
            cx.notify();
            return;
        };
        let secrets_dir = self.secrets_dir.clone();
        if auth::has_account_cookie(&secrets_dir, user_id) {
            self.readiness.auth = AuthStatus::Checking;
        } else {
            self.readiness.auth = AuthStatus::Missing;
            cx.notify();
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res =
                spawn_tokio(
                    async move { auth::validate_account_cookie(&secrets_dir, user_id).await },
                )
                .await;
            let check = match res {
                Ok(c) => c,
                Err(e) => AuthCheck::NetworkError(e.to_string()),
            };
            this.update(cx, |this, cx| {
                // Ignore stale results if the user switched accounts while checking.
                if this.active_account_id() == Some(user_id) {
                    this.apply_auth_check(check, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn apply_auth_check(&mut self, check: AuthCheck, cx: &mut Context<'_, Self>) {
        match check {
            AuthCheck::Valid(user) => {
                self.on_account_signed_in(user, cx);
                return;
            }
            AuthCheck::Missing => {
                self.readiness.auth = AuthStatus::Missing;
            }
            AuthCheck::Invalid => {
                self.readiness.auth = AuthStatus::Invalid;
            }
            AuthCheck::NetworkError(err) => {
                self.readiness.auth = AuthStatus::NetworkError(err);
            }
        }
        cx.notify();
    }

    /// Updates in-memory account state and persists the newly authenticated/active account in `state.db`.
    fn on_account_signed_in(&mut self, user: AuthenticatedUser, cx: &mut Context<'_, Self>) {
        self.readiness.auth = AuthStatus::SignedIn(user.clone());
        for acct in &mut self.accounts {
            acct.is_active = acct.user.id == user.id;
            if acct.is_active {
                acct.user = user.clone();
            }
        }
        if !self.accounts.iter().any(|a| a.user.id == user.id) {
            self.accounts.insert(
                0,
                StoredAccount {
                    user: user.clone(),
                    validated_at: 0,
                    is_active: true,
                },
            );
        }
        if let Some(db) = self.db.clone() {
            cx.spawn(async move |this, cx| {
                if let Ok(Ok(accounts)) =
                    spawn_tokio(async move { db.upsert_account_and_activate(&user).await }).await
                {
                    this.update(cx, |this, cx| {
                        this.accounts = accounts;
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        }
        cx.notify();
    }

    /// Switches the active Roblox account and re-validates its stored cookie.
    pub(super) fn switch_account(&mut self, user_id: u64, cx: &mut Context<'_, Self>) {
        if self.active_account_id() == Some(user_id) {
            return;
        }
        for acct in &mut self.accounts {
            acct.is_active = acct.user.id == user_id;
        }
        if let Some(db) = self.db.clone() {
            cx.spawn(async move |this, cx| {
                if let Ok(Ok(accounts)) =
                    spawn_tokio(async move { db.set_active_account(user_id).await }).await
                {
                    this.update(cx, |this, cx| {
                        this.accounts = accounts;
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        }
        self.check_auth(cx);
    }

    /// Launches a managed Chromium sign-in window and captures `.ROBLOSECURITY` over CDP.
    #[expect(
        clippy::too_many_lines,
        reason = "async Quick Login create/poll/redeem state machine"
    )]
    pub(super) fn start_quick_login(&mut self, cx: &mut Context<'_, Self>) {
        // Cancel any previous Quick Login session first.
        if let Some(prev) = self.quick_login.take() {
            prev.cancel.store(true, Ordering::Relaxed);
            if let Some((code, key)) = prev.active_code {
                tokio_handle().spawn(async move { auth::cancel_quick_login(&code, &key).await });
            }
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.quick_login = Some(QuickLoginModal {
            opened_at: Instant::now(),
            state: QuickLoginUiState::Loading,
            code_copied_at: None,
            cancel: Arc::clone(&cancel),
            active_code: None,
        });
        cx.notify();

        let secrets_dir = self.secrets_dir.clone();
        cx.spawn(async move |this, cx| {
            let created = spawn_tokio(auth::create_quick_login()).await;
            let session = match created {
                Ok(Ok(s)) => s,
                Ok(Err(e)) | Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(ql) = &mut this.quick_login
                            && Arc::ptr_eq(&ql.cancel, &cancel)
                        {
                            ql.state = QuickLoginUiState::Error(format!("{e:#}").into());
                            cx.notify();
                        }
                    });
                    return;
                }
            };

            if cancel.load(Ordering::Relaxed) {
                let code = session.code;
                let key = session.private_key;
                tokio_handle().spawn(async move { auth::cancel_quick_login(&code, &key).await });
                return;
            }

            let qr_image = session
                .qr_png
                .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
            let code = session.code.clone();
            let private_key = session.private_key.clone();

            let still_open = this
                .update(cx, |this, cx| {
                    if let Some(ql) = &mut this.quick_login
                        && Arc::ptr_eq(&ql.cancel, &cancel)
                    {
                        ql.active_code = Some((code.clone(), private_key.clone()));
                        ql.state = QuickLoginUiState::Ready {
                            code: code.clone(),
                            qr_image: qr_image.clone(),
                            linked_account: None,
                            redeeming: false,
                        };
                        cx.notify();
                        return true;
                    }
                    false
                })
                .unwrap_or(false);

            if !still_open {
                return;
            }

            // Poll Roblox's Quick Login status endpoint every 2 seconds until validated or cancelled.
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let poll_code = code.clone();
                let poll_key = private_key.clone();
                let status = spawn_tokio(async move {
                    auth::poll_quick_login_status(&poll_code, &poll_key).await
                })
                .await;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match status {
                    Ok(Ok(QuickLoginStatus::UserLinked { account_name })) => {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(ql) = &mut this.quick_login
                                && Arc::ptr_eq(&ql.cancel, &cancel)
                                && let QuickLoginUiState::Ready { linked_account, .. } =
                                    &mut ql.state
                            {
                                *linked_account = account_name;
                                cx.notify();
                            }
                        });
                    }
                    Ok(Ok(QuickLoginStatus::Validated)) => {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(ql) = &mut this.quick_login
                                && Arc::ptr_eq(&ql.cancel, &cancel)
                                && let QuickLoginUiState::Ready { redeeming, .. } = &mut ql.state
                            {
                                *redeeming = true;
                                cx.notify();
                            }
                        });
                        let r_secrets = secrets_dir.clone();
                        let r_code = code.clone();
                        let r_key = private_key.clone();
                        let redeemed = spawn_tokio(async move {
                            auth::redeem_quick_login(&r_secrets, &r_code, &r_key).await
                        })
                        .await;
                        let _ = this.update(cx, |this, cx| {
                            match redeemed {
                                Ok(Ok(user)) => {
                                    this.quick_login = None;
                                    let name = user.name.clone();
                                    this.on_account_signed_in(user, cx);
                                    this.set_status(
                                        Status::Info(format!("Signed in as @{name}").into()),
                                        cx,
                                    );
                                }
                                Ok(Err(e)) | Err(e) => {
                                    if let Some(ql) = &mut this.quick_login
                                        && Arc::ptr_eq(&ql.cancel, &cancel)
                                    {
                                        ql.state =
                                            QuickLoginUiState::Error(format!("{e:#}").into());
                                    }
                                }
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Ok(Ok(QuickLoginStatus::ExpiredOrCancelled)) => {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(ql) = &mut this.quick_login
                                && Arc::ptr_eq(&ql.cancel, &cancel)
                            {
                                ql.active_code = None;
                                ql.state = QuickLoginUiState::Expired;
                                cx.notify();
                            }
                        });
                        return;
                    }
                    Ok(Ok(QuickLoginStatus::Created) | Err(_)) | Err(_) => {
                        // Still waiting or transient network hiccup; keep polling.
                    }
                }
            }
        })
        .detach();
    }

    pub(super) fn close_quick_login(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(ql) = self.quick_login.take() {
            ql.cancel.store(true, Ordering::Relaxed);
            if let Some((code, key)) = ql.active_code {
                tokio_handle().spawn(async move { auth::cancel_quick_login(&code, &key).await });
            }
            cx.notify();
        }
    }

    pub(super) fn copy_quick_login_code(&mut self, code: String, cx: &mut Context<'_, Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        if let Some(ql) = &mut self.quick_login {
            ql.code_copied_at = Some(Instant::now());
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_TTL).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn start_browser_login(&mut self, cx: &mut Context<'_, Self>) {
        if self.login_cancel.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.login_cancel = Some(cancel.clone());
        self.set_status(
            Status::Info("Complete sign-in in the browser window…".into()),
            cx,
        );

        let secrets_dir = self.secrets_dir.clone();
        cx.spawn(async move |this, cx| {
            let res =
                spawn_tokio(async move { auth::run_browser_login(&secrets_dir, cancel).await })
                    .await;
            this.update(cx, |this, cx| {
                this.login_cancel = None;
                match res {
                    Ok(Ok(BrowserLoginOutcome::SignedIn(user))) => {
                        let name = user.name.clone();
                        this.on_account_signed_in(user, cx);
                        this.set_status(Status::Info(format!("Signed in as @{name}").into()), cx);
                    }
                    Ok(Ok(BrowserLoginOutcome::Cancelled)) => {
                        this.set_status(Status::Info("Sign-in cancelled".into()), cx);
                    }
                    Ok(Err(e)) | Err(e) => {
                        this.set_status(Status::Error(format!("Sign-in failed: {e:#}").into()), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn cancel_login(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(cancel) = self.login_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
            self.set_status(Status::Info("Sign-in cancelled".into()), cx);
        }
    }

    pub(super) fn sign_out(&mut self, cx: &mut Context<'_, Self>) {
        let Some(user_id) = self.active_account_id() else {
            self.readiness.auth = AuthStatus::Missing;
            cx.notify();
            return;
        };
        let secrets_dir = self.secrets_dir.clone();
        let db = self.db.clone();
        self.accounts.retain(|a| a.user.id != user_id);
        if !self.accounts.iter().any(|a| a.is_active)
            && let Some(first) = self.accounts.first_mut()
        {
            first.is_active = true;
        }
        self.check_auth(cx);
        cx.spawn(async move |this, cx| {
            let res = spawn_tokio(async move {
                auth::delete_account_cookie(&secrets_dir, user_id).await?;
                if let Some(db) = db {
                    let accounts = db.remove_account(user_id).await?;
                    return Ok::<Option<Vec<StoredAccount>>, anyhow::Error>(Some(accounts));
                }
                Ok(None)
            })
            .await;
            this.update(cx, |this, cx| match res {
                Ok(Ok(accounts)) => {
                    if let Some(accounts) = accounts {
                        this.accounts = accounts;
                    }
                    this.set_status(Status::Info("Signed out".into()), cx);
                }
                Ok(Err(e)) | Err(e) => {
                    this.set_status(
                        Status::Error(format!("Couldn't remove cookie: {e:#}").into()),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    fn check_protocol_registration(cx: &mut Context<'_, Self>) {
        cx.spawn(async move |this, cx| {
            if let Ok(registered) =
                spawn_tokio(async move { protocol::is_protocol_registered().await }).await
            {
                this.update(cx, |this, cx| {
                    this.protocol_registered = registered;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn register_protocol(cx: &mut Context<'_, Self>) {
        cx.spawn(async move |this, cx| {
            let res = spawn_tokio(async move { protocol::register_protocol_handler().await }).await;
            this.update(cx, |this, cx| match res {
                Ok(Ok(())) => {
                    this.protocol_registered = true;
                    this.set_status(
                        Status::Info("Registered as roblox-player: launcher".into()),
                        cx,
                    );
                }
                Ok(Err(e)) | Err(e) => {
                    this.set_status(
                        Status::Error(format!("Couldn't register protocol: {e:#}").into()),
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    /// Handles a `roblox-player:` / `roblox:` browser launch URI: redeems `gameinfo` ticket for
    /// `.ROBLOSECURITY` if present, saves it, and launches the target place when ready.
    fn handle_launch_uri(&mut self, uri: LaunchUri, cx: &mut Context<'_, Self>) {
        if let Some(place_id) = uri.place_id {
            self.settings.place = place_id;
            self.place_text = place_id.to_string();
            self.changed(cx);
        }

        let secrets_dir = self.secrets_dir.clone();
        let should_launch = uri.place_id.is_some();

        if let Some(ticket) = uri.auth_ticket {
            self.readiness.auth = AuthStatus::Checking;
            self.set_status(Status::Info("Signing in from browser link…".into()), cx);
            cx.spawn(async move |this, cx| {
                let res =
                    spawn_tokio(
                        async move { auth::redeem_auth_ticket(&secrets_dir, &ticket).await },
                    )
                    .await;
                this.update(cx, |this, cx| match res {
                    Ok(Ok(user)) => {
                        let name = user.name.clone();
                        this.on_account_signed_in(user, cx);
                        if should_launch && matches!(this.readiness.action(), LaunchAction::Play) {
                            this.spawn_charon(cx);
                        } else {
                            this.set_status(
                                Status::Info(
                                    format!("Signed in as @{name} — finish setup to launch").into(),
                                ),
                                cx,
                            );
                        }
                    }
                    Ok(Err(e)) | Err(e) => {
                        this.set_status(
                            Status::Error(format!("Browser ticket failed: {e:#}").into()),
                            cx,
                        );
                        this.check_auth(cx);
                    }
                })
                .ok();
            })
            .detach();
        } else if let Some(user_id) = self.active_account_id() {
            self.readiness.auth = AuthStatus::Checking;
            cx.spawn(async move |this, cx| {
                let res = spawn_tokio(async move {
                    auth::validate_account_cookie(&secrets_dir, user_id).await
                })
                .await;
                let check = match res {
                    Ok(c) => c,
                    Err(e) => AuthCheck::NetworkError(e.to_string()),
                };
                this.update(cx, |this, cx| {
                    let valid = matches!(check, AuthCheck::Valid(_));
                    this.apply_auth_check(check, cx);
                    if valid
                        && should_launch
                        && matches!(this.readiness.action(), LaunchAction::Play)
                    {
                        this.spawn_charon(cx);
                    }
                })
                .ok();
            })
            .detach();
        } else {
            self.readiness.auth = AuthStatus::Missing;
            cx.notify();
        }
    }

    fn check_remote_latest(&self, cx: &mut Context<'_, Self>) {
        if self.settings.channel != Channel::Latest {
            return;
        }
        let Some(bin) = self.readiness.engine.path().map(PathBuf::from) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let latest = cx
                .background_spawn(async move { query_remote_latest(&bin) })
                .await;
            if let Some(latest) = latest {
                this.update(cx, |this, cx| {
                    this.readiness = this.readiness.clone().with_remote_latest(
                        &this.settings,
                        &this.cache_dir,
                        Some(latest),
                    );
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn blur_place(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.place_selected_all = false;
        self.place_error = None;
        if parse_place(&self.place_text).is_none() {
            self.place_text = self.settings.place.to_string();
        }
        window.focus(&self.root_focus, cx);
        cx.notify();
    }

    /// Flips a switch, starting its slide from wherever the knob is now.
    fn flip(&mut self, id: &'static str, was_on: bool) {
        let (x, _) = Glide::value(self.switch_glides.get(id), f32::from(u8::from(was_on)));
        self.switch_glides.insert(id, Glide::start(x, SWITCH_TIME));
    }

    /// Knob position for a switch, keeping frames coming while it moves.
    fn knob(&self, id: &'static str, on: bool, window: &Window) -> f32 {
        let (x, moving) = Glide::value(self.switch_glides.get(id), f32::from(u8::from(on)));
        if moving {
            window.request_animation_frame();
        }
        x
    }

    fn toggle_override(&mut self, id: &'static str, cx: &mut Context<'_, Self>) {
        let on = self.settings.graphics_on(id);
        self.flip(id, on);
        self.settings.set_graphics(id, !on);
        self.changed(cx);
    }

    fn turn_all_overrides_on(&mut self, cx: &mut Context<'_, Self>) {
        for o in GRAPHICS_OVERRIDES {
            if !self.settings.graphics_on(o.id) {
                self.flip(o.id, false);
            }
        }
        self.settings.graphics_off.clear();
        self.changed(cx);
    }

    /// Primary button / `Ctrl+Enter`: runs Install, Update, Sign in, or Play depending on readiness.
    fn primary_action(&mut self, cx: &mut Context<'_, Self>) {
        if self.active_pipeline.is_some() || self.verifying_launch {
            return;
        }
        match self.readiness.action() {
            LaunchAction::MissingTools { .. } => {}
            LaunchAction::Install {
                build_engine,
                compile_client,
            }
            | LaunchAction::Update {
                build_engine,
                compile_client,
                ..
            } => self.start_install_pipeline(build_engine, compile_client, cx),
            LaunchAction::SignIn { .. } => self.start_quick_login(cx),
            LaunchAction::Play => self.launch(cx),
        }
    }

    fn start_install_pipeline(
        &mut self,
        build_engine: bool,
        compile_client: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let mut steps = Vec::new();
        if build_engine {
            steps.push(PipelineStep::CompileEngine);
        }
        if compile_client {
            steps.push(PipelineStep::CompileClient);
        }
        if steps.is_empty() {
            return;
        }
        let first_visual = match steps[0] {
            PipelineStep::CompileEngine => StepVisual::Rust(RustBuildVisual::new(200)),
            PipelineStep::CompileClient => StepVisual::Wasm(WasmBuildVisual::Resolving),
            PipelineStep::WarmShaders => StepVisual::Shaders(ShaderWarmupVisual::new()),
        };
        let cancel = CancelHandle::new();
        self.active_pipeline = Some(ActivePipeline {
            steps: steps.clone(),
            step_index: 0,
            visual: first_visual,
            hovered_cell: None,
            error: None,
            retry_kind: RetryKind::InstallOrUpdate,
            cancel: cancel.clone(),
        });
        cx.notify();

        let workspace_dir = self.workspace_dir.clone();
        let cache_dir = self.cache_dir.clone();
        let pinned = self.settings.pinned_build().map(ToOwned::to_owned);
        let backend = self.settings.backend;
        let initial_bin = self.readiness.player_bin();
        let (tx, rx) = mpsc::channel::<PipelineEvent>();

        std::thread::spawn(move || {
            let send = |ev: PipelineEvent| {
                let _ = tx.send(ev);
            };
            for (index, &step) in steps.iter().enumerate() {
                if cancel.is_cancelled() {
                    send(PipelineEvent::Cancelled);
                    return;
                }
                send(PipelineEvent::StepStarted { index, step });
                let result = match step {
                    PipelineStep::CompileEngine => {
                        if let Some(ws) = workspace_dir.as_deref() {
                            run_cargo_build(ws, &cancel, send)
                        } else {
                            Err(
                                "charon-player binary not found (reinstall Charon or run from a source checkout)"
                                    .into(),
                            )
                        }
                    }
                    PipelineStep::CompileClient => {
                        let bin = if build_engine {
                            find_player_bin(workspace_dir.as_deref())
                                .unwrap_or_else(|| initial_bin.clone())
                        } else {
                            initial_bin.clone()
                        };
                        run_client_compile(
                            &bin,
                            &cache_dir,
                            pinned.as_deref(),
                            backend,
                            &cancel,
                            send,
                        )
                    }
                    PipelineStep::WarmShaders => Ok(()),
                };
                if let Err(err) = result {
                    if cancel.is_cancelled() {
                        send(PipelineEvent::Cancelled);
                    } else {
                        send(PipelineEvent::Failed(err));
                    }
                    return;
                }
            }
            send(PipelineEvent::Finished);
        });

        Self::poll_pipeline_channel(rx, cx);
    }

    fn poll_pipeline_channel(rx: mpsc::Receiver<PipelineEvent>, cx: &mut Context<'_, Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(24))
                    .await;
                let mut batch = Vec::new();
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(ev) => batch.push(ev),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                if !batch.is_empty() {
                    let mut done = false;
                    let ok = this
                        .update(cx, |this, cx| {
                            for ev in batch {
                                if this.apply_pipeline_event(ev, cx) {
                                    done = true;
                                }
                            }
                            cx.notify();
                        })
                        .is_ok();
                    if !ok || done {
                        break;
                    }
                }
                if disconnected {
                    break;
                }
            }
        })
        .detach();
    }

    /// Applies one [`PipelineEvent`]. Returns `true` if the pipeline stream is finished.
    fn apply_pipeline_event(&mut self, event: PipelineEvent, cx: &mut Context<'_, Self>) -> bool {
        match event {
            PipelineEvent::StepStarted { index, step } => {
                if let Some(pipe) = &mut self.active_pipeline {
                    pipe.step_index = index;
                    pipe.hovered_cell = None;
                    pipe.visual = match step {
                        PipelineStep::CompileEngine => StepVisual::Rust(RustBuildVisual::new(200)),
                        PipelineStep::CompileClient => StepVisual::Wasm(WasmBuildVisual::Resolving),
                        PipelineStep::WarmShaders => StepVisual::Shaders(ShaderWarmupVisual::new()),
                    };
                }
                false
            }
            PipelineEvent::RustUnitCount(n) => {
                if let Some(pipe) = &mut self.active_pipeline {
                    pipe.visual = StepVisual::Rust(RustBuildVisual::new(n));
                }
                false
            }
            PipelineEvent::RustArtifact {
                crate_name,
                fresh,
                is_final_bin,
            } => {
                if let Some(pipe) = &mut self.active_pipeline
                    && let StepVisual::Rust(vis) = &mut pipe.visual
                {
                    vis.record_unit(crate_name, fresh, is_final_bin);
                }
                false
            }
            PipelineEvent::Charon(ev) => {
                self.apply_charon_event(&ev, cx);
                false
            }
            PipelineEvent::Finished => {
                self.active_pipeline = None;
                self.refresh_cache(cx);
                self.set_status(Status::Info("Ready to launch".into()), cx);
                true
            }
            PipelineEvent::Cancelled => {
                self.active_pipeline = None;
                self.recheck_readiness(cx);
                self.set_status(Status::Info("Cancelled".into()), cx);
                true
            }
            PipelineEvent::Failed(msg) => {
                if let Some(pipe) = &mut self.active_pipeline {
                    pipe.error = Some(msg.into());
                } else {
                    self.set_status(Status::Error(msg.into()), cx);
                }
                self.recheck_readiness(cx);
                true
            }
        }
    }

    fn apply_charon_event(&mut self, ev: &CharonStatusEvent, cx: &mut Context<'_, Self>) {
        let Some(pipe) = &mut self.active_pipeline else {
            return;
        };
        match *ev {
            CharonStatusEvent::ClientVersion { .. } => {}
            CharonStatusEvent::Downloading { bytes, total_bytes } => {
                let started_at = match &pipe.visual {
                    StepVisual::Wasm(WasmBuildVisual::Downloading { started_at, .. }) => {
                        *started_at
                    }
                    _ => Instant::now(),
                };
                pipe.visual = StepVisual::Wasm(WasmBuildVisual::Downloading {
                    bytes,
                    total_bytes,
                    started_at,
                });
            }
            CharonStatusEvent::PatchingWasm => {
                pipe.visual = StepVisual::Wasm(WasmBuildVisual::Patching {
                    started_at: Instant::now(),
                });
            }
            CharonStatusEvent::CompilingWasm {
                wasm_bytes,
                threads,
                ref backend,
            } => {
                pipe.visual = StepVisual::Wasm(WasmBuildVisual::Compiling {
                    wasm_bytes,
                    threads,
                    llvm: backend.as_deref() == Some("llvm"),
                    started_at: Instant::now(),
                });
            }
            CharonStatusEvent::WasmReady { elapsed_ms, cached } => {
                pipe.visual = StepVisual::Wasm(WasmBuildVisual::Ready { elapsed_ms, cached });
            }
            CharonStatusEvent::ShaderCompiled { shaders, pipelines } => {
                if !matches!(pipe.visual, StepVisual::Shaders(_)) {
                    pipe.visual = StepVisual::Shaders(ShaderWarmupVisual::new());
                }
                if let StepVisual::Shaders(vis) = &mut pipe.visual {
                    vis.record_shader(shaders, pipelines);
                }
            }
            CharonStatusEvent::PipelineCompiled {
                shaders, pipelines, ..
            } => {
                if !matches!(pipe.visual, StepVisual::Shaders(_)) {
                    pipe.visual = StepVisual::Shaders(ShaderWarmupVisual::new());
                }
                if let StepVisual::Shaders(vis) = &mut pipe.visual {
                    vis.record_pipeline(shaders, pipelines);
                }
            }
            CharonStatusEvent::FirstFrame {
                shaders, pipelines, ..
            } => {
                if let StepVisual::Shaders(vis) = &mut pipe.visual {
                    vis.mark_first_frame(shaders, pipelines);
                }
                // Let the spark lattice settle briefly, then return to Home showing Client running.
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(480))
                        .await;
                    this.update(cx, |this, cx| {
                        if let Some(pipe) = &this.active_pipeline
                            && matches!(pipe.visual, StepVisual::Shaders(_))
                            && pipe.error.is_none()
                        {
                            this.active_pipeline = None;
                            this.refresh_cache(cx);
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    fn cancel_pipeline(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(pipe) = self.active_pipeline.take() {
            pipe.cancel.cancel();
            self.recheck_readiness(cx);
            self.set_status(Status::Info("Cancelled".into()), cx);
        }
    }

    fn retry_pipeline(&mut self, cx: &mut Context<'_, Self>) {
        let Some(pipe) = self.active_pipeline.take() else {
            return;
        };
        pipe.cancel.cancel();
        match pipe.retry_kind {
            RetryKind::InstallOrUpdate => {
                self.recheck_readiness(cx);
                self.primary_action(cx);
            }
            RetryKind::Launch => self.launch(cx),
        }
    }

    /// Verifies the active account's `.ROBLOSECURITY` asynchronously before starting `charon-player run`.
    fn launch(&mut self, cx: &mut Context<'_, Self>) {
        if self.verifying_launch || self.active_pipeline.is_some() {
            return;
        }
        let Some(user_id) = self.active_account_id() else {
            self.readiness.auth = AuthStatus::Missing;
            self.set_status(
                Status::Error("Not signed in — sign in to launch".into()),
                cx,
            );
            return;
        };
        self.verifying_launch = true;
        self.set_status(Status::Info("Verifying session…".into()), cx);

        let secrets_dir = self.secrets_dir.clone();
        cx.spawn(async move |this, cx| {
            let res =
                spawn_tokio(
                    async move { auth::validate_account_cookie(&secrets_dir, user_id).await },
                )
                .await;
            let check = match res {
                Ok(c) => c,
                Err(e) => AuthCheck::NetworkError(e.to_string()),
            };
            this.update(cx, |this, cx| {
                this.verifying_launch = false;
                match check {
                    AuthCheck::Valid(user) => {
                        this.on_account_signed_in(user, cx);
                        this.spawn_charon(cx);
                    }
                    AuthCheck::Missing => {
                        this.readiness.auth = AuthStatus::Missing;
                        this.set_status(
                            Status::Error("Not signed in — sign in to launch".into()),
                            cx,
                        );
                    }
                    AuthCheck::Invalid => {
                        this.readiness.auth = AuthStatus::Invalid;
                        this.set_status(
                            Status::Error("Session expired — sign in again".into()),
                            cx,
                        );
                    }
                    AuthCheck::NetworkError(err) => {
                        this.readiness.auth = AuthStatus::NetworkError(err.clone());
                        this.set_status(
                            Status::Error(format!("Couldn't verify session: {err}").into()),
                            cx,
                        );
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    #[expect(
        clippy::too_many_lines,
        reason = "spawns charon-player, pipes cookie stdin, streams stderr, and tracks exit"
    )]
    fn spawn_charon(&mut self, cx: &mut Context<'_, Self>) {
        if let Err(err) = std::fs::create_dir_all(&self.cache_dir) {
            let msg = format!("Failed to create cache dir: {err}");
            self.set_status(Status::Error(msg.into()), cx);
            return;
        }
        let place = self.settings.place;
        let cookie = self
            .active_account_id()
            .and_then(|uid| auth::read_account_cookie_blocking(&self.secrets_dir, uid));
        let mut args = self.settings.run_args(&self.cache_dir, cookie.is_some());
        args.push("--status-json".into());
        let spawned = Command::new(self.readiness.player_bin())
            .args(&args)
            .stdin(if cookie.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stderr(Stdio::piped())
            .spawn();
        match spawned {
            Ok(mut child) => {
                if let (Some(cookie), Some(mut stdin)) = (cookie, child.stdin.take()) {
                    let _ = stdin.write_all(cookie.expose().as_bytes());
                    let _ = stdin.flush();
                    // Drop stdin immediately so `charon-player --cookie-stdin` reads EOF.
                }
                let stderr = child.stderr.take();
                let cancel = CancelHandle::new();
                self.running_clients += 1;
                self.active_pipeline = Some(ActivePipeline {
                    steps: vec![PipelineStep::WarmShaders],
                    step_index: 0,
                    visual: StepVisual::Shaders(ShaderWarmupVisual::new()),
                    hovered_cell: None,
                    error: None,
                    retry_kind: RetryKind::Launch,
                    cancel: cancel.clone(),
                });
                self.set_status(Status::Info(format!("Launched place {place}").into()), cx);

                let (tx, rx) = mpsc::channel::<PipelineEvent>();
                let cancel_for_wait = cancel.clone();
                if let Some(err) = stderr {
                    std::thread::spawn(move || {
                        for line in BufReader::new(err).lines().map_while(Result::ok) {
                            if let Ok(ev) = serde_json::from_str::<CharonStatusEvent>(&line) {
                                let is_first_frame =
                                    matches!(ev, CharonStatusEvent::FirstFrame { .. });
                                let _ = tx.send(PipelineEvent::Charon(ev));
                                if is_first_frame {
                                    // Once the game window is live, detach cancel ownership so
                                    // closing the manager never kills the running game.
                                    let _ = cancel.take_child();
                                }
                            }
                        }
                    });
                }
                Self::poll_pipeline_channel(rx, cx);

                cancel_for_wait.set_child(child);
                cx.spawn(async move |this, cx| {
                    let exit = cx
                        .background_spawn(async move {
                            // Poll until the child exits or was detached on FirstFrame.
                            loop {
                                if let Some(mut c) = cancel_for_wait.take_child() {
                                    if cancel_for_wait.is_cancelled() {
                                        let _ = c.kill();
                                        return c.wait();
                                    }
                                    match c.try_wait() {
                                        Ok(Some(status)) => return Ok(status),
                                        Ok(None) => {
                                            cancel_for_wait.set_child(c);
                                            std::thread::sleep(Duration::from_millis(80));
                                        }
                                        Err(e) => return Err(e),
                                    }
                                } else {
                                    return Ok(std::process::ExitStatus::default());
                                }
                            }
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        this.running_clients = this.running_clients.saturating_sub(1);
                        if let Some(pipe) = &this.active_pipeline
                            && pipe.retry_kind == RetryKind::Launch
                        {
                            this.active_pipeline = None;
                        }
                        this.refresh_cache(cx);
                        if let Ok(status) = exit
                            && !status.success()
                        {
                            let msg = match status.code() {
                                Some(code) => format!("charon-player exited with code {code}"),
                                None => "charon-player terminated unexpectedly".into(),
                            };
                            this.set_status(Status::Error(msg.into()), cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Err(e) => {
                let msg = if e.kind() == std::io::ErrorKind::NotFound {
                    "charon-player binary not found — click Install to build it".to_owned()
                } else {
                    format!("Couldn't start charon-player: {e}")
                };
                self.set_status(Status::Error(msg.into()), cx);
            }
        }
    }

    fn copy_command(&mut self, cx: &mut Context<'_, Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.command_line()));
        self.copied_at = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_TTL).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    fn command_line(&self) -> String {
        std::iter::once("charon-player".to_owned())
            .chain(
                self.settings
                    .run_args(&self.cache_dir, self.active_account_id().is_some()),
            )
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn on_place_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let keystroke = &ev.keystroke;
        self.place_error = None;
        match keystroke.key.as_str() {
            "a" if keystroke.modifiers.control => {
                self.place_selected_all = !self.place_text.is_empty();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            "c" if keystroke.modifiers.control => {
                if !self.place_text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.place_text.clone()));
                }
                cx.stop_propagation();
                return;
            }
            "v" if keystroke.modifiers.control => {
                let pasted = cx.read_from_clipboard().and_then(|c| c.text());
                let Some(id) = pasted.as_deref().and_then(parse_place) else {
                    self.place_error =
                        Some("Clipboard doesn't contain a valid place ID or link".into());
                    cx.stop_propagation();
                    cx.notify();
                    return;
                };
                self.place_text = id.to_string();
                self.place_selected_all = false;
            }
            "backspace" if keystroke.modifiers.control => {
                self.place_text.clear();
                self.place_selected_all = false;
            }
            "backspace" | "delete" => {
                if self.place_selected_all {
                    self.place_text.clear();
                    self.place_selected_all = false;
                } else {
                    self.place_text.pop();
                }
            }
            "enter" | "escape" => {
                self.blur_place(window, cx);
                cx.stop_propagation();
                return;
            }
            k if k.len() == 1
                && k.as_bytes()[0].is_ascii_digit()
                && !keystroke.modifiers.control
                && !keystroke.modifiers.alt =>
            {
                if self.place_selected_all {
                    self.place_text.clear();
                    self.place_selected_all = false;
                }
                if self.place_text.len() < 18 {
                    self.place_text.push_str(k);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        match parse_place(&self.place_text) {
            Some(id) => {
                self.settings.place = id;
                self.changed(cx);
            }
            None => cx.notify(),
        }
    }
}

impl Render for Manager {
    #[expect(clippy::too_many_lines, reason = "root workspace shell render")]
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.main_scroll.apply(window);

        // Smoothly retarget the pipeline progress bar glide whenever the real fraction moves.
        if let Some(pipe) = &self.active_pipeline {
            let target = pipe.visual.progress_fraction();
            if (target - self.progress_last_target).abs() > 0.002 {
                let (cur, _) =
                    Glide::value(self.progress_glide.as_ref(), self.progress_last_target);
                self.progress_glide = Some(Glide::start(cur, PROGRESS_GLIDE_TIME));
                self.progress_last_target = target;
            }
        } else {
            self.progress_glide = None;
            self.progress_last_target = 0.0;
        }

        let enter_p = enter_progress(self.view_entered_at, VIEW_ENTER_TIME, window);
        let slide_y = (1.0 - enter_p) * 8.0;

        let stage_inner = match self.view {
            View::Home => self.home_content(window, cx).into_any_element(),
            View::Settings => self.settings_content(window, cx).into_any_element(),
        };
        let bar = self.main_scroll.scrollbar_metrics();

        let main_stage = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(theme::canvas())
            .child(
                div()
                    .id("main-scroll")
                    .track_scroll(self.main_scroll.handle())
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                        this.main_scroll.wheel(event.delta, window.line_height());
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .pt(px(slide_y))
                            .opacity(enter_p)
                            .child(stage_inner),
                    ),
            )
            .when_some(bar, |d, (top, height)| d.child(scrollbar(top, height)));

        div()
            .track_focus(&self.root_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    if this.place_focus.is_focused(window) {
                        this.blur_place(window, cx);
                    }
                    if this.account_menu_open {
                        this.account_menu_open = false;
                        cx.notify();
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &Launch, _, cx| this.primary_action(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleSettings, window, cx| match this.view {
                    View::Home => this.open_settings(this.section, window, cx),
                    View::Settings => this.close_settings(window, cx),
                }),
            )
            .on_action(cx.listener(|this, _: &CloseSettings, window, cx| {
                // Escape closes Quick Login / account popover / place field first, then cancels
                // login/pipeline, then returns to Install & Launch.
                if this.quick_login.is_some() {
                    this.close_quick_login(cx);
                } else if this.account_menu_open {
                    this.account_menu_open = false;
                    cx.notify();
                } else if this.place_focus.is_focused(window) {
                    this.blur_place(window, cx);
                } else if this.login_cancel.is_some() {
                    this.cancel_login(cx);
                } else if this.active_pipeline.is_some() && this.view == View::Home {
                    this.cancel_pipeline(cx);
                } else if this.view == View::Settings {
                    this.close_settings(window, cx);
                }
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::canvas())
            .font_family(theme::SANS)
            .text_sm()
            .text_color(theme::ink())
            .child(Self::top_bar(self.view == View::Settings))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.sidebar(window, cx))
                    .child(main_stage),
            )
            .when_some(self.quick_login.as_ref(), |d, modal| {
                d.child(Self::quick_login_modal(modal, window, cx))
            })
            .when_some(self.llvm_notice.as_ref(), |d, notice| {
                d.child(Self::llvm_notice_modal(notice, window, cx))
            })
    }
}

// Pieces shared across views.
impl Manager {
    /// Persistent top application header (`64px`, `bg-surface-container-low`), matching Stitch.
    fn top_bar(is_settings: bool) -> impl IntoElement {
        div()
            .flex_none()
            .h(px(64.))
            .px(px(24.))
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme::line())
            .bg(theme::surface_low())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(brand_mark(28.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(display("Charon", 20.))
                            .child(if is_settings {
                                div()
                                    .text_size(px(14.))
                                    .text_color(theme::ink_soft())
                                    .child("/  Settings")
                                    .into_any_element()
                            } else {
                                meta(concat!("v", env!("CARGO_PKG_VERSION"))).into_any_element()
                            }),
                    ),
            )
    }

    /// Experience place-ID input: type digits, Ctrl+A, Ctrl+C, or Ctrl+V a full link.
    fn place_field(
        &self,
        id: &'static str,
        compact: bool,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let editing = self.place_focus.is_focused(window);
        let has_error = self.place_error.is_some();
        let border = if has_error {
            theme::fault()
        } else if editing {
            theme::violet_light()
        } else {
            theme::line()
        };
        let friendly_name = (!compact)
            .then(|| home::place_friendly_name(self.settings.place))
            .flatten();

        div()
            .id(id)
            .track_focus(&self.place_focus)
            .when(compact, |d| d.w(px(220.)).h(px(36.)).px(px(12.)))
            .when(!compact, |d| d.flex_1().h(px(42.)).px(px(16.)))
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .bg(theme::well())
            .border_1()
            .border_color(border)
            .cursor_text()
            .when(!editing && !has_error, |d| {
                d.hover(|s| s.border_color(theme::outline()))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .font_family(theme::MONO)
                    .text_size(px(14.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(if self.place_text.is_empty() {
                        div()
                            .text_color(theme::outline())
                            .child("Place ID or experience link")
                    } else {
                        div()
                            .px(px(2.))
                            .rounded(px(3.))
                            .when(editing && self.place_selected_all, |d| {
                                d.bg(theme::violet().alpha(0.32))
                            })
                            .text_color(theme::ink())
                            .child(SharedString::from(self.place_text.clone()))
                    })
                    .when(editing && !self.place_selected_all, |d| {
                        d.child(
                            div()
                                .ml(px(1.))
                                .w(px(1.5))
                                .h(px(17.))
                                .bg(theme::violet_light()),
                        )
                    }),
            )
            .when_some(friendly_name, |d, name| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(13.))
                        .text_color(theme::ink_soft())
                        .child(name),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.place_selected_all = false;
                    window.focus(&this.place_focus, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.on_place_key(ev, window, cx);
            }))
    }
}
