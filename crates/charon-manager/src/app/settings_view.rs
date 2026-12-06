//! The settings menu: graphics overrides, client build, launch options.

use std::time::{Instant, SystemTime};

use charon_webclient::graphics::{GRAPHICS_OVERRIDES, GraphicsOverride};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, IntoElement, ParentElement as _, ScrollEvent,
    SharedString, Styled as _, Window, div, prelude::*, px,
};

use super::{COPIED_TTL, Manager, Section};
use crate::settings::{Channel, MEMORY_CHOICES};
use crate::theme;
use crate::versions::{self, Build};
use crate::widgets::{
    chrome_button, display, kbd, meta, radio, scrollbar, setting_row, switch, text_link,
};

impl Manager {
    pub(super) fn settings_view(
        &self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let done = chrome_button("close-settings")
            .child("Done")
            .child(kbd("Esc"))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.close_settings(window, cx);
            }));
        let sections: [AnyElement; 3] = [
            self.graphics_section(window, cx).into_any_element(),
            self.client_section(cx).into_any_element(),
            self.launch_section(window, cx).into_any_element(),
        ];
        let bar = self.settings_scroll.scrollbar_metrics();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(Self::top_bar(Some("Settings"), done))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.section_index(cx))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                div()
                                    .id("settings-scroll")
                                    .track_scroll(self.settings_scroll.handle())
                                    .on_scroll(cx.listener(
                                        |this, event: &ScrollEvent, window, cx| {
                                            this.settings_scroll
                                                .wheel(event.delta, window.line_height());
                                            cx.stop_propagation();
                                            cx.notify();
                                        },
                                    ))
                                    .size_full()
                                    .overflow_y_scroll()
                                    .px(px(44.))
                                    .children(sections),
                            )
                            .when_some(bar, |d, (top, height)| d.child(scrollbar(top, height))),
                    ),
            )
    }

    fn section_index(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        let on_count = GRAPHICS_OVERRIDES
            .iter()
            .filter(|o| self.settings.graphics_on(o.id))
            .count();
        let summary = |section: Section| -> SharedString {
            match section {
                Section::Graphics => {
                    format!("{on_count}/{} active", GRAPHICS_OVERRIDES.len()).into()
                }
                Section::Client => match self.settings.channel {
                    Channel::Latest => "Latest".into(),
                    Channel::Previous => "Previous".into(),
                },
                Section::Launch => format!("{} GiB", self.settings.memory_mb / 1024).into(),
            }
        };

        let workdir_label = self
            .settings
            .workdir
            .file_name()
            .and_then(|n| n.to_str())
            .map_or_else(
                || self.settings.workdir.display().to_string(),
                ToOwned::to_owned,
            );

        let nav = div().flex().flex_col().gap_1().children(
            Section::ALL
                .into_iter()
                .map(|section| self.section_index_item(section, summary(section), cx)),
        );

        div()
            .flex_none()
            .w(px(220.))
            .py_6()
            .px_3()
            .border_r_1()
            .border_color(theme::line())
            .bg(theme::well())
            .flex()
            .flex_col()
            .justify_between()
            .child(nav)
            .child(
                div()
                    .px_3()
                    .pt_4()
                    .border_t_1()
                    .border_color(theme::line())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(meta(format!("workdir: {workdir_label}")).truncate())
                    .child(div().flex().child(
                        text_link("refresh-cache", "Refresh build cache").on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.refresh_cache(cx)),
                        ),
                    )),
            )
    }

    fn section_index_item(
        &self,
        section: Section,
        summary: SharedString,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let current = section == self.section;
        div()
            .id(("section", section.index()))
            .px_3()
            .py_2()
            .rounded(px(8.))
            .flex()
            .items_center()
            .gap_3()
            .cursor_pointer()
            .when(current, |d| d.bg(theme::surface()).text_color(theme::ink()))
            .when(!current, |d| {
                d.text_color(theme::ink_soft())
                    .hover(|s| s.bg(theme::surface()).text_color(theme::ink()))
                    .active(|s| s.bg(theme::canvas()))
            })
            .child(
                // Selection mark in the mechanism accent.
                div()
                    .w(px(2.))
                    .h(px(20.))
                    .rounded_full()
                    .when(current, |d| d.bg(theme::cobalt())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .when(current, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(section.title()),
                    )
                    .child(meta(summary)),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.open_settings(section, window, cx);
            }))
    }

    fn graphics_section(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let rows: Vec<_> = GRAPHICS_OVERRIDES
            .iter()
            .enumerate()
            .map(|(ix, o)| self.override_row(ix > 0, o, window, cx))
            .collect();
        let any_off = !self.settings.graphics_off.is_empty();
        section(
            Section::Graphics,
            "The web client ships tuned for phones. Each override makes it render more like the desktop app. Frame-rate caps are never changed.",
        )
        .child(group_box().children(rows))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pt_3()
                .px_1()
                .child(meta("All overrides are on by default."))
                .when(any_off, |d| {
                    d.child(text_link("restore", "Turn all on").on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| this.turn_all_overrides_on(cx),
                    )))
                }),
        )
    }

    fn override_row(
        &self,
        divider: bool,
        o: &'static GraphicsOverride,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let on = self.settings.graphics_on(o.id);
        let flags = o
            .flags
            .iter()
            .map(|(k, v)| SharedString::from(format!("{k} = {v}")));
        div()
            .id(o.id)
            .when(divider, |d| d.border_t_1().border_color(theme::line()))
            .cursor_pointer()
            .hover(|s| s.bg(theme::surface_hover()))
            .active(|s| s.bg(theme::well()))
            .child(setting_row(
                o.label,
                o.description,
                flags,
                switch(self.knob(o.id, on, window)),
            ))
            .on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_override(o.id, cx)),
            )
    }

    fn client_section(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        let versions = &self.settings.versions;
        let now = versions::unix_secs(SystemTime::now());
        let latest = build_choice(
            "latest",
            false,
            "Latest",
            "Follows production. charon moves to each new build when you launch.",
            versions.current.as_ref(),
            now,
            self.settings.channel == Channel::Latest,
        )
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.settings.channel = Channel::Latest;
            this.changed(cx);
        }));
        let previous = match &versions.previous {
            Some(b) => build_choice(
                "previous",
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
                .child(choice_body(
                    false,
                    true,
                    "Previous",
                    "Nothing here yet. After the next update, the build you're on now is kept here so you can switch back.",
                    meta("no previous build"),
                ))
                .into_any_element(),
        };
        section(
            Section::Client,
            "charon keeps the current build and the one before it. Anything older is deleted.",
        )
        .child(group_box().child(latest).child(previous))
    }

    fn launch_section(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let place_control = div()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(self.place_field("settings-place", true, window, cx))
            .when_some(self.place_error.clone(), |d, err| {
                d.child(meta(err).text_color(theme::fault()))
            });

        let stats_row = div()
            .id("stats-overlay-row")
            .border_t_1()
            .border_color(theme::line())
            .cursor_pointer()
            .hover(|s| s.bg(theme::surface_hover()))
            .active(|s| s.bg(theme::well()))
            .child(setting_row(
                "Stats overlay",
                "Frame rate, frame time and memory drawn over the game.",
                [SharedString::from("--show-debug")],
                switch(self.knob("stats-overlay", self.settings.show_debug, window)),
            ))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.flip("stats-overlay", this.settings.show_debug);
                this.settings.show_debug = !this.settings.show_debug;
                this.changed(cx);
            }));

        section(
            Section::Launch,
            "How charon runs the experience. Changes are saved as you make them.",
        )
        .child(
            group_box()
                .child(setting_row(
                    "Experience",
                    "Type a place ID, or paste the experience's link with Ctrl+V.",
                    [],
                    place_control,
                ))
                .child(
                    div()
                        .border_t_1()
                        .border_color(theme::line())
                        .child(setting_row(
                            "Memory",
                            "How much memory the client may use. Large worlds need 4 GiB.",
                            [SharedString::from("--memory-mb")],
                            self.memory_picker(cx),
                        )),
                )
                .child(stats_row),
        )
        .child(self.command_block(cx))
    }

    fn memory_picker(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_none()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(9.))
            .bg(theme::well())
            .border_1()
            .border_color(theme::line())
            .children(MEMORY_CHOICES.iter().map(|&mb| {
                let selected = self.settings.memory_mb == mb;
                div()
                    .id(("memory", mb))
                    .h(px(26.))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .font_family(theme::MONO)
                    .text_xs()
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.bg(theme::cobalt())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::canvas())
                    })
                    .when(!selected, |d| {
                        d.text_color(theme::ink_muted())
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

    /// The exact command Play runs, with a copy control.
    fn command_block(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        let copied = self
            .copied_at
            .is_some_and(|t: Instant| t.elapsed() < COPIED_TTL);
        div()
            .mt_5()
            .p_5()
            .rounded(px(12.))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::line())
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_6()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().font_weight(FontWeight::MEDIUM).child("Command"))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(theme::ink_soft())
                                    .child("What Play runs, ready for a terminal or script."),
                            ),
                    )
                    .child(
                        chrome_button("copy")
                            .when(copied, |d| {
                                d.border_color(theme::detent().alpha(0.6))
                                    .text_color(theme::detent())
                            })
                            .child(if copied { "Copied" } else { "Copy" })
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.copy_command(cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .p_4()
                    .rounded(px(8.))
                    .bg(theme::well())
                    .border_1()
                    .border_color(theme::line())
                    .font_family(theme::MONO)
                    .text_xs()
                    .line_height(px(19.))
                    .text_color(theme::ink_soft())
                    .child(self.command_line()),
            )
    }
}

