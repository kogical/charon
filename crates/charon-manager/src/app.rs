//! The manager window: state, actions, install/update pipeline orchestration, and shared chrome.

mod home;
mod settings_view;

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use charon_webclient::graphics::GRAPHICS_OVERRIDES;
use gpui::{
    ClipboardItem, Context, FocusHandle, IntoElement, KeyBinding, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Render, SharedString, Styled as _, Window, actions, div,
    prelude::*, px,
};

use crate::pipeline::{
    CancelHandle, CharonStatusEvent, PipelineEvent, PipelineStep, run_cargo_build,
    run_client_compile,
};
use crate::readiness::{ClientStatus, EngineStatus, LaunchAction, Readiness, query_remote_latest};
use crate::scroll::SmoothScroll;
use crate::settings::{Channel, Settings, parse_place};
use crate::theme;
use crate::visualizer::{RustBuildVisual, ShaderWarmupVisual, StepVisual, WasmBuildVisual};
use crate::widgets::{Glide, brand_logotype, brand_mark, display, meta};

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
const SWITCH_TIME: Duration = Duration::from_millis(170);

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

/// Settings sections, in scroll order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Graphics,
    Client,
    Launch,
}

impl Section {
    const ALL: [Self; 3] = [Self::Graphics, Self::Client, Self::Launch];

    fn title(self) -> &'static str {
        match self {
            Self::Graphics => "Graphics",
            Self::Client => "Client build",
            Self::Launch => "Launch",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Graphics => 0,
            Self::Client => 1,
            Self::Launch => 2,
        }
    }

    fn from_index(ix: usize) -> Self {
        match ix {
            1 => Self::Client,
            2 => Self::Launch,
            _ => Self::Graphics,
        }
    }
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

