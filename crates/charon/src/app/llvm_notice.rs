//! Notice shown when the LLVM engine is selected but can't run here, so Charon falls back to
//! Wasmtime. Dismissing it with OK hides it until the reason changes.

use std::time::{Duration, Instant};

use gpui::{
    ClickEvent, Context, FontWeight, IntoElement, MouseButton, MouseDownEvent, ParentElement as _,
    Styled as _, Window, div, prelude::*, px,
};

use super::Manager;
use crate::settings::Backend;
use crate::theme;
use crate::widgets::{display, enter_progress, secondary_button};

const MODAL_ENTER_TIME: Duration = Duration::from_millis(200);

/// Open LLVM fallback notice.
#[derive(Debug)]
pub(super) struct LlvmNotice {
    pub(super) opened_at: Instant,
    pub(super) reason: String,
}

impl Manager {
    /// Opens the notice when readiness reports LLVM missing and the user hasn't dismissed this
    /// reason; closes it once LLVM works or Wasmtime is selected.
    pub(super) fn sync_llvm_notice(&mut self) {
        match &self.readiness.llvm_missing {
            Some(reason) if self.settings.llvm_notice_dismissed.as_ref() != Some(reason) => {
                if self
                    .llvm_notice
                    .as_ref()
                    .is_none_or(|n| &n.reason != reason)
                {
                    self.llvm_notice = Some(LlvmNotice {
                        opened_at: Instant::now(),
                        reason: reason.clone(),
                    });
                }
            }
            _ => self.llvm_notice = None,
        }
    }

    fn dismiss_llvm_notice(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(n) = self.llvm_notice.take() {
            self.settings.llvm_notice_dismissed = Some(n.reason);
            self.changed(cx);
        }
    }

    pub(super) fn llvm_notice_modal(
        notice: &LlvmNotice,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let p = enter_progress(notice.opened_at, MODAL_ENTER_TIME, window);
        let slide_y = (1.0 - p) * 12.0;

        let ok = div()
            .id("llvm-notice-ok")
            .flex_none()
            .flex()
            .items_center()
            .h(px(34.))
            .px(px(18.))
            .rounded(px(8.))
            .bg(theme::violet())
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme::on_primary())
            .cursor_pointer()
            .hover(|s| s.bg(theme::violet_light()))
            .child("OK")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.dismiss_llvm_notice(cx);
            }));

        let use_wasmtime = secondary_button("llvm-notice-wasmtime")
            .child("Always use Wasmtime")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.settings.backend = Backend::Wasmtime;
                this.llvm_notice = None;
                this.changed(cx);
                this.recheck_readiness(cx);
            }));

        div()
            .id("llvm-notice-backdrop")
            .absolute()
            .inset_0()
            .bg(theme::well().alpha(0.76 * p))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .id("llvm-notice-dialog")
                    .mt(px(slide_y))
                    .opacity(p)
                    .w(px(520.))
                    .max_w(px(520.))
                    .p(px(24.))
                    .rounded(px(16.))
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::line())
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(display("Using the slower engine", 24.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .text_color(theme::ink_soft())
                            .child(
                                "The LLVM engine can't run on this machine, so Charon will use \
                                 Wasmtime. Games still work, at roughly half the frame rate. \
                                 To get LLVM, install LLVM 20 or newer and lld, then restart \
                                 Charon.",
                            ),
                    )
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .bg(theme::well())
                            .border_1()
                            .border_color(theme::line())
                            .font_family(theme::MONO)
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(theme::ink_soft())
                            .child(notice.reason.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(use_wasmtime)
                            .child(ok),
                    ),
            )
    }
}
