//! Clean, card-free, separated technical inspector views for Graphics, Client build, and Launch.

use std::time::{Instant, SystemTime};

use charon_webclient::graphics::{GRAPHICS_OVERRIDES, GraphicsOverride};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, IntoElement, ParentElement as _,
    SharedString, Styled as _, Window, div, prelude::*, px,
};

use super::{COPIED_TTL, Manager, Section};
use crate::settings::{Backend, Channel, MAX_FPS_CHOICES, MEMORY_CHOICES};
use crate::theme;
use crate::versions::{self, Build};
use crate::widgets::{
    copy_icon, display, icon_monitor_pulse, icon_native_res, icon_quality_bars,
    icon_webgl_triangle, meta, radio, secondary_button, switch,
};

impl Manager {
    pub(super) fn settings_content(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let body: AnyElement = match self.section {
            Section::Graphics => self.graphics_tab(window, cx).into_any_element(),
            Section::Client => self.client_tab(cx).into_any_element(),
            Section::Launch => self.launch_tab(window, cx).into_any_element(),
        };

        div()
            .px(px(32.))
            .py(px(28.))
            .w_full()
            .max_w(px(880.))
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(body)
    }

    // --- Graphics Tab (matches Stitch "Settings: Graphics") ---------------------------------

    fn graphics_tab(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let on_count = GRAPHICS_OVERRIDES
            .iter()
            .filter(|o| self.settings.graphics_on(o.id))
            .count();
        let all_on = on_count == GRAPHICS_OVERRIDES.len();

        let turn_all_btn = div()
            .id("turn-all-on")
            .flex_none()
            .h(px(30.))
            .px(px(14.))
            .rounded(px(8.))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::line())
            .flex()
            .items_center()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme::ink())
            .when(all_on, |d| d.opacity(0.4))
            .when(!all_on, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(theme::surface_high()).border_color(theme::outline()))
                    .active(|s| s.bg(theme::well()))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.turn_all_overrides_on(cx);
                    }))
            })
            .child("Turn all on");

        let header = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(display("Graphics", 36.))
                    .child(turn_all_btn),
            )
            .child(
                div()
                    .max_w(px(560.))
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .text_color(theme::ink_soft())
                    .child(
                        "The web client is tuned for phones. Each override below makes it render \
                         like the desktop app. The frame-rate target is set at the bottom.",
                    ),
            );

        let rows = div()
            .flex()
            .flex_col()
            .border_y_1()
            .border_color(theme::line())
            .children(
                GRAPHICS_OVERRIDES
                    .iter()
                    .enumerate()
                    .map(|(ix, o)| self.override_row(ix, o, window, cx)),
            );

        let cmd_summary: SharedString = if all_on {
            "All overrides on, no extra flags".into()
        } else {
            format!("{on_count} of {} overrides on", GRAPHICS_OVERRIDES.len()).into()
        };

        div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(header)
            .child(rows)
            .child(inspector_row(
                "Max frame rate",
                "The engine's frame-rate target. Default leaves it to the client and the in-game \
                 setting. The web client stops at 240.",
                Some("--max-fps"),
                self.max_fps_picker(cx),
            ))
            .child(self.launch_command_section(cmd_summary, cx))
    }

    fn override_row(
        &self,
        index: usize,
        o: &'static GraphicsOverride,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let on = self.settings.graphics_on(o.id);
        let knob_x = self.knob(o.id, on, window);
        let icon_color = theme::mix(theme::outline(), theme::violet_light(), knob_x);
        let icon: AnyElement = match index {
            0 => icon_monitor_pulse(icon_color).into_any_element(),
            1 => icon_quality_bars(icon_color).into_any_element(),
            2 => icon_native_res(icon_color).into_any_element(),
            _ => icon_webgl_triangle(icon_color).into_any_element(),
        };

        let flag_pills =
            div()
                .pt(px(4.))
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .children(o.flags.iter().map(|(k, v)| {
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(theme::surface())
                        .border_1()
                        .border_color(theme::line())
                        .font_family(theme::MONO)
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(if on {
                            theme::ink_soft()
                        } else {
                            theme::outline()
                        })
                        .when(!on, gpui::Styled::line_through)
                        .child(format!("{k}={v}"))
                }));

        div()
            .id(o.id)
            .when(index > 0, |d| d.border_t_1().border_color(theme::line()))
            .py(px(18.))
            .flex()
            .items_start()
            .justify_between()
            .gap(px(24.))
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap(px(16.))
                    .child(div().mt(px(2.)).child(icon))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .line_height(px(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::ink())
                                    .child(o.label),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(px(20.))
                                    .text_color(theme::ink_soft())
                                    .child(o.description),
                            )
                            .child(flag_pills),
                    ),
            )
            .child(div().mt(px(2.)).child(switch(knob_x)))
            .on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_override(o.id, cx)),
            )
    }

    // --- Client Build Tab -------------------------------------------------------------------

    fn client_tab(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        let versions = &self.settings.versions;
        let now = versions::unix_secs(SystemTime::now());

        let header = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(display("Client build", 36.))
                    .child(
                        secondary_button("refresh-cache")
                            .child("Refresh build cache")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.refresh_cache(cx);
                            })),
                    ),
            )
            .child(
                div()
                    .max_w(px(560.))
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .text_color(theme::ink_soft())
                    .child(
                        "Charon keeps the current build and the one before it. Anything older is \
                         cleaned up automatically.",
                    ),
            );

        let latest = build_choice_row(
            "channel-latest",
            false,
            "Latest",
            "Follows production. Charon moves to each new build when you launch.",
            versions.current.as_ref(),
            now,
            self.settings.channel == Channel::Latest,
        )
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.settings.channel = Channel::Latest;
            this.changed(cx);
        }));

        let previous: AnyElement = match &versions.previous {
            Some(b) => build_choice_row(
                "channel-previous",
                true,
                "Previous",
                "The build you were on before the last update. Switch to it if the new one breaks.",
                Some(b),
                now,
                self.settings.channel == Channel::Previous,
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.settings.channel = Channel::Previous;
                this.changed(cx);
            }))
            .into_any_element(),
            None => div()
                .border_t_1()
                .border_color(theme::line())
                .py(px(24.))
                .child(choice_row_body(
                    false,
                    true,
                    "Previous",
                    "Nothing here yet. After the next update, the build you're on now is kept here so you can switch back.",
                    meta("no previous build").text_color(theme::outline()),
                ))
                .into_any_element(),
        };

        div().flex().flex_col().gap(px(32.)).child(header).child(
            div()
                .flex()
                .flex_col()
                .border_y_1()
                .border_color(theme::line())
                .child(latest)
                .child(previous),
        )
    }

    // --- Launch Tab -------------------------------------------------------------------------

    #[expect(clippy::too_many_lines, reason = "declarative GPUI element tree")]
    fn launch_tab(&self, window: &Window, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        let header = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(display("Launch", 36.))
            .child(
                div()
                    .max_w(px(560.))
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .text_color(theme::ink_soft())
                    .child("How Charon runs the experience. Changes are saved automatically."),
            );

        let place_control = div()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(self.place_field("settings-place", true, window, cx))
            .when_some(self.place_error.clone(), |d, err| {
                d.child(meta(err).text_color(theme::fault()))
            });

        let stats_knob = self.knob("stats-overlay", self.settings.show_debug, window);
        let stats_row = div()
            .id("stats-overlay-row")
            .border_t_1()
            .border_color(theme::line())
            .py(px(24.))
            .cursor_pointer()
            .child(inspector_row(
                "Stats overlay",
                "Frame rate, frame time, and memory drawn over the game.",
                Some("--show-debug"),
                switch(stats_knob),
            ))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.flip("stats-overlay", this.settings.show_debug);
                this.settings.show_debug = !this.settings.show_debug;
                this.changed(cx);
            }));

        let protocol_btn = secondary_button("register-protocol")
            .child(if self.protocol_registered {
                "Re-register"
            } else {
                "Register"
            })
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                Self::register_protocol(cx);
            }));

        let protocol_hint = if self.protocol_registered {
            "Registered for roblox-player: links. Clicking Play on roblox.com launches Charon."
        } else {
            "Register Charon as the roblox-player: handler so Play buttons in your browser open here."
        };

        let data_display = self.data_dir.display().to_string();
        let cache_display = self.cache_dir.display().to_string();
        let logs_dir = crate::paths::logs_dir();
        let logs_display = logs_dir.display().to_string();
        let logs_control = div()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(8.))
            .child(meta(logs_display).text_color(theme::ink_soft()))
            .child(secondary_button("open-logs").child("Open folder").on_click(
                move |_: &ClickEvent, _, _| {
                    let _ = std::fs::create_dir_all(&logs_dir);
                    let _ = std::process::Command::new("xdg-open")
                        .arg(&logs_dir)
                        .spawn();
                },
            ));

        let rows = div()
            .flex()
            .flex_col()
            .border_y_1()
            .border_color(theme::line())
            .child(div().py(px(24.)).child(inspector_row(
                "Experience",
                "Type a place ID, or paste the experience's link with Ctrl+V.",
                None,
                place_control,
            )))
            .child(
                div()
                    .border_t_1()
                    .border_color(theme::line())
                    .py(px(24.))
                    .child(inspector_row(
                        "Memory",
                        "How much linear memory the client may use. Large worlds need 4 GiB.",
                        Some("--memory-mb"),
                        self.memory_picker(cx),
                    )),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(theme::line())
                    .py(px(24.))
                    .child(inspector_row(
                        "Engine",
                        "LLVM runs the client about twice as fast but compiles each new build \
                         for a few minutes and needs LLVM and lld installed (Charon uses \
                         Wasmtime when they're missing). Wasmtime compiles in seconds with less \
                         memory; pick it on machines with 8 GB of RAM or less.",
                        Some("--backend"),
                        self.backend_picker(cx),
                    )),
            )
            .child(stats_row)
            .child(
                div()
                    .border_t_1()
                    .border_color(theme::line())
                    .py(px(24.))
                    .child(inspector_row(
                        "Browser launcher",
                        protocol_hint,
                        Some("x-scheme-handler/roblox-player"),
                        protocol_btn,
                    )),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(theme::line())
                    .py(px(24.))
                    .child(inspector_row(
                        "App data",
                        "XDG data directory holding state.db and per-account secrets.",
                        None,
                        meta(data_display).text_color(theme::ink_soft()),
                    )),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(theme::line())
                    .py(px(24.))
                    .child(inspector_row(
                        "Cache",
                        "XDG cache directory holding downloaded builds, compiled modules, and assets.",
                        Some("--cache"),
                        meta(cache_display).text_color(theme::ink_soft()),
                    )),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(theme::line())
                    .py(px(24.))
                    .child(inspector_row(
                        "Logs",
                        "One log file per game session (the last 10 are kept). latest.log is the \
                         most recent; attach it when you report a bug.",
                        None,
                        logs_control,
                    )),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(32.))
            .child(header)
            .child(rows)
            .child(self.launch_command_section("Exact command run on launch".into(), cx))
    }

    fn max_fps_picker(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_none()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(8.))
            .bg(theme::well())
            .border_1()
            .border_color(theme::line())
            .children(MAX_FPS_CHOICES.iter().map(|&fps| {
                let selected = self.settings.max_fps == fps;
                div()
                    .id(("max-fps", fps.unwrap_or(0)))
                    .h(px(28.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .font_family(theme::MONO)
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.bg(theme::violet())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::on_primary())
                    })
                    .when(!selected, |d| {
                        d.text_color(theme::ink_soft())
                            .hover(|s| s.text_color(theme::ink()).bg(theme::surface()))
                            .active(|s| s.bg(theme::canvas()))
                    })
                    .child(fps.map_or_else(|| "Default".to_owned(), |n| n.to_string()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.settings.max_fps = fps;
                        this.changed(cx);
                    }))
            }))
    }

    fn backend_picker(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_none()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(8.))
            .bg(theme::well())
            .border_1()
            .border_color(theme::line())
            .children(
                [(Backend::Llvm, "LLVM"), (Backend::Wasmtime, "Wasmtime")].map(|(b, label)| {
                    let selected = self.settings.backend == b;
                    div()
                        .id(("backend", b as usize))
                        .h(px(28.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .font_family(theme::MONO)
                        .text_size(px(12.))
                        .cursor_pointer()
                        .when(selected, |d| {
                            d.bg(theme::violet())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::on_primary())
                        })
                        .when(!selected, |d| {
                            d.text_color(theme::ink_soft())
                                .hover(|s| s.text_color(theme::ink()).bg(theme::surface()))
                                .active(|s| s.bg(theme::canvas()))
                        })
                        .child(label)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.settings.backend = b;
                            this.changed(cx);
                            this.recheck_readiness(cx);
                        }))
                }),
            )
    }

    fn memory_picker(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_none()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(8.))
            .bg(theme::well())
            .border_1()
            .border_color(theme::line())
            .children(MEMORY_CHOICES.iter().map(|&mb| {
                let selected = self.settings.memory_mb == mb;
                div()
                    .id(("memory", mb))
                    .h(px(28.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .font_family(theme::MONO)
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.bg(theme::violet())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::on_primary())
                    })
                    .when(!selected, |d| {
                        d.text_color(theme::ink_soft())
                            .hover(|s| s.text_color(theme::ink()).bg(theme::surface()))
                            .active(|s| s.bg(theme::canvas()))
                    })
                    .child(format!("{} GiB", mb / 1024))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.settings.memory_mb = mb;
                        this.changed(cx);
                    }))
            }))
    }

    /// Launch command block matching Stitch's `Launch command` section.
    fn launch_command_section(
        &self,
        summary: SharedString,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let copied = self
            .copied_at
            .is_some_and(|t: Instant| t.elapsed() < COPIED_TTL);

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::ink())
                            .child("Launch command"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme::ink_soft())
                            .child(summary),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(16.))
                    .p(px(16.))
                    .rounded(px(12.))
                    .bg(theme::well())
                    .border_1()
                    .border_color(theme::line())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(theme::MONO)
                            .text_size(px(12.))
                            .line_height(px(22.))
                            .text_color(theme::ink_soft())
                            .child(self.formatted_command_lines()),
                    )
                    .child(
                        div()
                            .id("copy-cmd")
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if copied {
                                theme::gold()
                            } else {
                                theme::ink_soft()
                            })
                            .hover(|s| s.bg(theme::surface()).text_color(theme::ink()))
                            .child(copy_icon(if copied {
                                theme::gold()
                            } else {
                                theme::ink_soft()
                            }))
                            .child(if copied { "Copied" } else { "Copy" })
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.copy_command(cx);
                            })),
                    ),
            )
    }

    /// Multiline display version of the launch command (matching Stitch's `\` wrapped preview).
    fn formatted_command_lines(&self) -> SharedString {
        let args = self
            .settings
            .run_args(&self.cache_dir, self.active_account_id().is_some());
        let mut lines: Vec<String> = Vec::new();
        let mut head = String::from("charon-player");
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if a == "--no-desktop-graphics" || a == "--show-debug" || a == "--cookie-stdin" {
                lines.push(format!("  {a}"));
                i += 1;
            } else if a == "--fflag" || a == "--client-version" || a == "--cache" {
                if let Some(val) = args.get(i + 1) {
                    lines.push(format!("  {a} {val}"));
                    i += 2;
                } else {
                    lines.push(format!("  {a}"));
                    i += 1;
                }
            } else {
                head.push(' ');
                head.push_str(a);
                i += 1;
            }
        }
        let mut all = Vec::with_capacity(lines.len() + 1);
        all.push(head);
        all.extend(lines);
        all.join(" \\\n").into()
    }
}

