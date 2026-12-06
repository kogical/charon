//! Persistent left navigation rail (`252px`) and bottom Roblox account switcher popover.

use std::time::Duration;

use charon_webclient::graphics::GRAPHICS_OVERRIDES;
use gpui::{
    ClickEvent, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent, ParentElement as _,
    SharedString, Styled as _, Window, div, prelude::*, px,
};

use super::{Manager, Section, View};
use crate::readiness::{AuthStatus, LaunchAction};
use crate::settings::Channel;
use crate::theme;
use crate::widgets::{
    check_icon, enter_progress, nav_client_icon, nav_graphics_icon, nav_install_icon,
    nav_launch_icon, plus_icon, unfold_more_icon,
};

/// Fixed row height + gap for the sliding active indicator calculation.
const NAV_ROW_H: f32 = 38.;
const NAV_ROW_GAP: f32 = 4.;
const POPOVER_ENTER_TIME: Duration = Duration::from_millis(160);

impl Manager {
    #[expect(clippy::too_many_lines, reason = "declarative GPUI element tree")]
    pub(super) fn sidebar(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let active_idx = self.active_nav_index();
        let indicator_idx = self.nav_indicator_pos(window);
        let indicator_top = indicator_idx * (NAV_ROW_H + NAV_ROW_GAP) + 8.;

        // Right-aligned live status badges for each of the 4 nav items.
        let (install_badge, install_badge_color) = if let Some(pipe) = &self.active_pipeline {
            let step_num = pipe.step_index + 1;
            let step_total = pipe.steps.len().max(1);
            (
                SharedString::from(format!("{step_num}/{step_total}")),
                theme::gold(),
            )
        } else {
            match self.readiness.action() {
                LaunchAction::Install { .. }
                | LaunchAction::Update { .. }
                | LaunchAction::MissingTools { .. } => (SharedString::from("Setup"), theme::gold()),
                LaunchAction::SignIn { .. } => (SharedString::from("Sign in"), theme::gold()),
                LaunchAction::Play => (
                    SharedString::from("Ready"),
                    if active_idx == 0 {
                        theme::violet_light()
                    } else {
                        theme::ink_soft()
                    },
                ),
            }
        };

        let client_badge = match self.settings.channel {
            Channel::Latest => "Latest",
            Channel::Previous => "Previous",
        };

        let on_count = GRAPHICS_OVERRIDES
            .iter()
            .filter(|o| self.settings.graphics_on(o.id))
            .count();
        let graphics_badge: SharedString =
            format!("{on_count}/{}", GRAPHICS_OVERRIDES.len()).into();
        let graphics_badge_color = if active_idx == 2 {
            theme::violet_light()
        } else {
            theme::ink_soft()
        };

        let launch_badge: SharedString = format!("{} GiB", self.settings.memory_mb / 1024).into();

        let nav_list = div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(NAV_ROW_GAP))
            .child(nav_row(
                "nav-install",
                active_idx == 0,
                nav_install_icon(active_idx == 0),
                "Install & Launch",
                install_badge,
                install_badge_color,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.navigate_to(View::Home, this.section, window, cx);
                }),
            ))
            .child(nav_row(
                "nav-client",
                active_idx == 1,
                nav_client_icon(active_idx == 1),
                "Client build",
                client_badge.into(),
                if active_idx == 1 {
                    theme::violet_light()
                } else {
                    theme::ink_soft()
                },
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.navigate_to(View::Settings, Section::Client, window, cx);
                }),
            ))
            .child(nav_row(
                "nav-graphics",
                active_idx == 2,
                nav_graphics_icon(active_idx == 2),
                "Graphics",
                graphics_badge,
                graphics_badge_color,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.navigate_to(View::Settings, Section::Graphics, window, cx);
                }),
            ))
            .child(nav_row(
                "nav-launch",
                active_idx == 3,
                nav_launch_icon(active_idx == 3),
                "Launch",
                launch_badge,
                if active_idx == 3 {
                    theme::violet_light()
                } else {
                    theme::ink_soft()
                },
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.navigate_to(View::Settings, Section::Launch, window, cx);
                }),
            ))
            // Smoothly gliding 2px vertical accent bar on the active item.
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(indicator_top))
                    .w(px(2.5))
                    .h(px(NAV_ROW_H - 16.))
                    .rounded_full()
                    .bg(theme::violet_light()),
            );

        div()
            .flex_none()
            .w(px(252.))
            .bg(theme::surface_low())
            .border_r_1()
            .border_color(theme::line())
            .flex()
            .flex_col()
            .justify_between()
            .child(div().p(px(16.)).child(nav_list))
            .child(self.account_switcher(window, cx))
    }

    /// Bottom Roblox account switcher + floating popover menu (matching Stitch `account-switcher`).
    #[expect(clippy::too_many_lines, reason = "declarative GPUI element tree")]
    fn account_switcher(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let signing_in = self.login_cancel.is_some();
        let (initial, name, handle, avatar_fill, avatar_ink): (
            SharedString,
            SharedString,
            SharedString,
            gpui::Rgba,
            gpui::Rgba,
        ) = match &self.readiness.auth {
            AuthStatus::SignedIn(user) => {
                let first = user
                    .display_name
                    .chars()
                    .next()
                    .or_else(|| user.name.chars().next())
                    .unwrap_or('R')
                    .to_ascii_uppercase()
                    .to_string();
                (
                    first.into(),
                    user.display_name.clone().into(),
                    format!("@{}", user.name).into(),
                    theme::violet(),
                    theme::on_primary(),
                )
            }
            AuthStatus::Checking => (
                "…".into(),
                "Checking session".into(),
                "verifying cookie".into(),
                theme::surface_highest(),
                theme::gold(),
            ),
            AuthStatus::Invalid => (
                "!".into(),
                "Session expired".into(),
                "sign in again".into(),
                theme::fault().alpha(0.22),
                theme::fault(),
            ),
            AuthStatus::NetworkError(_) => (
                "!".into(),
                "Offline".into(),
                "couldn't verify".into(),
                theme::surface_highest(),
                theme::gold(),
            ),
            AuthStatus::Missing => (
                "+".into(),
                if signing_in {
                    "Signing in…".into()
                } else {
                    "Sign in".into()
                },
                if signing_in {
                    "waiting for browser".into()
                } else {
                    "Roblox account".into()
                },
                theme::surface_highest(),
                theme::ink_soft(),
            ),
        };

        let popover = if self.account_menu_open {
            let p = enter_progress(self.account_menu_opened_at, POPOVER_ENTER_TIME, window);
            let slide_y = (1.0 - p) * 6.0;
            let active_id = self.active_account_id();
            let account_rows: Vec<_> = self
                .accounts
                .iter()
                .map(|acct| {
                    let uid = acct.user.id;
                    let is_active = active_id == Some(uid);
                    let init = acct
                        .user
                        .display_name
                        .chars()
                        .next()
                        .or_else(|| acct.user.name.chars().next())
                        .unwrap_or('R')
                        .to_ascii_uppercase()
                        .to_string();
                    let display_name = acct.user.display_name.clone();
                    let handle = format!("@{}", acct.user.name);
                    div()
                        .id(("popover-account", uid))
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .when(is_active, |d| d.bg(theme::surface_high()))
                        .when(!is_active, |d| {
                            d.cursor_pointer().hover(|s| s.bg(theme::surface_high()))
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .min_w_0()
                                .child(
                                    div()
                                        .size(px(24.))
                                        .flex_none()
                                        .rounded(px(4.))
                                        .bg(if is_active {
                                            theme::violet()
                                        } else {
                                            theme::surface_highest()
                                        })
                                        .text_color(if is_active {
                                            theme::on_primary()
                                        } else {
                                            theme::ink()
                                        })
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(init),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::ink())
                                                .child(display_name),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .font_family(theme::MONO)
                                                .text_size(px(11.))
                                                .text_color(theme::ink_soft())
                                                .child(handle),
                                        ),
                                ),
                        )
                        .when(is_active, |d| d.child(check_icon(theme::violet_light())))
                        .when(!is_active, |d| {
                            d.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.account_menu_open = false;
                                this.switch_account(uid, cx);
                            }))
                        })
                })
                .collect();
            let has_accounts = !account_rows.is_empty();
            let sign_out_label: SharedString = match self.active_account() {
                Some(acct) => format!("Sign out @{}", acct.user.name).into(),
                None => "Sign out".into(),
            };
            Some(
                div()
                    .id("account-popover")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .absolute()
                    .bottom(px(66. - slide_y))
                    .left(px(8.))
                    .right(px(8.))
                    .opacity(p)
                    .p(px(4.))
                    .rounded(px(12.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::line())
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(account_rows)
                    .when(has_accounts, |d| {
                        d.child(div().my(px(2.)).h(px(1.)).bg(theme::line()))
                    })
                    .when(!signing_in, |d| {
                        d.child(
                            div()
                                .id("popover-quick-login")
                                .px(px(8.))
                                .py(px(6.))
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::ink())
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::surface_high()))
                                .child(plus_icon(theme::violet_light()))
                                .child(if has_accounts {
                                    "Add account (Quick login)"
                                } else {
                                    "Quick login"
                                })
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.account_menu_open = false;
                                    this.start_quick_login(cx);
                                })),
                        )
                        .child(
                            div()
                                .id("popover-sign-in")
                                .px(px(8.))
                                .py(px(6.))
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::ink_soft())
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::surface_high()).text_color(theme::ink()))
                                .child(plus_icon(theme::ink_soft()))
                                .child(
                                    div()
                                        .flex()
                                        .items_baseline()
                                        .gap(px(6.))
                                        .child("Browser login")
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(theme::fault())
                                                .child("(experimental)"),
                                        ),
                                )
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.account_menu_open = false;
                                    this.start_browser_login(cx);
                                })),
                        )
                    })
                    .when(signing_in, |d| {
                        d.child(
                            div()
                                .id("popover-cancel-login")
                                .px(px(8.))
                                .py(px(6.))
                                .rounded(px(8.))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::gold())
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::surface_high()))
                                .child("Cancel browser sign-in")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.account_menu_open = false;
                                    this.cancel_login(cx);
                                })),
                        )
                    })
                    .when(
                        active_id.is_some()
                            || matches!(
                                self.readiness.auth,
                                AuthStatus::SignedIn(_)
                                    | AuthStatus::Invalid
                                    | AuthStatus::NetworkError(_)
                            ),
                        |d| {
                            d.child(
                                div()
                                    .id("popover-recheck")
                                    .px(px(8.))
                                    .py(px(6.))
                                    .rounded(px(8.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::ink_soft())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme::surface_high()).text_color(theme::ink()))
                                    .child("Re-verify session")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.account_menu_open = false;
                                        this.check_auth(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("popover-sign-out")
                                    .px(px(8.))
                                    .py(px(6.))
                                    .rounded(px(8.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::fault())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme::surface_high()))
                                    .child(sign_out_label)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.account_menu_open = false;
                                        this.sign_out(cx);
                                    })),
                            )
                        },
                    ),
            )
        } else {
            None
        };

        div()
            .relative()
            .border_t_1()
            .border_color(theme::line())
            .children(popover)
            .child(
                div()
                    .id("account-trigger")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .w_full()
                    .px(px(16.))
                    .py(px(14.))
                    .bg(theme::well())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::surface()))
                    .active(|s| s.bg(theme::surface_high()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(28.))
                                    .flex_none()
                                    .rounded(px(4.))
                                    .bg(avatar_fill)
                                    .text_color(avatar_ink)
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(initial),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::ink())
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(theme::MONO)
                                            .text_size(px(11.))
                                            .text_color(theme::ink_soft())
                                            .child(handle),
                                    ),
                            ),
                    )
                    .child(unfold_more_icon(theme::ink_soft()))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_account_menu(cx);
                    })),
            )
    }
}

fn nav_row(
    id: &'static str,
    active: bool,
    icon: impl IntoElement,
    label: &'static str,
    badge: SharedString,
    badge_color: gpui::Rgba,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(NAV_ROW_H))
        .px(px(10.))
        .rounded(px(8.))
        .border_1()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .cursor_pointer()
        .when(active, |d| {
            d.bg(theme::surface_high())
                .border_color(theme::line())
                .text_color(theme::ink())
        })
        .when(!active, |d| {
            d.border_color(theme::surface_low())
                .text_color(theme::ink_soft())
                .hover(|s| s.bg(theme::surface()).text_color(theme::ink()))
                .active(|s| s.bg(theme::well()))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .child(icon)
                .child(
                    div()
                        .truncate()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(13.))
                .text_color(badge_color)
                .child(badge),
        )
        .on_click(on_click)
}
