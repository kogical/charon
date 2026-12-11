//! Small stateless pieces, vector icons, and motion primitives the views are built from.

use std::time::{Duration, Instant};

use gpui::{
    Bounds, Corners, Div, FontWeight, ImageSource, IntoElement, ObjectFit, ParentElement as _,
    PathBuilder, Pixels, Point, Resource, Rgba, SharedString, Stateful, Styled as _, Window,
    canvas, div, ease_out_quint, fill, img, point, prelude::*, px, relative, size,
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

/// Evaluates a one-shot entrance progress (`0.0 -> 1.0`, ease-out-quint) since `started_at`.
/// Requests another animation frame while in flight.
pub(crate) fn enter_progress(started_at: Instant, duration: Duration, window: &Window) -> f32 {
    let t = started_at.elapsed().as_secs_f32() / duration.as_secs_f32().max(0.001);
    if t < 1.0 {
        window.request_animation_frame();
        ease_out_quint()(t.clamp(0.0, 1.0))
    } else {
        1.0
    }
}

// --- Controls ----------------------------------------------------------------------------

/// Stitch toggle switch (`44×24px`, `16×16px` knob) drawn at knob position `x` (`0 = off`, `1 = on`).
/// Colors interpolate smoothly with `x`.
pub(crate) fn switch(x: f32) -> impl IntoElement {
    const TRACK_W: f32 = 44.;
    const TRACK_H: f32 = 24.;
    const KNOB: f32 = 16.;
    const INSET: f32 = 3.;
    const TRAVEL: f32 = TRACK_W - KNOB - (INSET + 1.) * 2.;
    div()
        .relative()
        .flex_none()
        .w(px(TRACK_W))
        .h(px(TRACK_H))
        .rounded_full()
        .bg(theme::mix(theme::surface_highest(), theme::violet(), x))
        .border_1()
        .border_color(theme::mix(theme::outline(), theme::violet(), x))
        .child(
            div()
                .absolute()
                .top(px(INSET))
                .left(px(INSET + TRAVEL * x))
                .size(px(KNOB))
                .rounded_full()
                .bg(theme::mix(theme::ink_soft(), theme::on_primary(), x)),
        )
}

/// A selection mark for one-of-many choices.
pub(crate) fn radio(selected: bool, disabled: bool) -> impl IntoElement {
    let border = if selected {
        theme::violet()
    } else if disabled {
        theme::line()
    } else {
        theme::outline()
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

/// Secondary button (`bg-surface-container`, `border-outline-variant`, hover `bg-surface-container-high` + `border-outline`).
pub(crate) fn secondary_button(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .h(px(34.))
        .px(px(14.))
        .rounded(px(8.))
        .bg(theme::surface())
        .border_1()
        .border_color(theme::line())
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::ink())
        .cursor_pointer()
        .hover(|s| s.bg(theme::surface_high()).border_color(theme::outline()))
        .active(|s| s.bg(theme::well()))
}

/// Subtle keyboard shortcut badge (`font-mono 11px`, subtle outline).
pub(crate) fn kbd(keys: &'static str) -> impl IntoElement {
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .border_1()
        .border_color(theme::ink_soft().alpha(0.45))
        .font_family(theme::MONO)
        .text_size(px(11.))
        .line_height(px(15.))
        .text_color(theme::ink_soft().alpha(0.85))
        .child(keys)
}

/// Keyboard shortcut badge placed inside a primary Violet button (`on-primary` ink).
pub(crate) fn kbd_on_primary(keys: &'static str) -> impl IntoElement {
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .border_1()
        .border_color(theme::on_primary().alpha(0.45))
        .font_family(theme::MONO)
        .text_size(px(11.))
        .line_height(px(15.))
        .text_color(theme::on_primary().alpha(0.8))
        .child(keys)
}

// --- Type --------------------------------------------------------------------------------

pub(crate) fn display(text: impl Into<SharedString>, size_px: f32) -> Div {
    div()
        .font_family(theme::DISPLAY)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(size_px))
        .line_height(px(size_px * 1.18))
        .text_color(theme::ink())
        .child(text.into())
}

/// Small monospace line for ids, flags and other machine facts.
pub(crate) fn meta(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(theme::MONO)
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(theme::ink_soft())
        .child(text.into())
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
                .bg(theme::outline().alpha(0.45)),
        )
}

// --- Brand assets & banner fade ----------------------------------------------------------

