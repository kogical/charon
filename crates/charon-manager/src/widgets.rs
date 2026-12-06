//! Small stateless pieces the views are built from.

use std::time::{Duration, Instant};

use gpui::{
    Bounds, Div, FontWeight, ImageSource, IntoElement, ObjectFit, ParentElement as _, PathBuilder,
    Pixels, Point, Resource, Rgba, SharedString, Stateful, Styled as _, Window, canvas, div,
    ease_out_quint, fill, img, point, prelude::*, px, relative, size,
};

use crate::theme;

// --- Motion ------------------------------------------------------------------------------

/// A value easing from where it was on screen toward a new target. Retargeting mid-flight
/// starts from the current position, so rapid input reverses smoothly instead of jumping.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Glide {
    from: f32,
    started: Instant,
    duration: Duration,
}

impl Glide {
    pub(crate) fn start(from: f32, duration: Duration) -> Self {
        Self {
            from,
            started: Instant::now(),
            duration,
        }
    }

    /// Current value on the way to `target`, and whether it is still moving.
    pub(crate) fn value(glide: Option<&Self>, target: f32) -> (f32, bool) {
        let Some(g) = glide else {
            return (target, false);
        };
        let t = g.started.elapsed().as_secs_f32() / g.duration.as_secs_f32();
        if t >= 1. {
            return (target, false);
        }
        (g.from + (target - g.from) * ease_out_quint()(t), true)
    }
}

// --- Controls ----------------------------------------------------------------------------

/// A switch drawn at knob position `x` (0 = off, 1 = on). Colours follow the knob, so the
/// track fills with Violet as it slides rather than snapping.
pub(crate) fn switch(x: f32) -> impl IntoElement {
    const TRACK_W: f32 = 40.;
    const KNOB: f32 = 16.;
    const INSET: f32 = 3.;
    const TRAVEL: f32 = TRACK_W - KNOB - INSET * 2.;
    div()
        .relative()
        .flex_none()
        .w(px(TRACK_W))
        .h(px(KNOB + INSET * 2.))
        .rounded_full()
        .bg(theme::mix(theme::well(), theme::violet(), x))
        .border_1()
        .border_color(theme::mix(theme::line_strong(), theme::violet(), x))
        .child(
            div()
                .absolute()
                .top(px(INSET - 1.))
                .left(px(INSET - 1. + TRAVEL * x))
                .size(px(KNOB))
                .rounded_full()
                .bg(theme::mix(theme::ink_muted(), theme::on_accent(), x)),
        )
}

/// A selection mark for one-of-many choices.
pub(crate) fn radio(selected: bool, disabled: bool) -> impl IntoElement {
    let border = if selected {
        theme::violet()
    } else if disabled {
        theme::line()
    } else {
        theme::line_strong()
    };
    div()
        .mt(px(3.))
        .size(px(16.))
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(if selected {
            theme::violet().alpha(0.16)
        } else {
            theme::well()
        })
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |d| {
            d.child(div().size(px(6.)).rounded_full().bg(theme::violet_light()))
        })
}

/// Secondary button in the chrome (Settings, Done, Copy).
pub(crate) fn chrome_button(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .h(px(32.))
        .px(px(12.))
        .rounded(px(8.))
        .bg(theme::surface())
        .border_1()
        .border_color(theme::line())
        .text_color(theme::ink_soft())
        .cursor_pointer()
        .hover(|s| {
            s.bg(theme::surface_hover())
                .text_color(theme::ink())
                .border_color(theme::line_strong())
        })
        .active(|s| s.bg(theme::well()))
}

/// An inline text action: ink grey with an underline, never tinted.
pub(crate) fn text_link(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .text_xs()
        .text_color(theme::ink_soft())
        .border_b_1()
        .border_color(theme::line_strong())
        .cursor_pointer()
        .hover(|s| s.text_color(theme::ink()).border_color(theme::ink_soft()))
        .active(|s| s.text_color(theme::ink_muted()))
        .child(label)
}