fn inspector_row(
    title: &'static str,
    description: &'static str,
    flag_pill: Option<&'static str>,
    control: impl IntoElement,
) -> Div {
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(24.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(15.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::ink())
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .text_color(theme::ink_soft())
                        .child(description),
                )
                .when_some(flag_pill, |d, pill| {
                    d.child(
                        div().pt(px(4.)).flex().child(
                            div()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .bg(theme::surface())
                                .border_1()
                                .border_color(theme::line())
                                .font_family(theme::MONO)
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(theme::ink_soft())
                                .child(pill),
                        ),
                    )
                }),
        )
        .child(div().mt(px(2.)).child(control))
}

fn build_choice_row(
    id: &'static str,
    divider: bool,
    title: &'static str,
    hint: &'static str,
    build: Option<&Build>,
    now: u64,
    selected: bool,
) -> gpui::Stateful<Div> {
    let detail = build.map_or_else(
        || meta("not downloaded yet").text_color(theme::outline()),
        |b| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().size(px(6.)).rounded_full().bg(theme::gold()))
                .child(meta(b.upload.clone()).text_color(theme::ink()))
                .child(meta(format!(
                    "first seen {}",
                    versions::age(b.seen_at, now)
                )))
        },
    );
    div()
        .id(id)
        .when(divider, |d| d.border_t_1().border_color(theme::line()))
        .py(px(24.))
        .cursor_pointer()
        .child(choice_row_body(selected, false, title, hint, detail))
}

fn choice_row_body(
    selected: bool,
    disabled: bool,
    title: &'static str,
    hint: &'static str,
    detail: Div,
) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(16.))
        .child(radio(selected, disabled))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(15.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if disabled {
                            theme::outline()
                        } else {
                            theme::ink()
                        })
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .text_color(if disabled {
                            theme::outline()
                        } else {
                            theme::ink_soft()
                        })
                        .child(hint),
                )
                .child(div().pt(px(4.)).child(detail)),
        )
}
