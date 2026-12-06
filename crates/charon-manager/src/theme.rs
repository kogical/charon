//! Brand tokens: colours, type and the drafting grid.
//!
//! Dark only. Text, links and hover states stay in the ink greys; the two accents belong to the
//! mechanism (Play, switches, selection marks, focus, readiness) and nothing else.

use std::borrow::Cow;

use gpui::{App, Pixels, Rgba, px, rgb};

/// Page background.
pub(crate) fn canvas() -> Rgba {
    rgb(0x0000_0000)
}
/// Raised panels and grouped surfaces.
pub(crate) fn surface() -> Rgba {
    rgb(0x000b_0e12)
}
/// Subtle lift when hovering an interactive row on a surface.
pub(crate) fn surface_hover() -> Rgba {
    rgb(0x0011_161d)
}
/// Inset areas: fields, the command block.
pub(crate) fn well() -> Rgba {
    rgb(0x0005_0709)
}
/// Hairlines and subtle drafting marks.
pub(crate) fn line() -> Rgba {
    rgb(0x001a_2027)
}
/// Emphasised rules, control outlines, link underlines.
pub(crate) fn line_strong() -> Rgba {
    rgb(0x0035_4250)
}
/// Primary text.
pub(crate) fn ink() -> Rgba {
    rgb(0x00ee_f2f5)
}
/// Secondary text.
pub(crate) fn ink_soft() -> Rgba {
    rgb(0x00a1_aebc)
}
/// Meta text.
pub(crate) fn ink_muted() -> Rgba {
    rgb(0x007d_8d9e)
}
/// Mechanism accent: Play, switches, selection, focus.
pub(crate) fn cobalt() -> Rgba {
    rgb(0x005b_9cf6)
}
/// Second mechanism accent: "ready" marks, confirmations, emblem pip.
pub(crate) fn detent() -> Rgba {
    rgb(0x002d_d4bf)
}
/// Errors. Kept quiet so it doesn't read as a third brand accent.
pub(crate) fn fault() -> Rgba {
    rgb(0x00f2_8b82)
}

/// Linear mix of two colours; `t = 0` is `a`.
pub(crate) fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let l = |x: f32, y: f32| x + (y - x) * t;
    Rgba {
        r: l(a.r, b.r),
        g: l(a.g, b.g),
        b: l(a.b, b.b),
        a: l(a.a, b.a),
    }
}

/// Headings. Only the semibold static cut is bundled, so pair it with `FontWeight::SEMIBOLD`.
pub(crate) const DISPLAY: &str = "Fraunces 72pt";
/// Everything else.
pub(crate) const SANS: &str = "IBM Plex Sans";
/// Build ids, flag names, the command line, meta lines.
pub(crate) const MONO: &str = "JetBrains Mono";

/// The drafting grid rhythm.
pub(crate) const GRID: Pixels = px(32.);

/// Registers the bundled fonts (all SIL OFL 1.1; licences sit next to them).
pub(crate) fn load_fonts(cx: &App) -> anyhow::Result<()> {
    macro_rules! font {
        ($file:literal) => {
            Cow::Borrowed(include_bytes!(concat!("../assets/fonts/", $file)).as_slice())
        };
    }
    cx.text_system().add_fonts(vec![
        font!("Fraunces72pt-SemiBold.ttf"),
        font!("IBMPlexSans-Regular.ttf"),
        font!("IBMPlexSans-Medium.ttf"),
        font!("IBMPlexSans-SemiBold.ttf"),
        font!("JetBrainsMono-Regular.ttf"),
        font!("JetBrainsMono-Medium.ttf"),
    ])
}
