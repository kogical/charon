//! The front page: client build readout, Install / Update / Play launch console, the stepped
//! live compilation visualizer, and a three-column configuration summary.

use std::time::SystemTime;

use charon_webclient::graphics::GRAPHICS_OVERRIDES;
use gpui::{
    ClickEvent, Context, FontWeight, IntoElement, MouseMoveEvent, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::*, px,
};

use super::{ActivePipeline, Manager, Section, Status};
use crate::readiness::{ClientStatus, EngineStatus, LaunchAction};
use crate::settings::Channel;
use crate::theme;
use crate::versions;
use crate::visualizer::{CANVAS_SIZE, StepVisual, hit_test_rust_cell, render_square};
use crate::widgets::{
    chevron_right, chrome_button, display, drafting_field, install_glyph, kbd, meta, play_glyph,
    sliders_icon,
};

impl Manager {
    pub(super) fn home(
        &self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let settings_button = chrome_button("open-settings")
            .child(sliders_icon(theme::ink_soft()))
            .child("Settings")
            .child(kbd("Ctrl ,"))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_settings(this.section, window, cx);
            }));

        let center = if let Some(pipe) = &self.active_pipeline {
            Self::pipeline_hero(pipe, window, cx).into_any_element()
        } else {
            self.hero(window, cx).into_any_element()
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(Self::top_bar(None, settings_button))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .px(theme::GRID)
                    .child(drafting_field())
                    .child(center),
            )
            .child(self.summary_strip(cx))
    }

    fn hero(&self, window: &Window, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        let action = self.readiness.action();
        if let LaunchAction::MissingTools { missing } = action {
            return Self::missing_tools_hero(&missing, cx).into_any_element();
        }

        let cookie_ready = self.has_cookie();
        let headline = if self.running_clients > 0 {
            "Client running"
        } else {
            match &action {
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
                } => "Compile client",
                LaunchAction::Update { .. } => "Update available",
                LaunchAction::Play if self.settings.channel == Channel::Previous => {
                    "Previous build pinned"
                }
                LaunchAction::Play
                | LaunchAction::MissingTools { .. }
                | LaunchAction::Install { .. } => "Ready to launch",
            }
        };

        let subline = match &action {
            LaunchAction::Install {
                build_engine,
                compile_client,
            } => {
                let text = match (build_engine, compile_client) {
                    (true, true) => {
                        "Builds the native engine and compiles the active client build once."
                    }
                    (true, false) => "Compiles the native charon binary from this workspace.",
                    (false, true) => {
                        "Downloads and AOT-compiles WebClient.wasm into the local cache."
                    }
                    (false, false) => "Everything is ready.",
                };
                div()
                    .text_size(px(14.))
                    .text_color(theme::ink_soft())
                    .child(text)
            }
            LaunchAction::Update { reason, .. } => div()
                .text_size(px(14.))
                .text_color(theme::ink_soft())
                .child(SharedString::from(reason.clone())),
            LaunchAction::Play if !cookie_ready => div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(14.))
                .text_color(theme::ink_soft())
                .child("No login cookie found — run")
                .child(kbd("just secret-check"))
                .child("before launching."),
            LaunchAction::Play | LaunchAction::MissingTools { .. } => div()
                .text_size(px(14.))
                .text_color(theme::ink_soft())
                .child("Enter a place ID or paste any experience link with Ctrl+V."),
        };

        div()
            .relative()
            .w_full()
            .max_w(px(600.))
            .flex()
            .flex_col()
            .items_center()
            .gap_6()
            .child(self.build_badge(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(display(headline, 40.))
                    .child(subline),
            )
            .child(self.launch_console(&action, window, cx))
            .child(self.status_line(&action))
            .into_any_element()
    }

    fn missing_tools_hero(
        missing: &[&'static str],
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let missing_list = missing.join(" and ");
        let install_hint = if missing.contains(&"cargo") && missing.contains(&"git") {
            "Install git and the Rust toolchain (rustup.rs), then make sure both are on PATH."
        } else if missing.contains(&"cargo") {
            "Install the Rust toolchain from rustup.rs so cargo is on PATH."
        } else {
            "Install git from your package manager so it is available on PATH."
        };
        div()
            .relative()
            .w_full()
            .max_w(px(540.))
            .p_6()
            .rounded(px(14.))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::line_strong())
            .flex()
            .flex_col()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .bg(theme::well())
                    .border_1()
                    .border_color(theme::fault().alpha(0.45))
                    .child(div().size(px(7.)).rounded_full().bg(theme::fault()))
                    .child(
                        meta(format!("Missing on PATH: {missing_list}")).text_color(theme::fault()),
                    ),
            )
            .child(display("Build tools required", 32.))
            .child(
                div()
                    .text_center()
                    .text_size(px(14.))
                    .line_height(px(21.))
                    .text_color(theme::ink_soft())
                    .child(install_hint),
            )
            .child(
                div().pt_2().flex().items_center().gap_3().child(
                    chrome_button("recheck-tools")
                        .child("Re-check PATH")
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.recheck_readiness(cx)),
                        ),
                ),
            )
    }

    /// Focused, calm stepped build view shown while compiling engine, compiling client, or
    /// warming WebGPU shaders.
    fn pipeline_hero(
        pipe: &ActivePipeline,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let step_num = pipe.step_index + 1;
        let step_total = pipe.steps.len().max(1);
        let step_label = pipe.current_step().label();
        let readout = pipe.visual.readout(pipe.hovered_cell);
        let square_wrap = Self::pipeline_square(pipe, window, cx);

        div()
            .relative()
            .w_full()
            .max_w(px(540.))
            .flex()
            .flex_col()
            .items_center()
            .gap_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(5.))
                    .child(meta(format!("Step {step_num}/{step_total}")).text_color(theme::gold()))
                    .child(display(step_label, 30.)),
            )
            .child(square_wrap)
            .when_some(pipe.error.clone(), |d, err| {
                d.child(Self::pipeline_error_card(err, cx))
            })
            .when(pipe.error.is_none(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .h(px(20.))
                                .flex()
                                .items_center()
                                .child(meta(readout).text_color(theme::ink_soft())),
                        )
                        .child(
                            chrome_button("cancel-pipeline")
                                .child("Cancel")
                                .child(kbd("Esc"))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.cancel_pipeline(cx);
                                })),
                        ),
                )
            })
    }

    fn pipeline_square(
        pipe: &ActivePipeline,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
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
            square_wrap = square_wrap.on_mouse_move(cx.listener(
                move |this, ev: &MouseMoveEvent, window, cx| {
                    let win = window.viewport_size();
                    let top_bar_h = 60.0_f32;
                    let strip_h = 104.0_f32;
                    let body_h = (f32::from(win.height) - top_bar_h - strip_h).max(CANVAS_SIZE);
                    let square_left = (f32::from(win.width) - CANVAS_SIZE) * 0.5;
                    let square_top = top_bar_h + (body_h - CANVAS_SIZE) * 0.5 - 6.0;
                    let local = gpui::point(
                        ev.position.x - px(square_left),
                        ev.position.y - px(square_top),
                    );
                    let next = hit_test_rust_cell(local, count);
                    if let Some(pipe) = &mut this.active_pipeline
                        && pipe.hovered_cell != next
                    {
                        pipe.hovered_cell = next;
                        cx.notify();
                    }
                },
            ));
        }
        square_wrap
    }

    fn pipeline_error_card(
        err: SharedString,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        div()
            .w_full()
            .max_w(px(480.))
            .p_4()
            .rounded(px(10.))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::fault().alpha(0.55))
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(
                div()
                    .text_center()
                    .font_family(theme::MONO)
                    .text_xs()
                    .line_height(px(18.))
                    .text_color(theme::fault())
                    .child(err),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id("retry-pipeline")
                            .h(px(32.))
                            .px_4()
                            .rounded(px(8.))
                            .bg(theme::violet())
                            .flex()
                            .items_center()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::on_accent())
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::violet_light()))
                            .active(|s| s.bg(theme::violet_dark()))
                            .child("Retry")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.retry_pipeline(cx);
                            })),
                    )
                    .child(
                        chrome_button("dismiss-pipeline-error")
                            .child("Back")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.cancel_pipeline(cx);
                            })),
                    ),
            )
    }

    fn build_badge(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        let build = match self.settings.channel {
            Channel::Latest => self.settings.versions.current.as_ref(),
            Channel::Previous => self.settings.versions.previous.as_ref(),
        };
        let compiled_ready = matches!(self.readiness.client, ClientStatus::Ready { .. });
        let update_available =
            matches!(self.readiness.client, ClientStatus::UpdateAvailable { .. });
        let (channel_label, build_label): (&'static str, SharedString) =
            match (self.settings.channel, build) {
                (Channel::Latest, Some(b)) => ("Latest", b.upload.clone().into()),
                (Channel::Latest, None) => ("Latest", "not compiled yet".into()),
                (Channel::Previous, Some(b)) => ("Previous", b.upload.clone().into()),
                (Channel::Previous, None) => ("Previous", "not cached".into()),
            };
        let dot_color = if update_available {
            theme::gold()
        } else if compiled_ready {
            theme::violet_light()
        } else {
            theme::ink_muted()
        };
        div()
            .id("hero-build-pill")
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(30.))
            .px(px(14.))
            .rounded_full()
            .bg(theme::surface())
            .border_1()
            .border_color(theme::line())
            .cursor_pointer()
            .hover(|s| {
                s.bg(theme::surface_hover())
                    .border_color(theme::line_strong())
            })
            .active(|s| s.bg(theme::well()))
            .child(div().flex_none().size(px(7.)).rounded_full().bg(dot_color))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::ink())
                    .child(channel_label),
            )
            .child(div().w(px(1.)).h(px(12.)).bg(theme::line_strong()))
            .child(
                meta(build_label).text_color(if compiled_ready || update_available {
                    theme::ink_soft()
                } else {
                    theme::ink_muted()
                }),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_settings(Section::Client, window, cx);
            }))
    }

    fn launch_console(
        &self,
        action: &LaunchAction,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let (button_label, is_play) = match action {
            LaunchAction::Install { .. } => ("Install", false),
            LaunchAction::Update { .. } => ("Update", false),
            LaunchAction::Play | LaunchAction::MissingTools { .. } => ("Play", true),
        };
        let glyph = if is_play {
            play_glyph(theme::on_accent())
                .size(px(14.))
                .into_any_element()
        } else {
            install_glyph(theme::on_accent())
                .size(px(15.))
                .into_any_element()
        };
        div()
            .w_full()
            .p(px(10.))
            .rounded(px(14.))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::line_strong())
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .pl_2()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::ink_muted())
                            .child("Place"),
                    )
                    .child(self.place_field("home-place", false, window, cx)),
            )
            .child(
                div()
                    .id("primary-action")
                    .flex_none()
                    .h(px(48.))
                    .px(px(24.))
                    .rounded(px(10.))
                    .bg(theme::violet())
                    .flex()
                    .items_center()
                    .gap_3()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::mix(theme::violet(), theme::violet_light(), 0.35)))
                    .active(|s| s.bg(theme::violet_dark()))
                    .child(glyph)
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::on_accent())
                            .child(button_label),
                    )
                    .child(
                        div()
                            .font_family(theme::MONO)
                            .text_size(px(11.))
                            .text_color(theme::on_accent().alpha(0.72))
                            .child("Ctrl ⏎"),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.primary_action(cx))),
            )
    }

    fn status_line(&self, action: &LaunchAction) -> impl IntoElement {
        let content = if let Some(err) = &self.place_error {
            Some(meta(err.clone()).text_color(theme::fault()))
        } else {
            match &self.status {
                Some(Status::Info(text)) => Some(meta(text.clone()).text_color(theme::gold())),
                Some(Status::Error(text)) => Some(meta(text.clone()).text_color(theme::fault())),
                None => {
                    let hint = match action {
                        LaunchAction::Install { .. } => {
                            "Ctrl+Enter starts setup  |  Only missing steps will run"
                        }
                        LaunchAction::Update { .. } => {
                            "Ctrl+Enter updates  |  Cached steps are skipped automatically"
                        }
                        LaunchAction::Play | LaunchAction::MissingTools { .. } => {
                            "Ctrl+V pastes any experience link  |  Ctrl+Enter launches"
                        }
                    };
                    Some(meta(hint).text_color(theme::ink_muted()))
                }
            }
        };
        div()
            .h(px(18.))
            .flex()
            .items_center()
            .when_some(content, gpui::ParentElement::child)
    }

    /// Three columns along the bottom: what will launch. Each opens its settings section.
    fn summary_strip(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        let s = &self.settings;
        let now = versions::unix_secs(SystemTime::now());

        let build = match s.channel {
            Channel::Latest => s.versions.current.as_ref(),
            Channel::Previous => s.versions.previous.as_ref(),
        };
        let client_ready = matches!(self.readiness.client, ClientStatus::Ready { .. });
        let engine_ready = matches!(self.readiness.engine, EngineStatus::Ready(_));
        let (build_value, build_ready): (SharedString, bool) = match build {
            Some(b) => (b.upload.clone().into(), client_ready && engine_ready),
            None => ("Not compiled yet".into(), false),
        };
        let build_note: SharedString = match (s.channel, build) {
            (Channel::Latest, Some(b)) => {
                if client_ready {
                    format!("latest, seen {}", versions::age(b.seen_at, now)).into()
                } else {
                    "needs AOT compile".into()
                }
            }
            (Channel::Latest, None) => "follows production".into(),
            (Channel::Previous, Some(b)) => {
                format!("pinned, seen {}", versions::age(b.seen_at, now)).into()
            }
            (Channel::Previous, None) => "no previous build cached".into(),
        };

        let on = GRAPHICS_OVERRIDES
            .iter()
            .filter(|o| s.graphics_on(o.id))
            .count();
        let flags: usize = GRAPHICS_OVERRIDES
            .iter()
            .filter(|o| s.graphics_on(o.id))
            .map(|o| o.flags.len())
            .sum();
        let graphics_value: SharedString = match on {
            0 => "Web client defaults".into(),
            n if n == GRAPHICS_OVERRIDES.len() => "Desktop quality".into(),
            n => format!("{n} of {} overrides", GRAPHICS_OVERRIDES.len()).into(),
        };

        let launch_value: SharedString = format!("{} GiB memory", s.memory_mb / 1024).into();
        let launch_note = if s.show_debug {
            "stats overlay on"
        } else {
            "stats overlay off"
        };

        let pips: Vec<bool> = GRAPHICS_OVERRIDES
            .iter()
            .map(|o| s.graphics_on(o.id))
            .collect();

        div()
            .flex_none()
            .h(px(104.))
            .flex()
            .border_t_1()
            .border_color(theme::line())
            .bg(theme::surface())
            .child(summary_cell(
                Section::Client,
                build_value,
                build_ready,
                None,
                build_note,
                cx,
            ))
            .child(summary_cell(
                Section::Graphics,
                graphics_value,
                false,
                Some(pips),
                format!("{flags} FFlags active").into(),
                cx,
            ))
            .child(summary_cell(
                Section::Launch,
                launch_value,
                false,
                None,
                launch_note.into(),
                cx,
            ))
    }
}

