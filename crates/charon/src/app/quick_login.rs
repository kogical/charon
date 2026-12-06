//! Roblox Quick Login ("Log in with Another Device") modal overlay with official QR code,
//! 6-character code, step-by-step instructions, and live polling status.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use gpui::{
    ClickEvent, Context, FontWeight, Image, ImageSource, IntoElement, MouseButton, MouseDownEvent,
    ObjectFit, ParentElement as _, SharedString, Styled as _, Window, div, img, prelude::*, px,
    rgb,
};

use super::Manager;
use crate::auth::{QUICK_LOGIN_CONFIRM_URL, SecretString};
use crate::theme;
use crate::widgets::{copy_icon, display, enter_progress, kbd, meta, secondary_button};

const MODAL_ENTER_TIME: Duration = Duration::from_millis(200);
const CODE_COPIED_TTL: Duration = Duration::from_millis(1500);

/// Live state of the Quick Login modal.
#[derive(Debug)]
pub(super) struct QuickLoginModal {
    pub(super) opened_at: Instant,
    pub(super) state: QuickLoginUiState,
    pub(super) code_copied_at: Option<Instant>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) active_code: Option<(String, SecretString)>,
}

#[derive(Debug, Clone)]
pub(super) enum QuickLoginUiState {
    Loading,
    Ready {
        code: String,
        qr_image: Option<Arc<Image>>,
        linked_account: Option<String>,
        redeeming: bool,
    },
    Expired,
    Error(SharedString),
}

/// Formats a 6-character code as `ABC DEF` for easy reading.
fn format_code_spaced(code: &str) -> String {
    if code.len() == 6 {
        format!("{} {}", &code[..3], &code[3..])
    } else {
        code.to_owned()
    }
}