/// A subtle keyboard shortcut hint.
pub(crate) fn kbd(keys: &'static str) -> impl IntoElement {
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(theme::well())
        .border_1()
        .border_color(theme::line())
        .font_family(theme::MONO)
        .text_size(px(11.))
        .text_color(theme::ink_muted())
        .child(keys)
}

// --- Type --------------------------------------------------------------------------------

pub(crate) fn display(text: impl Into<SharedString>, size_px: f32) -> Div {
    div()
        .font_family(theme::DISPLAY)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(size_px))
        .line_height(px(size_px * 1.08))
        .text_color(theme::ink())
        .child(text.into())
}

/// Small monospace line for ids, flags and other machine facts.
pub(crate) fn meta(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(theme::MONO)
        .text_xs()
        .text_color(theme::ink_muted())
        .child(text.into())
}

/// Label, explanation and optional meta lines on the left; a control on the right.
pub(crate) fn setting_row(
    label: &'static str,
    hint: impl Into<SharedString>,
    meta_lines: impl IntoIterator<Item = SharedString>,
    control: impl IntoElement,
) -> Div {
    let metas: Vec<SharedString> = meta_lines.into_iter().collect();
    div()
        .flex()
        .items_center()
        .gap_6()
        .px_5()
        .py_4()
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
                        .text_color(theme::ink())
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(theme::ink_soft())
                        .child(hint.into()),
                )
                .when(!metas.is_empty(), |d| {
                    d.child(
                        div()
                            .pt(px(4.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(metas.into_iter().map(meta)),
                    )
                }),
        )
        .child(control)
}

// --- Scrollbar ---------------------------------------------------------------------------

/// Thin floating vertical scrollbar rendered alongside a `SmoothScroll` container.
pub(crate) fn scrollbar(top_ratio: f32, height_ratio: f32) -> impl IntoElement {
    div()
        .absolute()
        .top_2()
        .bottom_2()
        .right(px(6.))
        .w(px(4.))
        .child(
            div()
                .absolute()
                .top(relative(top_ratio))
                .h(relative(height_ratio))
                .w_full()
                .rounded_full()
                .bg(theme::line_strong().alpha(0.75)),
        )
}

// --- Drawing -----------------------------------------------------------------------------

/// Charon's stepped hull + checkpoint flag mark (`docs/brand/charon-mark.svg`), rendered in full
/// colour from the bundled brand assets.
pub(crate) fn brand_mark(height_px: f32) -> impl IntoElement {
    // viewBox="8 8 112 100" → aspect 1.12
    img(ImageSource::Resource(Resource::Embedded(
        theme::BRAND_MARK_PATH.into(),
    )))
    .flex_none()
    .w(px(height_px * 1.12))
    .h(px(height_px))
    .object_fit(ObjectFit::Contain)
}

/// Charon's dark-background logotype (`docs/brand/charon-logotype-on-dark.svg`), rendered in full
/// colour from the bundled brand assets.
pub(crate) fn brand_logotype(height_px: f32) -> impl IntoElement {
    // viewBox="-17.50 -122.50 537.50 141.85" → aspect ~3.789
    img(ImageSource::Resource(Resource::Embedded(
        theme::BRAND_LOGOTYPE_PATH.into(),
    )))
    .flex_none()
    .w(px(height_px * 3.789))
    .h(px(height_px))
    .object_fit(ObjectFit::Contain)
}

/// Downward arrow glyph for Install / Update actions.
pub(crate) fn install_glyph(color: Rgba) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window: &mut Window, _| {
            let c = bounds.center();
            let h = f32::from(bounds.size.height);
            let w = f32::from(bounds.size.width);
            let half_h = h * 0.36;
            let arrow_w = w * 0.30;
            stroke_line(
                window,
                point(c.x, c.y - px(half_h)),
                point(c.x, c.y + px(half_h * 0.55)),
                1.6,
                color,
            );
            let mut head = PathBuilder::stroke(px(1.6));
            head.move_to(point(c.x - px(arrow_w), c.y + px(half_h * 0.05)));
            head.line_to(point(c.x, c.y + px(half_h * 0.65)));
            head.line_to(point(c.x + px(arrow_w), c.y + px(half_h * 0.05)));
            if let Ok(path) = head.build() {
                window.paint_path(path, color);
            }
            stroke_line(
                window,
                point(c.x - px(arrow_w * 1.15), c.y + px(half_h)),
                point(c.x + px(arrow_w * 1.15), c.y + px(half_h)),
                1.6,
                color,
            );
        },
    )
}

