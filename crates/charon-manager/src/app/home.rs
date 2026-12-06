//! The front page: client build readout, launch console with a prominent Play button,
//! and a three-column configuration summary that jumps directly into Settings.

use std::time::SystemTime;

use charon_webclient::graphics::GRAPHICS_OVERRIDES;
use gpui::{
    ClickEvent, Context, FontWeight, IntoElement, ParentElement as _, SharedString, Styled as _,
    Window, div, prelude::*, px,
};

use super::{Manager, Section, Status, charon_bin_available};
use crate::settings::Channel;
use crate::theme;
use crate::versions;
use crate::widgets::{
    chevron_right, chrome_button, display, drafting_field, kbd, meta, play_glyph, sliders_icon,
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
                    .child(self.hero(window, cx)),
            )
            .child(self.summary_strip(cx))
    }

    fn hero(&self, window: &Window, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        let bin_ready = charon_bin_available();
        let cookie_ready = self.has_cookie();

        let headline = if self.running_clients > 0 {
            "Client running"
        } else if !bin_ready {
            "Build charon to launch"
        } else if self.settings.channel == Channel::Previous {
            "Previous build pinned"
        } else {
            "Ready to launch"
        };

        let subline = if !bin_ready {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(14.))
                .text_color(theme::ink_soft())
                .child("Run")
                .child(kbd("just build"))
                .child("in this workspace so Play can start the native client.")
        } else if !cookie_ready {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(14.))
                .text_color(theme::ink_soft())
                .child("No login cookie found — run")
                .child(kbd("just secret-check"))
                .child("before launching.")
        } else {
            div()
                .text_size(px(14.))
                .text_color(theme::ink_soft())
                .child("Enter a place ID or paste any experience link with Ctrl+V.")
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
            .child(self.launch_console(window, cx))
            .child(self.status_line())
    }

    fn build_badge(&self, cx: &mut Context<'_, Self>) -> impl IntoElement + use<> {
        let build = match self.settings.channel {
            Channel::Latest => self.settings.versions.current.as_ref(),
            Channel::Previous => self.settings.versions.previous.as_ref(),
        };
        let (channel_label, build_label, pill_ready): (&'static str, SharedString, bool) =
            match (self.settings.channel, build) {
                (Channel::Latest, Some(b)) => ("Latest", b.upload.clone().into(), true),
                (Channel::Latest, None) => ("Latest", "downloads on first launch".into(), false),
                (Channel::Previous, Some(b)) => ("Previous", b.upload.clone().into(), true),
                (Channel::Previous, None) => ("Previous", "not cached".into(), false),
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
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .bg(if pill_ready {
                        theme::detent()
                    } else {
                        theme::ink_muted()
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::ink())
                    .child(channel_label),
            )
            .child(div().w(px(1.)).h(px(12.)).bg(theme::line_strong()))
            .child(meta(build_label).text_color(if pill_ready {
                theme::ink_soft()
            } else {
                theme::ink_muted()
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_settings(Section::Client, window, cx);
            }))
    }

    fn launch_console(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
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
                    .id("play")
                    .flex_none()
                    .h(px(48.))
                    .px(px(24.))
                    .rounded(px(10.))
                    .bg(theme::cobalt())
                    .flex()
                    .items_center()
                    .gap_3()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::mix(theme::cobalt(), theme::ink(), 0.14)))
                    .active(|s| s.bg(theme::mix(theme::cobalt(), theme::canvas(), 0.16)))
                    .child(play_glyph(theme::canvas()).size(px(14.)))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::canvas())
                            .child("Play"),
                    )
                    .child(
                        div()
                            .font_family(theme::MONO)
                            .text_size(px(11.))
                            .text_color(theme::canvas().alpha(0.68))
                            .child("Ctrl ⏎"),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.launch(cx))),
            )
    }

    fn status_line(&self) -> impl IntoElement {
        let content = if let Some(err) = &self.place_error {
            Some(meta(err.clone()).text_color(theme::fault()))
        } else {
            match &self.status {
                Some(Status::Info(text)) => Some(meta(text.clone()).text_color(theme::detent())),
                Some(Status::Error(text)) => Some(meta(text.clone()).text_color(theme::fault())),
                None => Some(
                    meta("Ctrl+V pastes any experience link  |  Ctrl+Enter launches")
                        .text_color(theme::ink_muted()),
                ),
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
        let (build_value, build_ready): (SharedString, bool) = match build {
            Some(b) => (b.upload.clone().into(), true),
            None => ("Downloads on launch".into(), false),
        };
        let build_note: SharedString = match (s.channel, build) {
            (Channel::Latest, Some(b)) => {
                format!("latest, seen {}", versions::age(b.seen_at, now)).into()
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
                            .bg(theme::detent()),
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
                                theme::cobalt()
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