/// Charon's stepped hull + checkpoint flag mark (`assets/brand/charon-mark.svg`).
pub(crate) fn brand_mark(size_px: f32) -> impl IntoElement {
    img(ImageSource::Resource(Resource::Embedded(
        theme::BRAND_MARK_PATH.into(),
    )))
    .flex_none()
    .w(px(size_px))
    .h(px(size_px))
    .object_fit(ObjectFit::Contain)
}

/// Full-width illustrated hero banner (`assets/brand/charon-banner.svg`).
pub(crate) fn brand_banner() -> impl IntoElement {
    img(ImageSource::Resource(Resource::Embedded(
        theme::BRAND_BANNER_PATH.into(),
    )))
    .w_full()
    .h_full()
    .object_fit(ObjectFit::Cover)
}

/// Smooth bottom darkening gradient over the hero banner, fading cleanly into `theme::canvas()`.
pub(crate) fn banner_fade_overlay() -> impl IntoElement {
    let base = theme::canvas();
    div().absolute().inset_0().bg(gpui::linear_gradient(
        180.,
        gpui::linear_color_stop(base.alpha(0.0), 0.22),
        gpui::linear_color_stop(base.alpha(1.0), 1.0),
    ))
}

// --- Sidebar Navigation Icons (16×16, matching Stitch SVGs) ------------------------------

/// Install & Launch icon: downward arrow + tray. Two-tone (violet-light + gold) when active.
pub(crate) fn nav_install_icon(active: bool) -> impl IntoElement {
    let arrow_c = if active {
        theme::violet_light()
    } else {
        theme::ink_soft()
    };
    let tray_c = if active {
        theme::gold()
    } else {
        theme::ink_soft()
    };
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let p = |x: f32, y: f32| svg_pt(b, 16., x, y);
            stroke_line(window, p(8., 2.5), p(8., 9.5), 1.5, arrow_c);
            stroke_polyline(
                window,
                &[p(5.25, 6.75), p(8., 9.5), p(10.75, 6.75)],
                1.5,
                arrow_c,
            );
            stroke_polyline(
                window,
                &[p(3., 11.5), p(3., 13.3), p(13., 13.3), p(13., 11.5)],
                1.5,
                tray_c,
            );
        },
    )
    .flex_none()
    .size(px(16.))
}

/// Client build icon: isometric cube. Two-tone when active.
pub(crate) fn nav_client_icon(active: bool) -> impl IntoElement {
    let outer_c = if active {
        theme::violet_light()
    } else {
        theme::ink_soft()
    };
    let inner_c = if active {
        theme::gold()
    } else {
        theme::ink_soft()
    };
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let p = |x: f32, y: f32| svg_pt(b, 16., x, y);
            stroke_polyline(
                window,
                &[
                    p(8., 2.),
                    p(13.5, 5.),
                    p(13.5, 11.),
                    p(8., 14.),
                    p(2.5, 11.),
                    p(2.5, 5.),
                    p(8., 2.),
                ],
                1.4,
                outer_c,
            );
            stroke_polyline(window, &[p(2.5, 5.), p(8., 8.), p(13.5, 5.)], 1.4, inner_c);
            stroke_line(window, p(8., 8.), p(8., 14.), 1.4, inner_c);
        },
    )
    .flex_none()
    .size(px(16.))
}

/// Graphics icon: display frame + pulse line. Two-tone when active.
pub(crate) fn nav_graphics_icon(active: bool) -> impl IntoElement {
    let frame_c = if active {
        theme::violet_light()
    } else {
        theme::ink_soft()
    };
    let pulse_c = if active {
        theme::gold()
    } else {
        theme::ink_soft()
    };
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let p = |x: f32, y: f32| svg_pt(b, 16., x, y);
            stroke_rect(window, b, 16., 2., 3., 12., 9., 1.4, frame_c);
            stroke_line(window, p(5.5, 14.), p(10.5, 14.), 1.4, frame_c);
            stroke_polyline(
                window,
                &[
                    p(4.5, 7.5),
                    p(6.5, 7.5),
                    p(7.5, 5.5),
                    p(9., 9.5),
                    p(10., 7.5),
                    p(11.5, 7.5),
                ],
                1.35,
                pulse_c,
            );
        },
    )
    .flex_none()
    .size(px(16.))
}