/// Grouped surface container for settings rows.
fn group_box() -> Div {
    div()
        .rounded(px(12.))
        .bg(theme::surface())
        .border_1()
        .border_color(theme::line())
        .overflow_hidden()
        .flex()
        .flex_col()
}

/// A settings section: serif title, one plain sentence, then grouped rows.
fn section(which: Section, lede: &'static str) -> Div {
    div()
        .max_w(px(680.))
        .pt(px(28.))
        .pb(px(32.))
        .flex()
        .flex_col()
        .child(display(which.title(), 28.))
        .child(
            div()
                .pt_2()
                .pb_4()
                .max_w(px(560.))
                .text_size(px(13.5))
                .text_color(theme::ink_soft())
                .line_height(px(20.))
                .child(lede),
        )
}

/// One build to choose from.
fn build_choice(
    id: &'static str,
    divider: bool,
    title: &'static str,
    hint: &'static str,
    build: Option<&Build>,
    now: u64,
    selected: bool,
) -> gpui::Stateful<Div> {
    let detail = build.map_or_else(
        || meta("not downloaded yet"),
        |b| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().size(px(6.)).rounded_full().bg(theme::detent()))
                .child(meta(b.upload.clone()).text_color(theme::ink_soft()))
                .child(meta(format!(
                    "first seen {}",
                    versions::age(b.seen_at, now)
                )))
        },
    );
    div()
        .id(id)
        .when(divider, |d| d.border_t_1().border_color(theme::line()))
        .cursor_pointer()
        .when(!selected, |d| {
            d.hover(|s| s.bg(theme::surface_hover()))
                .active(|s| s.bg(theme::well()))
        })
        .child(choice_body(selected, false, title, hint, detail))
}

fn choice_body(
    selected: bool,
    disabled: bool,
    title: &'static str,
    hint: &'static str,
    detail: Div,
) -> Div {
    div()
        .flex()
        .gap_4()
        .px_5()
        .py_4()
        .child(radio(selected, disabled))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if disabled {
                            theme::ink_muted()
                        } else {
                            theme::ink()
                        })
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(if disabled {
                            theme::ink_muted().alpha(0.75)
                        } else {
                            theme::ink_soft()
                        })
                        .child(hint),
                )
                .child(div().pt(px(4.)).child(detail)),
        )
}