impl Manager {
    #[expect(clippy::too_many_lines, reason = "declarative GPUI modal tree")]
    pub(super) fn quick_login_modal(
        modal: &QuickLoginModal,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let p = enter_progress(modal.opened_at, MODAL_ENTER_TIME, window);
        let slide_y = (1.0 - p) * 10.0;
        let code_copied = modal
            .code_copied_at
            .is_some_and(|t| t.elapsed() < CODE_COPIED_TTL);

        let body = match &modal.state {
            QuickLoginUiState::Loading => div()
                .py(px(40.))
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(theme::ink_soft())
                        .child("Requesting Quick Login code from Roblox…"),
                )
                .into_any_element(),
            QuickLoginUiState::Error(err) => div()
                .py(px(24.))
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .p(px(14.))
                        .rounded(px(10.))
                        .bg(theme::well())
                        .border_1()
                        .border_color(theme::fault().alpha(0.5))
                        .font_family(theme::MONO)
                        .text_size(px(12.))
                        .text_color(theme::fault())
                        .child(err.clone()),
                )
                .child(
                    div().flex().gap_2().child(
                        secondary_button("ql-retry")
                            .child("Try again")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.start_quick_login(cx);
                            })),
                    ),
                )
                .into_any_element(),
            QuickLoginUiState::Expired => div()
                .py(px(24.))
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(theme::ink_soft())
                        .child("That Quick Login code expired or was cancelled."),
                )
                .child(
                    div().flex().gap_2().child(
                        div()
                            .id("ql-new-code-expired")
                            .h(px(36.))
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
                            .child("Generate new code")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.start_quick_login(cx);
                            })),
                    ),
                )
                .into_any_element(),
            QuickLoginUiState::Ready {
                code,
                qr_image,
                linked_account,
                redeeming,
            } => {
                let qr_box = div()
                    .flex_none()
                    .size(px(184.))
                    .p(px(10.))
                    .rounded(px(12.))
                    .bg(rgb(0x00ff_ffff))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if let Some(image) = qr_image.clone() {
                        img(ImageSource::Image(image))
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else {
                        div()
                            .text_size(px(12.))
                            .text_color(theme::on_primary())
                            .child("QR unavailable")
                            .into_any_element()
                    });

                let (status_text, status_color): (SharedString, gpui::Rgba) = if *redeeming {
                    ("Approved — signing you in…".into(), theme::violet_light())
                } else if let Some(acct) = linked_account {
                    (
                        format!("Linked to @{acct} — confirm login on your other device").into(),
                        theme::violet_light(),
                    )
                } else {
                    ("Waiting for QR scan or code entry…".into(), theme::gold())
                };

                let code_for_copy = code.clone();
                let code_box = div()
                    .id("ql-copy-code")
                    .px(px(16.))
                    .py(px(12.))
                    .rounded(px(10.))
                    .bg(theme::well())
                    .border_1()
                    .border_color(if code_copied {
                        theme::gold().alpha(0.6)
                    } else {
                        theme::line()
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .cursor_pointer()
                    .hover(|s| s.border_color(theme::outline()))
                    .child(
                        div()
                            .font_family(theme::MONO)
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(26.))
                            .line_height(px(32.))
                            .text_color(theme::ink())
                            .child(format_code_spaced(code)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if code_copied {
                                theme::gold()
                            } else {
                                theme::ink_soft()
                            })
                            .child(copy_icon(if code_copied {
                                theme::gold()
                            } else {
                                theme::ink_soft()
                            }))
                            .child(if code_copied { "Copied" } else { "Copy" }),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.copy_quick_login_code(code_for_copy.clone(), cx);
                    }));

                let instructions = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(step_line(
                        "1",
                        "Open Roblox on your phone or regular browser where you're already signed in.",
                    ))
                    .child(step_line(
                        "2",
                        "Scan the QR code, or open Quick Login in the Roblox app (More → Quick Login) or at roblox.com/crossdevicelogin/ConfirmCode.",
                    ))
                    .child(step_line(
                        "3",
                        "Enter the 6-character code above and tap Confirm Login.",
                    ));

                div()
                    .flex()
                    .items_start()
                    .gap(px(24.))
                    .child(qr_box)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(code_box)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .size(px(7.))
                                            .flex_none()
                                            .rounded_full()
                                            .bg(status_color),
                                    )
                                    .child(meta(status_text).text_color(status_color)),
                            )
                            .child(instructions),
                    )
                    .into_any_element()
            }
        };

        let footer =
            div()
                .pt(px(16.))
                .border_t_1()
                .border_color(theme::line())
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    secondary_button("ql-open-web")
                        .child("Open ConfirmCode in browser")
                        .on_click(cx.listener(|_, _: &ClickEvent, _, _| {
                            let _ = std::process::Command::new("xdg-open")
                                .arg(QUICK_LOGIN_CONFIRM_URL)
                                .spawn();
                        })),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(secondary_button("ql-refresh").child("New code").on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.start_quick_login(cx);
                            }),
                        ))
                        .child(
                            secondary_button("ql-cancel")
                                .child("Close")
                                .child(kbd("Esc"))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.close_quick_login(cx);
                                })),
                        ),
                );

        div()
            .id("quick-login-backdrop")
            .absolute()
            .inset_0()
            .bg(theme::well().alpha(0.76 * p))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.close_quick_login(cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .id("quick-login-dialog")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .mt(px(slide_y))
                    .opacity(p)
                    .w(px(640.))
                    .max_w(px(640.))
                    .p(px(24.))
                    .rounded(px(16.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::line())
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(display("Quick login", 26.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(theme::ink_soft())
                                    .child(
                                        "Approve this sign-in from a device where you're already \
                                         logged into Roblox — no CAPTCHA or password needed.",
                                    ),
                            ),
                    )
                    .child(body)
                    .child(footer),
            )
    }
}

fn step_line(num: &'static str, text: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .child(
            div()
                .flex_none()
                .mt(px(1.))
                .size(px(18.))
                .rounded_full()
                .bg(theme::surface_high())
                .border_1()
                .border_color(theme::line())
                .flex()
                .items_center()
                .justify_center()
                .font_family(theme::MONO)
                .text_size(px(10.))
                .text_color(theme::gold())
                .child(num),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .line_height(px(18.))
                .text_color(theme::ink_soft())
                .child(text),
        )
}