/// Launch icon: CPU chip with pins. Two-tone when active.
pub(crate) fn nav_launch_icon(active: bool) -> impl IntoElement {
    let chip_c = if active {
        theme::violet_light()
    } else {
        theme::ink_soft()
    };
    let core_c = if active {
        theme::gold()
    } else {
        theme::ink_soft().alpha(0.55)
    };
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let p = |x: f32, y: f32| svg_pt(b, 16., x, y);
            stroke_rect(window, b, 16., 3.5, 3.5, 9., 9., 1.4, chip_c);
            let core_tl = p(6., 6.);
            let core_br = p(10., 10.);
            let mut quad = fill(
                Bounds::new(core_tl, size(core_br.x - core_tl.x, core_br.y - core_tl.y)),
                core_c,
            );
            quad.corner_radii = Corners::all(px(1.));
            window.paint_quad(quad);
            for &(x1, y1, x2, y2) in &[
                (6., 1.5, 6., 3.5),
                (10., 1.5, 10., 3.5),
                (6., 12.5, 6., 14.5),
                (10., 12.5, 10., 14.5),
                (1.5, 6., 3.5, 6.),
                (1.5, 10., 3.5, 10.),
                (12.5, 6., 14.5, 6.),
                (12.5, 10., 14.5, 10.),
            ] {
                stroke_line(window, p(x1, y1), p(x2, y2), 1.3, chip_c);
            }
        },
    )
    .flex_none()
    .size(px(16.))
}

// --- Graphics Override Row Icons (20×20, matching Stitch SVGs) ---------------------------

/// Monitor with frame-rate pulse (Desktop frame-rate profile).
pub(crate) fn icon_monitor_pulse(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let p = |x: f32, y: f32| svg_pt(b, 20., x, y);
            stroke_rect(window, b, 20., 2., 3., 16., 11., 1.5, color);
            stroke_polyline(
                window,
                &[
                    p(5., 9.5),
                    p(7.5, 9.5),
                    p(9., 6.5),
                    p(11., 11.5),
                    p(12.5, 8.5),
                    p(15., 8.5),
                ],
                1.5,
                color,
            );
            stroke_line(window, p(7., 17.), p(13., 17.), 1.5, color);
        },
    )
    .flex_none()
    .size(px(20.))
}

/// Rising 3-bar quality meter (Full quality levels).
pub(crate) fn icon_quality_bars(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let bars = [
                (2.5_f32, 12.0_f32, 3.5_f32, 5.0_f32, 0.5_f32),
                (8.25, 8., 3.5, 9., 0.75),
                (14., 3., 3.5, 14., 1.0),
            ];
            for (x, y, w, h, alpha) in bars {
                let tl = svg_pt(b, 20., x, y);
                let br = svg_pt(b, 20., x + w, y + h);
                let mut quad = fill(
                    Bounds::new(tl, size(br.x - tl.x, br.y - tl.y)),
                    color.alpha(color.a * alpha),
                );
                quad.corner_radii = Corners::all(px(1.5));
                window.paint_quad(quad);
            }
        },
    )
    .flex_none()
    .size(px(20.))
}

/// Viewfinder corners + center pixel (Native resolution).
pub(crate) fn icon_native_res(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let p = |x: f32, y: f32| svg_pt(b, 20., x, y);
            stroke_polyline(window, &[p(3., 7.), p(3., 3.5), p(7., 3.5)], 1.5, color);
            stroke_polyline(window, &[p(13., 3.5), p(17., 3.5), p(17., 7.)], 1.5, color);
            stroke_polyline(
                window,
                &[p(17., 13.), p(17., 16.5), p(13., 16.5)],
                1.5,
                color,
            );
            stroke_polyline(window, &[p(7., 16.5), p(3., 16.5), p(3., 13.)], 1.5, color);
            let tl = p(7., 7.);
            let br = p(13., 13.);
            let mut quad = fill(
                Bounds::new(tl, size(br.x - tl.x, br.y - tl.y)),
                color.alpha(color.a * 0.6),
            );
            quad.corner_radii = Corners::all(px(1.5));
            window.paint_quad(quad);
        },
    )
    .flex_none()
    .size(px(20.))
}

/// Nested triangle (Skip WebGL fallbacks / WebGPU native).
pub(crate) fn icon_webgl_triangle(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let p = |x: f32, y: f32| svg_pt(b, 20., x, y);
            stroke_polyline(
                window,
                &[p(10., 3.), p(17., 15.5), p(3., 15.5), p(10., 3.)],
                1.5,
                color,
            );
            let mut inner = PathBuilder::fill();
            inner.move_to(p(10., 8.));
            inner.line_to(p(13.5, 14.));
            inner.line_to(p(6.5, 14.));
            inner.close();
            if let Ok(path) = inner.build() {
                window.paint_path(path, color.alpha(color.a * 0.35));
            }
        },
    )
    .flex_none()
    .size(px(20.))
}