pub(crate) struct Manager {
    settings: Settings,
    settings_path: PathBuf,
    view: View,
    section: Section,
    settings_scroll: SmoothScroll,
    /// A section to bring into view once its layout is known; `true` eases there.
    pending_scroll: Option<bool>,
    root_focus: FocusHandle,
    place_focus: FocusHandle,
    /// Text in the place field while it is being edited.
    place_text: String,
    place_selected_all: bool,
    place_error: Option<SharedString>,
    /// Switches mid-slide, by id.
    switch_glides: HashMap<&'static str, Glide>,
    /// Number of running `charon` child processes started from this window.
    running_clients: usize,
    readiness: Readiness,
    active_pipeline: Option<ActivePipeline>,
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
    pub(crate) fn new(
        initial_view: View,
        initial_section: Section,
        demo_step: Option<DemoStep>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let settings_path = Settings::path();
        let settings = Settings::load(&settings_path);
        let root_focus = cx.focus_handle();
        // Actions dispatch from the focused element up, so start with the root focused.
        window.focus(&root_focus, cx);

        let readiness = Readiness::probe(&settings, None);
        let mut manager = Self {
            place_text: settings.place.to_string(),
            place_selected_all: false,
            place_error: None,
            settings,
            settings_path,
            view: initial_view,
            section: initial_section,
            settings_scroll: SmoothScroll::default(),
            pending_scroll: (initial_view == View::Settings
                && initial_section != Section::Graphics)
                .then_some(false),
            root_focus,
            place_focus: cx.focus_handle(),
            switch_glides: HashMap::new(),
            running_clients: 0,
            readiness,
            active_pipeline: None,
            status: None,
            status_generation: 0,
            copied_at: None,
        };

        if let Some(demo) = demo_step {
            manager.apply_demo(demo);
        } else {
            manager.check_remote_latest(cx);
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
                let mut vis = RustBuildVisual::new(196);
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
                for i in 0..138 {
                    let name = sample_crates[i % sample_crates.len()].to_owned();
                    let fresh = i < 72;
                    vis.record_unit(name, fresh, false);
                }
                self.active_pipeline = Some(ActivePipeline {
                    steps: vec![PipelineStep::CompileEngine, PipelineStep::CompileClient],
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

    /// Saves settings after a change and re-renders.
    fn changed(&mut self, cx: &mut Context<'_, Self>) {
        if let Err(e) = self.settings.save(&self.settings_path) {
            self.set_status(
                Status::Error(format!("Couldn't save settings: {e:#}").into()),
                cx,
            );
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

    fn open_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.place_focus.is_focused(window) {
            self.blur_place(window, cx);
        }
        // Within Settings the list glides to the section; coming from Home it opens there.
        self.pending_scroll = Some(self.view == View::Settings);
        self.view = View::Settings;
        self.section = section;
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.place_focus.is_focused(window) {
            self.blur_place(window, cx);
        }
        self.view = View::Home;
        window.focus(&self.root_focus, cx);
        cx.notify();
    }

    fn refresh_cache(&mut self, cx: &mut Context<'_, Self>) {
        let before = self.settings.versions.clone();
        let cache = self.settings.cache_dir();
        self.settings.versions.sync_with_cache(&cache);
        let remote = self.readiness.remote_latest.clone();
        self.readiness = Readiness::probe(&self.settings, remote);
        if self.settings.versions == before {
            cx.notify();
        } else {
            self.changed(cx);
        }
        self.check_remote_latest(cx);
    }

    fn recheck_readiness(&mut self, cx: &mut Context<'_, Self>) {
        let cache = self.settings.cache_dir();
        self.settings.versions.sync_with_cache(&cache);
        self.readiness = Readiness::probe(&self.settings, self.readiness.remote_latest.clone());
        cx.notify();
        self.check_remote_latest(cx);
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
                    this.readiness = this
                        .readiness
                        .clone()
                        .with_remote_latest(&this.settings, Some(latest));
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

    /// Primary button / `Ctrl+Enter`: runs Install, Update, or Play depending on readiness.
    fn primary_action(&mut self, cx: &mut Context<'_, Self>) {
        if self.active_pipeline.is_some() {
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

        let workdir = self.settings.workdir.clone();
        let pinned = self.settings.pinned_build().map(ToOwned::to_owned);
        let initial_bin = self.readiness.charon_bin();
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
                    PipelineStep::CompileEngine => run_cargo_build(&workdir, &cancel, send),
                    PipelineStep::CompileClient => {
                        let bin = if build_engine {
                            Readiness::probe(
                                &Settings {
                                    workdir: workdir.clone(),
                                    ..Settings::default()
                                },
                                None,
                            )
                            .charon_bin()
                        } else {
                            initial_bin.clone()
                        };
                        run_client_compile(&bin, &workdir, pinned.as_deref(), &cancel, send)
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
            } => {
                pipe.visual = StepVisual::Wasm(WasmBuildVisual::Compiling {
                    wasm_bytes,
                    threads,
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

    fn launch(&mut self, cx: &mut Context<'_, Self>) {
        let place = self.settings.place;
        let mut args = self.settings.run_args();
        args.push("--status-json".into());
        let spawned = Command::new(self.readiness.charon_bin())
            .args(&args)
            .current_dir(&self.settings.workdir)
            .stderr(Stdio::piped())
            .spawn();
        match spawned {
            Ok(mut child) => {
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
                                Some(code) => format!("charon exited with code {code}"),
                                None => "charon terminated unexpectedly".into(),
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
                    "charon binary not found — click Install to build it".to_owned()
                } else {
                    format!("Couldn't start charon: {e}")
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
        std::iter::once("charon".to_owned())
            .chain(self.settings.run_args())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn has_cookie(&self) -> bool {
        self.settings
            .workdir
            .join(".secrets")
            .join("roblosecurity")
            .is_file()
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.view == View::Settings {
            if let Some(animate) = self.pending_scroll {
                if self
                    .settings_scroll
                    .go_to_item(self.section.index(), animate)
                {
                    self.pending_scroll = None;
                } else {
                    window.request_animation_frame();
                }
            }
            self.settings_scroll.apply(window);
            if self.pending_scroll.is_none()
                && let Some(active) = self.settings_scroll.active_item(Section::ALL.len())
            {
                self.section = Section::from_index(active);
            }
        }
        let view = match self.view {
            View::Home => self.home(window, cx).into_any_element(),
            View::Settings => self.settings_view(window, cx).into_any_element(),
        };
        div()
            .track_focus(&self.root_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    if this.place_focus.is_focused(window) {
                        this.blur_place(window, cx);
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
                // Escape leaves the place field first, then cancels an active pipeline, then
                // closes Settings.
                if this.place_focus.is_focused(window) {
                    this.blur_place(window, cx);
                } else if this.active_pipeline.is_some() && this.view == View::Home {
                    this.cancel_pipeline(cx);
                } else if this.view == View::Settings {
                    this.close_settings(window, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::canvas())
            .font_family(theme::SANS)
            .text_sm()
            .text_color(theme::ink())
            .child(view)
    }
}

// Pieces both views use.
impl Manager {
    /// Top bar shared by Home and Settings so toggling feels seamless with zero layout jump.
    fn top_bar<R: IntoElement>(
        subtitle: Option<&'static str>,
        right: R,
    ) -> impl IntoElement + use<R> {
        let brand = if let Some(label) = subtitle {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(brand_mark(22.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(display("Charon", 21.))
                        .child(div().text_color(theme::line_strong()).child("/"))
                        .child(div().text_color(theme::ink_soft()).child(label)),
                )
        } else {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(brand_logotype(26.))
                .child(
                    div()
                        .pt(px(2.))
                        .child(meta(concat!("v", env!("CARGO_PKG_VERSION")))),
                )
        };
        div()
            .flex_none()
            .h(px(60.))
            .px(theme::GRID)
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme::line())
            .bg(theme::canvas())
            .child(brand)
            .child(right)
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
            theme::violet()
        } else if compact {
            theme::line_strong()
        } else {
            theme::line()
        };
        div()
            .id(id)
            .track_focus(&self.place_focus)
            .when(compact, |d| d.w(px(212.)).h(px(36.)).px_3().rounded(px(8.)))
            .when(!compact, |d| d.flex_1().h(px(48.)).px_4().rounded(px(10.)))
            .flex()
            .items_center()
            .bg(theme::well())
            .border_1()
            .border_color(border)
            .font_family(theme::MONO)
            .when(!compact, |d| d.text_size(px(15.)))
            .cursor_text()
            .when(!editing && !has_error, |d| {
                d.hover(|s| s.border_color(theme::ink_muted()))
            })
            .child(if self.place_text.is_empty() {
                div()
                    .text_color(theme::ink_muted())
                    .child("place ID or link")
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