fn summary_cell(
    section: Section,
    value: SharedString,
    ready: bool,
    pips: Option<Vec<bool>>,
    note: SharedString,
    cx: &mut Context<'_, Manager>,
) -> impl IntoElement + use<> {
    div()
        .id(section.title())
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(5.))
        .px(theme::GRID)
        .when(section != Section::Client, |d| {
            d.border_l_1().border_color(theme::line())
        })
        .cursor_pointer()
        .hover(|st| st.bg(theme::surface_hover()))
        .active(|st| st.bg(theme::well()))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::ink_muted())
                        .child(section.title()),
                )
                .child(chevron_right(theme::line_strong())),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .when(ready, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .size(px(6.))
                            .rounded_full()
                            .bg(theme::gold()),
                    )
                })
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::ink())
                        .when(section == Section::Client, |d| d.font_family(theme::MONO))
                        .child(value),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .when_some(pips, |d, states| {
                    d.child(div().flex().items_center().gap(px(3.)).children(
                        states.into_iter().map(|on| {
                            div().w(px(10.)).h(px(3.)).rounded_full().bg(if on {
                                theme::violet()
                            } else {
                                theme::line_strong()
                            })
                        }),
                    ))
                })
                .child(meta(note).truncate()),
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.open_settings(section, window, cx);
        }))
}