// --- General Action Icons ----------------------------------------------------------------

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
            stroke_polyline(
                window,
                &[
                    point(c.x - px(arrow_w), c.y + px(half_h * 0.05)),
                    point(c.x, c.y + px(half_h * 0.65)),
                    point(c.x + px(arrow_w), c.y + px(half_h * 0.05)),
                ],
                1.6,
                color,
            );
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

/// Up/down double chevron (`unfold_more`) for the account switcher trigger.
pub(crate) fn unfold_more_icon(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let p = |x: f32, y: f32| svg_pt(b, 16., x, y);
            stroke_polyline(window, &[p(5.2, 6.2), p(8., 3.4), p(10.8, 6.2)], 1.4, color);
            stroke_polyline(
                window,
                &[p(5.2, 9.8), p(8., 12.6), p(10.8, 9.8)],
                1.4,
                color,
            );
        },
    )
    .flex_none()
    .size(px(16.))
}

/// Checkmark icon for active account or completed steps.
pub(crate) fn check_icon(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let p = |x: f32, y: f32| svg_pt(b, 16., x, y);
            stroke_polyline(
                window,
                &[p(3.5, 8.2), p(6.6, 11.3), p(12.5, 4.8)],
                1.6,
                color,
            );
        },
    )
    .flex_none()
    .size(px(14.))
}

/// Plus icon (`add`) for adding / signing in to a Roblox account.
pub(crate) fn plus_icon(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let p = |x: f32, y: f32| svg_pt(b, 16., x, y);
            stroke_line(window, p(8., 3.5), p(8., 12.5), 1.5, color);
            stroke_line(window, p(3.5, 8.), p(12.5, 8.), 1.5, color);
        },
    )
    .flex_none()
    .size(px(14.))
}

/// Copy-to-clipboard icon (`content_copy`).
pub(crate) fn copy_icon(color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            stroke_rect(window, b, 16., 5.5, 5.5, 7.5, 8.5, 1.3, color);
            let p = |x: f32, y: f32| svg_pt(b, 16., x, y);
            stroke_polyline(
                window,
                &[
                    p(10.5, 5.5),
                    p(10.5, 2.5),
                    p(3., 2.5),
                    p(3., 11.),
                    p(5.5, 11.),
                ],
                1.3,
                color,
            );
        },
    )
    .flex_none()
    .size(px(14.))
}

/// Animated disclosure chevron that rotates smoothly from pointing right (`t = 0`) to down (`t = 1`).
pub(crate) fn chevron_disclosure(color: Rgba, open_t: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window: &mut Window, _| {
            let c = b.center();
            let r = f32::from(b.size.height) * 0.22;
            let angle = open_t.clamp(0., 1.) * std::f32::consts::FRAC_PI_2;
            let (sin, cos) = angle.sin_cos();
            let rot = |dx: f32, dy: f32| {
                point(c.x + px(dx * cos - dy * sin), c.y + px(dx * sin + dy * cos))
            };
            stroke_polyline(
                window,
                &[rot(-r * 0.5, -r), rot(r * 0.5, 0.), rot(-r * 0.5, r)],
                1.5,
                color,
            );
        },
    )
    .flex_none()
    .size(px(15.))
}

// --- Geometry helpers --------------------------------------------------------------------

fn svg_pt(bounds: Bounds<Pixels>, view_size: f32, x: f32, y: f32) -> Point<Pixels> {
    let sx = f32::from(bounds.size.width) / view_size;
    let sy = f32::from(bounds.size.height) / view_size;
    point(bounds.left() + px(x * sx), bounds.top() + px(y * sy))
}

fn stroke_line(window: &mut Window, a: Point<Pixels>, b: Point<Pixels>, width: f32, color: Rgba) {
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(a);
    path.line_to(b);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn stroke_polyline(window: &mut Window, pts: &[Point<Pixels>], width: f32, color: Rgba) {
    if pts.len() < 2 {
        return;
    }
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(pts[0]);
    for &pt in &pts[1..] {
        path.line_to(pt);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "compact SVG-coordinate rect helper"
)]
fn stroke_rect(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    view_size: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    stroke_w: f32,
    color: Rgba,
) {
    let tl = svg_pt(bounds, view_size, x, y);
    let tr = svg_pt(bounds, view_size, x + w, y);
    let br = svg_pt(bounds, view_size, x + w, y + h);
    let bl = svg_pt(bounds, view_size, x, y + h);
    stroke_polyline(window, &[tl, tr, br, bl, tl], stroke_w, color);
}
