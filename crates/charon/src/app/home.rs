//! Install & Launch home view (full-bleed hero banner, launch console, recent places, setup step
//! rail) and the Compiling Engine / active pipeline workspace view.

use gpui::{
    ClickEvent, Context, FontWeight, IntoElement, MouseMoveEvent, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::*, px, relative,
};

use super::{ActivePipeline, Manager, Status};
use crate::pipeline::PipelineStep;
use crate::readiness::{ClientStatus, EngineStatus, LaunchAction};
use crate::settings::Channel;
use crate::theme;
use crate::visualizer::{
    CANVAS_SIZE, StepVisual, WasmBuildVisual, hit_test_rust_cell, render_square,
};
use crate::widgets::{
    banner_fade_overlay, brand_banner, check_icon, chevron_disclosure, display, install_glyph, kbd,
    kbd_on_primary, meta, play_glyph, secondary_button,
};

/// Quick-pick recent experiences matching the Stitch design.
const QUICK_PLACES: &[(&str, &str, u64)] = &[
    ("Brookhaven RP", "Brookhaven RP", 4_924_922_222),
    ("Blox Fruits", "Blox Fruits", 2_753_915_549),
    ("Crossroads", "Classic: Crossroads", 1818),
];

/// Host target triple shown in the "Build engine" setup step.
fn host_target_label() -> String {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("x86_64", "linux") => "x86_64-unknown-linux-gnu".to_owned(),
        ("aarch64", "linux") => "aarch64-unknown-linux-gnu".to_owned(),
        ("x86_64", "macos") => "x86_64-apple-darwin".to_owned(),
        ("aarch64", "macos") => "aarch64-apple-darwin".to_owned(),
        ("x86_64", "windows") => "x86_64-pc-windows-msvc".to_owned(),
        (arch, os) => format!("{arch}-{os}"),
    }
}

/// Known friendly experience name for a place ID, if it matches a quick preset.
pub(super) fn place_friendly_name(place_id: u64) -> Option<&'static str> {
    QUICK_PLACES
        .iter()
        .find(|&&(_, _, id)| id == place_id)
        .map(|&(_, full, _)| full)
}

impl Manager {
    pub(super) fn home_content(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        if let Some(pipe) = &self.active_pipeline {
            self.pipeline_stage(pipe, window, cx).into_any_element()
        } else {
            self.install_launch_stage(window, cx).into_any_element()
        }
    }

    fn install_launch_stage(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let action = self.readiness.action();

        let banner = div()
            .relative()
            .w_full()
            .h(px(208.))
            .flex_none()
            .overflow_hidden()
            .child(brand_banner())
            .child(banner_fade_overlay());

        let body = if let LaunchAction::MissingTools { missing } = &action {
            self.missing_tools_section(missing, cx).into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(36.))
                .child(self.hero_and_console(&action, window, cx))
                .child(self.setup_plan_section(&action))
                .into_any_element()
        };