/// Subtle architectural drafting field: fine 32px intersection crosshairs that fade smoothly
/// toward the edges so the background adds texture without colliding with foreground text.
pub(crate) fn drafting_field() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |bounds: Bounds<Pixels>, (), window: &mut Window, _| {
            let step = f32::from(theme::GRID);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 0. || h <= 0. {
                return;
            }
            let cx = w * 0.5;
            let cy = h * 0.44;
            let rx = (w * 0.52).max(1.);
            let ry = (h * 0.58).max(1.);
            let base = theme::line_strong();
            let mut y = step * 0.5;
            while y < h {
                let mut x = step * 0.5;
                while x < w {
                    let nx = (x - cx) / rx;
                    let ny = (y - cy) / ry;
                    let dist = (nx * nx + ny * ny).sqrt();
                    let fade = (1. - dist).clamp(0., 1.);
                    let alpha = fade * fade * 0.85;
                    if alpha > 0.04 {
                        let px_x = bounds.left() + px(x);
                        let px_y = bounds.top() + px(y);
                        let color = base.alpha(alpha);
                        // Crisp 5px crosshair at each grid intersection.
                        window.paint_quad(fill(
                            Bounds::new(point(px_x - px(2.), px_y), size(px(5.), px(1.))),
                            color,
                        ));
                        window.paint_quad(fill(
                            Bounds::new(point(px_x, px_y - px(2.)), size(px(1.), px(5.))),
                            color,
                        ));
                    }
                    x += step;
                }
                y += step;
            }
        },
    )
    .absolute()
    .size_full()
}

/// The play glyph, drawn so it sits optically centred in its box.
pub(crate) fn play_glyph(color: Rgba) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window: &mut Window, _| {
            let c = bounds.center();
            let h = f32::from(bounds.size.height);
            let w = h * 0.86;
            let left = c.x - px(w * 0.42);
            let mut path = PathBuilder::fill();
            path.move_to(point(left, c.y - px(h / 2.)));
            path.line_to(point(left + px(w), c.y));
            path.line_to(point(left, c.y + px(h / 2.)));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
}

/// Small sliders icon for the Settings button.
pub(crate) fn sliders_icon(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window: &mut Window, _| {
            let left = f32::from(bounds.left()) + 1.;
            let right = f32::from(bounds.right()) - 1.;
            let top = f32::from(bounds.top());
            let h = f32::from(bounds.size.height);
            let rows = [(0.28, 0.36), (0.72, 0.68)];
            for (ry, knob) in rows {
                let y = px(top + h * ry);
                let kx = left + (right - left) * knob;
                stroke_line(
                    window,
                    point(px(left), y),
                    point(px(kx - 2.5), y),
                    1.3,
                    color,
                );
                stroke_line(
                    window,
                    point(px(kx + 2.5), y),
                    point(px(right), y),
                    1.3,
                    color,
                );
                window.paint_quad(fill(
                    Bounds::new(point(px(kx - 1.5), y - px(2.)), size(px(3.), px(4.))),
                    color,
                ));
            }
        },
    )
    .flex_none()
    .size(px(14.))
}

/// Right-pointing chevron for clickable summary cells.
pub(crate) fn chevron_right(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window: &mut Window, _| {
            let c = bounds.center();
            let r = f32::from(bounds.size.height) * 0.28;
            let mut path = PathBuilder::stroke(px(1.4));
            path.move_to(point(c.x - px(r * 0.5), c.y - px(r)));
            path.line_to(point(c.x + px(r * 0.5), c.y));
            path.line_to(point(c.x - px(r * 0.5), c.y + px(r)));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .flex_none()
    .size(px(14.))
}

fn stroke_line(window: &mut Window, a: Point<Pixels>, b: Point<Pixels>, width: f32, color: Rgba) {
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(a);
    path.line_to(b);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}
