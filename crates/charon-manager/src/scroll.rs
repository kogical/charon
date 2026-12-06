//! Smooth scrolling on top of gpui's scroll container.
//!
//! gpui moves the content by the full wheel step the moment a notch arrives, which reads as a
//! snap. This keeps its own target offset and approaches it with frame-rate-independent
//! exponential decay so consecutive wheel notches blend smoothly instead of restarting from
//! zero. Touchpads already send small pixel deltas, so those are followed 1:1.

use std::time::Instant;

use gpui::{Pixels, ScrollDelta, ScrollHandle, Window, point, px};

/// Decay time constant (seconds) for mouse-wheel notches (~200ms settle).
const WHEEL_TAU: f32 = 0.055;
/// Decay time constant (seconds) for sidebar section jumps (~240ms settle).
const JUMP_TAU: f32 = 0.068;
/// Snap to target once within half a pixel so animation frames stop promptly.
const SETTLE_PX: f32 = 0.5;
/// Clamp frame dt so returning from a suspended window doesn't teleport.
const MAX_DT: f32 = 0.05;

#[derive(Debug)]
pub(crate) struct SmoothScroll {
    handle: ScrollHandle,
    /// Current rendered vertical offset (0 = top, negative = scrolled down).
    current: f32,
    /// Where the content is heading.
    target: f32,
    /// Active decay time constant; `None` when settled.
    tau: Option<f32>,
    last_frame: Option<Instant>,
}

impl Default for SmoothScroll {
    fn default() -> Self {
        Self {
            handle: ScrollHandle::default(),
            current: 0.,
            target: 0.,
            tau: None,
            last_frame: None,
        }
    }
}

impl SmoothScroll {
    pub(crate) fn handle(&self) -> &ScrollHandle {
        &self.handle
    }

    fn max_scroll(&self) -> f32 {
        f32::from(self.handle.max_offset().y).max(0.)
    }

    fn clamp(&self, y: f32) -> f32 {
        y.clamp(-self.max_scroll(), 0.)
    }

    /// Feeds a wheel or touchpad event in.
    pub(crate) fn wheel(&mut self, delta: ScrollDelta, line_height: Pixels) {
        let dy = f32::from(delta.pixel_delta(line_height).y);
        self.target = self.clamp(self.target + dy);
        if delta.precise() {
            self.current = self.target;
            self.tau = None;
            self.last_frame = None;
        } else {
            self.tau = Some(WHEEL_TAU);
            self.last_frame.get_or_insert_with(Instant::now);
        }
    }

    /// Brings the top of child `ix` to the top of the viewport, eased or at once. Returns
    /// false while the layout isn't known yet; try again next frame.
    pub(crate) fn go_to_item(&mut self, ix: usize, animate: bool) -> bool {
        let Some(item) = self.handle.bounds_for_item(ix) else {
            return false;
        };
        let viewport = self.handle.bounds();
        // `bounds_for_item` returns unscrolled layout bounds, so `viewport.top - item.top` is
        // the exact scroll offset that places the child at the top of the viewport.
        let target = self.clamp(f32::from(viewport.origin.y - item.origin.y));
        self.target = target;
        if animate {
            self.tau = Some(JUMP_TAU);
            self.last_frame = Some(Instant::now());
        } else {
            self.current = target;
            self.tau = None;
            self.last_frame = None;
        }
        true
    }

    /// Advances the scroll position for this frame and writes it into the scroll container.
    pub(crate) fn apply(&mut self, window: &Window) {
        self.target = self.clamp(self.target);
        if let Some(tau) = self.tau {
            let now = Instant::now();
            let dt = self
                .last_frame
                .map_or(1. / 60., |prev| now.duration_since(prev).as_secs_f32())
                .min(MAX_DT);
            self.last_frame = Some(now);
            self.current = step_decay(self.current, self.target, dt, tau);
            if (self.target - self.current).abs() <= SETTLE_PX {
                self.current = self.target;
                self.tau = None;
                self.last_frame = None;
            } else {
                window.request_animation_frame();
            }
        } else {
            self.current = self.target;
        }
        let x = self.handle.offset().x;
        self.handle.set_offset(point(x, px(self.current)));
    }

    /// Returns which top-level child section is currently in view, for sidebar scrollspy.
    pub(crate) fn active_item(&self, count: usize) -> Option<usize> {
        if count == 0 {
            return None;
        }
        let viewport = self.handle.bounds();
        if f32::from(viewport.size.height) <= 0. {
            return None;
        }
        // If scrolled nearly to the bottom, highlight the last section.
        let max = self.max_scroll();
        if max > 0. && -self.current >= max - 24. {
            return Some(count - 1);
        }
        // Pick the last section whose top has crossed 120px below the viewport top.
        let probe = f32::from(viewport.origin.y) - self.current + 120.;
        let mut active = 0;
        for ix in 0..count {
            let Some(bounds) = self.handle.bounds_for_item(ix) else {
                break;
            };
            if f32::from(bounds.origin.y) <= probe {
                active = ix;
            }
        }
        Some(active)
    }

    /// Scrollbar `(top_ratio, height_ratio)` in `0..=1`, or `None` when content fits.
    pub(crate) fn scrollbar_metrics(&self) -> Option<(f32, f32)> {
        let viewport_h = f32::from(self.handle.bounds().size.height);
        let max = self.max_scroll();
        if viewport_h <= 0. || max <= 1. {
            return None;
        }
        let content_h = viewport_h + max;
        let height_ratio = (viewport_h / content_h).clamp(0.1, 1.0);
        let progress = (-self.current / max).clamp(0.0, 1.0);
        let top_ratio = progress * (1.0 - height_ratio);
        Some((top_ratio, height_ratio))
    }
}

fn step_decay(current: f32, target: f32, dt: f32, tau: f32) -> f32 {
    let alpha = 1. - (-dt / tau).exp();
    current + (target - current) * alpha
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decay_converges_monotonically_toward_target() {
        let mut y = 0.;
        for _ in 0..30 {
            let next = step_decay(y, -200., 1. / 60., WHEEL_TAU);
            assert!(next < y && next >= -200.);
            y = next;
        }
        assert!((-200. - y).abs() < 1.);
    }
}