        div().w_full().flex().flex_col().child(banner).child(
            div()
                .relative()
                .mt(px(-28.))
                .px(px(32.))
                .pb(px(28.))
                .w_full()
                .max_w(px(880.))
                .child(body),
        )
    }

    #[expect(clippy::too_many_lines, reason = "declarative GPUI element tree")]
    fn hero_and_console(
        &self,
        action: &LaunchAction,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let headline: &'static str = if self.running_clients > 0 {
            "Client running"
        } else {
            match action {
                LaunchAction::Install {
                    build_engine: true,
                    compile_client: true,
                } => "Install Charon",
                LaunchAction::Install {
                    build_engine: true,
                    compile_client: false,
                } => "Build engine",
                LaunchAction::Install {
                    build_engine: false,
                    compile_client: true,
                } => "Compile client build",
                LaunchAction::Update { .. } => "Update Charon",
                LaunchAction::SignIn { expired: true } => "Session expired",
                LaunchAction::SignIn { expired: false } => "Sign in to Roblox",
                LaunchAction::Play if self.settings.channel == Channel::Previous => {
                    "Previous build pinned"
                }
                LaunchAction::Play
                | LaunchAction::MissingTools { .. }
                | LaunchAction::Install { .. } => "Ready to launch",
            }
        };

        let description: SharedString = match action {
            LaunchAction::Install { .. } => {
                "Charon builds a native engine, then compiles the current web client build for it. \
                 This happens once per client build. Steps that are already done are skipped."
                    .into()
            }
            LaunchAction::Update { reason, .. } => reason.clone().into(),
            LaunchAction::SignIn { expired: true } => {
                "Your Roblox session cookie is no longer valid. Sign in through the browser window \
                 to refresh it and launch natively."
                    .into()
            }
            LaunchAction::SignIn { expired: false } => {
                "Sign in with your Roblox account to launch experiences natively. Your session \
                 cookie is validated before every launch and kept locally."
                    .into()
            }
            LaunchAction::Play | LaunchAction::MissingTools { .. } => {
                "The native engine and current web client build are compiled and ready. Enter a \
                 place ID or pick a recent experience to launch."
                    .into()
            }
        };

        let console_label = match action {
            LaunchAction::Install { .. } | LaunchAction::Update { .. } => {
                "Experience to open when setup finishes"
            }
            LaunchAction::SignIn { .. }
            | LaunchAction::Play
            | LaunchAction::MissingTools { .. } => "Experience to open",
        };

        let signing_in = self.login_cancel.is_some();
        let (button_label, is_play): (&'static str, bool) = if self.verifying_launch {
            ("Verifying…", true)
        } else if signing_in {
            ("Waiting for sign-in…", false)
        } else {
            match action {
                LaunchAction::Install { .. } => ("Install and play", false),
                LaunchAction::Update { .. } => ("Update and play", false),
                LaunchAction::SignIn { expired: true } => ("Sign in again", true),
                LaunchAction::SignIn { expired: false } => ("Sign in", true),
                LaunchAction::Play | LaunchAction::MissingTools { .. } => ("Play", true),
            }
        };

        let glyph = if is_play {
            play_glyph(theme::on_primary())
                .size(px(13.))
                .into_any_element()
        } else {
            install_glyph(theme::on_primary())
                .size(px(16.))
                .into_any_element()
        };

        let primary_btn = div()
            .id("primary-action")
            .flex_none()
            .h(px(42.))
            .px(px(22.))
            .rounded(px(8.))
            .bg(theme::violet())
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(theme::violet_light()))
            .active(|s| s.bg(theme::violet_dark()))
            .child(glyph)
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::on_primary())
                    .child(button_label),
            )
            .when(!self.verifying_launch && !signing_in, |d| {
                d.child(kbd_on_primary("Ctrl ↵"))
            })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if this.login_cancel.is_none() {
                    this.primary_action(cx);
                }
            }));

        let quick_chips = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .mr(px(2.))
                            .text_size(px(13.))
                            .text_color(theme::ink_soft())
                            .child("Recent"),
                    )
                    .children(QUICK_PLACES.iter().map(|&(chip_label, _, place_id)| {
                        let selected = self.settings.place == place_id;
                        div()
                            .id(("quick-place", place_id))
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(8.))
                            .bg(theme::surface())
                            .border_1()
                            .text_size(px(13.))
                            .cursor_pointer()
                            .when(selected, |d| {
                                d.border_color(theme::violet_light().alpha(0.5))
                                    .text_color(theme::ink())
                            })
                            .when(!selected, |d| {
                                d.border_color(theme::line())
                                    .text_color(theme::ink_soft())
                                    .hover(|s| {
                                        s.text_color(theme::ink()).border_color(theme::outline())
                                    })
                            })
                            .child(chip_label)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.select_place(place_id, cx);
                            }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .text_color(theme::outline())
                    .child("Paste a link with")
                    .child(kbd("Ctrl V")),
            );

        let status_row = if let Some(err) = &self.place_error {
            Some(meta(err.clone()).text_color(theme::fault()))
        } else {
            match &self.status {
                Some(Status::Info(text)) => Some(meta(text.clone()).text_color(theme::gold())),
                Some(Status::Error(text)) => Some(meta(text.clone()).text_color(theme::fault())),
                None => None,
            }
        };

        div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(display(headline, 36.))
                    .child(
                        div()
                            .max_w(px(560.))
                            .text_size(px(14.))
                            .line_height(px(22.))
                            .text_color(theme::ink_soft())
                            .child(description),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::ink_soft())
                            .child(console_label),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(self.place_field("home-place", false, window, cx))
                            .child(primary_btn),
                    )
                    .child(quick_chips)
                    .when_some(status_row, |d, row| d.child(div().pt(px(2.)).child(row))),
            )
    }

    /// Vertical 3-step setup rail matching Stitch's "What setup will do" section.
    fn setup_plan_section(&self, action: &LaunchAction) -> impl IntoElement + use<> {
        let engine_done = matches!(self.readiness.engine, EngineStatus::Ready(_));
        let client_done = matches!(self.readiness.client, ClientStatus::Ready { .. });

        let build_label: SharedString = match self.settings.channel {
            Channel::Latest => self.settings.versions.current.as_ref().map_or_else(
                || "latest production build".into(),
                |b| b.upload.clone().into(),
            ),
            Channel::Previous => self
                .settings
                .versions
                .previous
                .as_ref()
                .map_or_else(|| "previous build".into(), |b| b.upload.clone().into()),
        };

        let remaining_steps = usize::from(!engine_done) + usize::from(!client_done) + 1;
        let summary_text: SharedString = match action {
            LaunchAction::Play => "Engine and client ready".into(),
            LaunchAction::SignIn { .. } => "Engine and client ready, sign in to play".into(),
            _ => match remaining_steps {
                3 => "3 steps, about 7 min".into(),
                2 => "2 steps, about 3 min".into(),
                _ => "1 step, under 1 min".into(),
            },
        };

        let target = host_target_label();

        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap_4()
                    .pb(px(8.))
                    .border_b_1()
                    .border_color(theme::line())
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::ink())
                            .child("What setup will do"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme::ink_soft())
                            .child(summary_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(setup_step_row(
                        1,
                        engine_done,
                        true,
                        "Build engine",
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(13.))
                            .text_color(theme::ink_soft())
                            .child("Native host for")
                            .child(meta(target).text_color(theme::ink())),
                        if engine_done { "Done" } else { "about 4 min" },
                    ))
                    .child(setup_step_row(
                        2,
                        client_done,
                        true,
                        "Compile client build",
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(13.))
                            .text_color(theme::ink_soft())
                            .child(meta(build_label).text_color(theme::ink()))
                            .child("AOT compiled to native code"),
                        if client_done { "Done" } else { "about 2 min" },
                    ))
                    .child(setup_step_row(
                        3,
                        false,
                        false,
                        "Warm shaders",
                        div()
                            .text_size(px(13.))
                            .text_color(theme::ink_soft())
                            .child(
                                "Prepares the WebGPU pipeline cache so the first frame does not stutter",
                            ),
                        "under 1 min",
                    )),
            )
    }

    fn missing_tools_section(
        &self,
        missing: &[&'static str],
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let missing_list = missing.join(" and ");
        let install_hint = if missing.contains(&"cargo") && missing.contains(&"git") {
            "Install git and the Rust toolchain (rustup.rs), then make sure both are on PATH."
        } else if missing.contains(&"cargo") {
            "Install the Rust toolchain from rustup.rs so cargo is on PATH."
        } else {
            "Install git from your package manager so it is available on PATH."
        };
        div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(display("Build tools required", 36.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(22.))
                            .text_color(theme::ink_soft())
                            .child(install_hint),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(theme::well())
                            .border_1()
                            .border_color(theme::fault().alpha(0.45))
                            .child(
                                meta(format!("Missing on PATH: {missing_list}"))
                                    .text_color(theme::fault()),
                            ),
                    )
                    .child(
                        secondary_button("recheck-tools")
                            .child("Re-check PATH")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.recheck_readiness(cx);
                            })),
                    ),
            )
    }

    // --- Active Pipeline ("Compiling Engine" Stitch screen) ---------------------------------

    #[expect(clippy::too_many_lines, reason = "declarative GPUI element tree")]
    fn pipeline_stage(
        &self,
        pipe: &ActivePipeline,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let step_num = pipe.step_index + 1;
        let step_total = pipe.steps.len().max(1);
        let title = match pipe.current_step() {
            PipelineStep::CompileEngine => "Building the engine",
            PipelineStep::CompileClient => "Compiling client build",
            PipelineStep::WarmShaders => "Warming shaders",
        };
        let subtitle = format!("Step {step_num} of {step_total}");
        let smooth_frac = self.pipeline_progress(pipe, window);

        let header = div()
            .flex()
            .items_start()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(display(title, 36.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(theme::ink_soft())
                            .child(subtitle),
                    ),
            )
            .child(
                secondary_button("cancel-pipeline")
                    .child("Cancel")
                    .child(kbd("Esc"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.cancel_pipeline(cx);
                    })),
            );

        // Horizontal 3-step (or N-step) progress bar rail.
        let step_rail = div()
            .flex()
            .gap(px(16.))
            .children(pipe.steps.iter().enumerate().map(|(ix, &step)| {
                let is_done = ix < pipe.step_index;
                let is_active = ix == pipe.step_index;
                let bar_fill_ratio = if is_done {
                    1.0
                } else if is_active {
                    smooth_frac
                } else {
                    0.0
                };
                let bar_color = if is_done {
                    theme::violet()
                } else {
                    theme::gold()
                };
                let num_color = if is_active {
                    theme::gold()
                } else if is_done {
                    theme::violet_light()
                } else {
                    theme::outline()
                };
                let label_color = if is_active {
                    theme::ink()
                } else {
                    theme::ink_soft()
                };
                let step_name = match step {
                    PipelineStep::CompileEngine => "Build engine",
                    PipelineStep::CompileClient => "Compile client build",
                    PipelineStep::WarmShaders => "Warm shaders",
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded_full()
                            .overflow_hidden()
                            .bg(if is_active {
                                theme::surface_highest()
                            } else {
                                theme::surface_high()
                            })
                            .when(bar_fill_ratio > 0., |d| {
                                d.child(
                                    div()
                                        .h_full()
                                        .w(relative(bar_fill_ratio))
                                        .rounded_full()
                                        .bg(bar_color),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .min_w_0()
                            .child(meta(format!("{}", ix + 1)).text_color(num_color))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(label_color)
                                    .child(step_name),
                            ),
                    )
            }));

        let visualizer_box = div()
            .flex_none()
            .p(px(16.))
            .rounded(px(12.))
            .bg(theme::well())
            .border_1()
            .border_color(theme::line())
            .child(self.pipeline_square(pipe, window, cx));

        let details_col = self.pipeline_details_column(pipe, window, cx);

        div()
            .px(px(32.))
            .py(px(32.))
            .w_full()
            .max_w(px(960.))
            .flex()
            .flex_col()
            .gap(px(32.))
            .child(header)
            .child(step_rail)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(48.))
                    .child(visualizer_box)
                    .child(details_col),
            )
            .when_some(pipe.error.clone(), |d, err| {
                d.child(Self::pipeline_error_card(err, cx))
            })
    }

    #[expect(clippy::too_many_lines, reason = "declarative GPUI element tree")]
    fn pipeline_details_column(
        &self,
        pipe: &ActivePipeline,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let (headline_count, subline_prefix, subline_code): (
            SharedString,
            &'static str,
            Option<SharedString>,
        ) = match &pipe.visual {
            StepVisual::Rust(v) => {
                let count = format!("{} of {} crates", v.completed, v.total).into();
                if let Some(idx) = pipe.hovered_cell
                    && let Some(cell) = v.cells.get(idx)
                    && let Some(name) = &cell.name
                {
                    (count, "Inspecting ", Some(name.clone()))
                } else if v.linking {
                    (count, "Linking ", Some("charon".into()))
                } else if let Some(name) = &v.latest_crate {
                    (count, "Now compiling ", Some(name.clone()))
                } else {
                    (count, "Preparing build graph…", None)
                }
            }
            StepVisual::Wasm(w) => match w {
                WasmBuildVisual::Resolving => (
                    "Resolving build".into(),
                    "Querying latest client manifest…",
                    None,
                ),
                WasmBuildVisual::Downloading {
                    bytes, total_bytes, ..
                } => {
                    #[expect(clippy::cast_precision_loss, reason = "byte display formatting")]
                    let got_mb = *bytes as f64 / (1024. * 1024.);
                    let headline = match total_bytes {
                        #[expect(clippy::cast_precision_loss, reason = "byte display formatting")]
                        Some(tot) => {
                            format!("{got_mb:.1} of {:.1} MB", *tot as f64 / (1024. * 1024.)).into()
                        }
                        None => format!("{got_mb:.1} MB").into(),
                    };
                    (headline, "Downloading ", Some("WebClient.wasm".into()))
                }
                WasmBuildVisual::Patching { .. } => (
                    "Patching module".into(),
                    "Preparing ",
                    Some("WebClient.wasm".into()),
                ),
                WasmBuildVisual::Compiling {
                    wasm_bytes,
                    threads,
                    llvm,
                    ..
                } => {
                    #[expect(clippy::cast_precision_loss, reason = "byte display formatting")]
                    let mb = *wasm_bytes as f64 / (1024. * 1024.);
                    (
                        format!("{mb:.1} MB of wasm").into(),
                        if *llvm {
                            "LLVM AOT across "
                        } else {
                            "Cranelift AOT across "
                        },
                        Some(format!("{threads} threads").into()),
                    )
                }
                WasmBuildVisual::Ready { elapsed_ms, cached } => {
                    if *cached {
                        (
                            "Client cached".into(),
                            "Loaded compiled build from cache",
                            None,
                        )
                    } else {
                        #[expect(clippy::cast_precision_loss, reason = "ms display formatting")]
                        let secs = *elapsed_ms as f64 / 1000.;
                        (
                            "Client compiled".into(),
                            "Finished in ",
                            Some(format!("{secs:.1}s").into()),
                        )
                    }
                }
            },
            StepVisual::Shaders(s) => (
                format!("{} shaders · {} pipelines", s.shaders, s.pipelines).into(),
                "Warming ",
                Some("WebGPU pipeline cache".into()),
            ),
        };

        let legend_items: [(&'static str, gpui::Rgba); 3] = match &pipe.visual {
            StepVisual::Rust(_) => [
                ("Built this run", theme::violet()),
                ("Already cached", theme::violet_dark()),
                ("Waiting", theme::surface_high()),
            ],
            StepVisual::Wasm(_) => [
                ("Active / downloaded", theme::violet()),
                ("Leading edge", theme::gold()),
                ("Waiting", theme::surface_high()),
            ],
            StepVisual::Shaders(_) => [
                ("Shaders compiled", theme::gold()),
                ("Pipelines compiled", theme::violet()),
                ("Waiting", theme::surface_high()),
            ],
        };

        let open_t = self.output_disclosure_t(window);

        let log_drawer = if self.show_build_output {
            let entries: Vec<(SharedString, SharedString, bool)> = match &pipe.visual {
                StepVisual::Rust(v) => v
                    .recent_log
                    .iter()
                    .take(7)
                    .map(|e| {
                        (
                            if e.cached { "Fresh" } else { "Compiling" }.into(),
                            e.crate_name.clone(),
                            e.cached,
                        )
                    })
                    .collect(),
                _ => vec![(
                    "Status".into(),
                    pipe.visual.readout(pipe.hovered_cell),
                    false,
                )],
            };
            Some(
                div()
                    .mt(px(8.))
                    .p(px(14.))
                    .rounded(px(12.))
                    .bg(theme::well())
                    .border_1()
                    .border_color(theme::line())
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(entries.into_iter().map(|(verb, target, cached)| {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .font_family(theme::MONO)
                            .text_size(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_color(if cached {
                                                theme::outline()
                                            } else {
                                                theme::violet_light()
                                            })
                                            .child(verb),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(if cached {
                                                theme::ink_soft()
                                            } else {
                                                theme::ink()
                                            })
                                            .child(target),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(if cached {
                                        theme::ink_soft()
                                    } else {
                                        theme::gold()
                                    })
                                    .child(if cached { "cached" } else { "built" }),
                            )
                    })),
            )
        } else {
            None
        };

        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::ink())
                            .child(headline_count),
                    )
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(4.))
                            .text_size(px(14.))
                            .text_color(theme::ink_soft())
                            .child(subline_prefix)
                            .when_some(subline_code, |d, code| {
                                d.child(
                                    div()
                                        .font_family(theme::MONO)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(px(14.))
                                        .text_color(theme::ink())
                                        .child(code),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(legend_items.into_iter().map(|(label, color)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(13.))
                            .text_color(theme::ink_soft())
                            .child(div().size(px(10.)).rounded(px(2.)).bg(color))
                            .child(label)
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("toggle-build-output")
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::ink_soft())
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme::ink()))
                            .child(chevron_disclosure(theme::ink_soft(), open_t))
                            .child(if self.show_build_output {
                                "Hide build output"
                            } else {
                                "Show build output"
                            })
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.toggle_build_output(cx);
                            })),
                    )
                    .children(log_drawer),
            )
    }

    fn pipeline_square(
        &self,
        pipe: &ActivePipeline,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let rust_cell_count = match &pipe.visual {
            StepVisual::Rust(v) => Some(v.cells.len()),
            _ => None,
        };
        let mut square_wrap = div()
            .id("pipeline-square")
            .relative()
            .size(px(CANVAS_SIZE))
            .child(render_square(
                pipe.visual.clone(),
                pipe.hovered_cell,
                window,
            ));

        if let Some(count) = rust_cell_count {
            square_wrap =
                square_wrap.on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                    // Approximate local offset inside the left-aligned visualizer well:
                    // sidebar (252) + main padding (32) + well padding (16) = 300px X
                    // topbar (64) + main padding (32) + header (~68) + gap (32) + rail (~36) + gap (32) + well padding (16) = 280px Y
                    let local = gpui::point(ev.position.x - px(300.), ev.position.y - px(280.));
                    let next = hit_test_rust_cell(local, count);
                    if let Some(pipe) = &mut this.active_pipeline
                        && pipe.hovered_cell != next
                    {
                        pipe.hovered_cell = next;
                        cx.notify();
                    }
                }));
        }
        square_wrap
    }

    fn pipeline_error_card(
        err: SharedString,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        div()
            .w_full()
            .p(px(16.))
            .rounded(px(12.))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::fault().alpha(0.55))
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(theme::MONO)
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(theme::fault())
                    .child(err),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("retry-pipeline")
                            .h(px(34.))
                            .px(px(16.))
                            .rounded(px(8.))
                            .bg(theme::violet())
                            .flex()
                            .items_center()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::on_primary())
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::violet_light()))
                            .active(|s| s.bg(theme::violet_dark()))
                            .child("Retry")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.retry_pipeline(cx);
                            })),
                    )
                    .child(
                        secondary_button("dismiss-pipeline-error")
                            .child("Back")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.cancel_pipeline(cx);
                            })),
                    ),
            )
    }
}

fn setup_step_row(
    num: usize,
    done: bool,
    connect_next: bool,
    title: &'static str,
    detail: impl IntoElement,
    eta: &'static str,
) -> impl IntoElement {
    div()
        .relative()
        .flex()
        .gap(px(16.))
        .when(connect_next, |d| d.pb(px(24.)))
        .when(connect_next, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(13.5))
                    .top(px(32.))
                    .bottom_0()
                    .w(px(1.))
                    .bg(theme::line()),
            )
        })
        .child(
            div()
                .relative()
                .size(px(28.))
                .flex_none()
                .rounded_full()
                .bg(theme::canvas())
                .border_1()
                .border_color(if done {
                    theme::violet_light().alpha(0.6)
                } else {
                    theme::gold().alpha(0.6)
                })
                .flex()
                .items_center()
                .justify_center()
                .child(if done {
                    check_icon(theme::violet_light()).into_any_element()
                } else {
                    meta(num.to_string())
                        .text_color(theme::gold())
                        .into_any_element()
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pt(px(2.))
                .flex()
                .items_baseline()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::ink())
                                .child(title),
                        )
                        .child(detail),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(13.))
                        .text_color(if done {
                            theme::violet_light()
                        } else {
                            theme::ink_soft()
                        })
                        .child(eta),
                ),
        )
}
