//! Charon brand tokens: Obsidian / Bone / Violet / Gold palette, bundled fonts, and vector
//! brand assets (`docs/brand/`).

use std::borrow::Cow;

use gpui::{App, AssetSource, Pixels, Rgba, SharedString, px, rgb};

/// Embedded path for Charon's mark (`docs/brand/charon-mark.svg`).
pub(crate) const BRAND_MARK_PATH: &str = "brand/charon-mark.svg";
/// Embedded path for Charon's dark-background logotype (`docs/brand/charon-logotype-on-dark.svg`).
pub(crate) const BRAND_LOGOTYPE_PATH: &str = "brand/charon-logotype-on-dark.svg";

/// Embedded brand SVGs served directly from `docs/brand/` to GPUI's image/SVG renderer.
#[derive(Debug, Default)]
pub(crate) struct BrandAssets;

impl AssetSource for BrandAssets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let bytes = match path {
            BRAND_MARK_PATH => {
                Some(include_bytes!("../../../docs/brand/charon-mark.svg").as_slice())
            }
            BRAND_LOGOTYPE_PATH => {
                Some(include_bytes!("../../../docs/brand/charon-logotype-on-dark.svg").as_slice())
            }
            _ => None,
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        if path.is_empty() || path == "brand" {
            Ok(vec![BRAND_MARK_PATH.into(), BRAND_LOGOTYPE_PATH.into()])
        } else {
            Ok(Vec::new())
        }
    }
}

/// Page background — Obsidian (`#0d0b11`).
pub(crate) fn canvas() -> Rgba {
    rgb(0x000d_0b11)
}
/// Raised panels and grouped surfaces — stepped obsidian.
pub(crate) fn surface() -> Rgba {
    rgb(0x0015_121c)
}
/// Subtle lift when hovering an interactive row on a surface.
pub(crate) fn surface_hover() -> Rgba {
    rgb(0x001d_1827)
}
/// Inset areas: fields, the visualizer well, the command block.
pub(crate) fn well() -> Rgba {
    rgb(0x0008_070b)
}
/// Hairlines and subtle drafting marks.
pub(crate) fn line() -> Rgba {
    rgb(0x0024_1f30)
}
/// Emphasised rules, control outlines, link underlines.
pub(crate) fn line_strong() -> Rgba {
    rgb(0x003a_324d)
}
/// Primary text — Bone (`#efe7d8`).
pub(crate) fn ink() -> Rgba {
    rgb(0x00ef_e7d8)
}
/// Secondary text — muted warm bone.
pub(crate) fn ink_soft() -> Rgba {
    rgb(0x00b5_ab9a)
}
/// Meta / tertiary text — quiet warm bone.
pub(crate) fn ink_muted() -> Rgba {
    rgb(0x007c_7468)
}
/// Primary accent / active mechanism — Violet (`#7c64ea`).
pub(crate) fn violet() -> Rgba {
    rgb(0x007c_64ea)
}
/// Bright Violet highlight (`#a996ff`).
pub(crate) fn violet_light() -> Rgba {
    rgb(0x00a9_96ff)
}
/// Deep Violet for cached / reused artifacts (`#3e3185`).
pub(crate) fn violet_dark() -> Rgba {
    rgb(0x003e_3185)
}
/// High-contrast bone-white ink on Violet primary controls.
pub(crate) fn on_accent() -> Rgba {
    rgb(0x00fa_f6ee)
}
/// Secondary highlight / checkpoint / completion glint — Gold (`#e8ab45`).
pub(crate) fn gold() -> Rgba {
    rgb(0x00e8_ab45)
}
/// Deep Gold (`#b37a22`).
pub(crate) fn gold_dark() -> Rgba {
    rgb(0x00b3_7a22)
}
/// Quiet coral-red for errors.
pub(crate) fn fault() -> Rgba {
    rgb(0x00e8_7a7a)
}

/// Linear mix of two colours; `t = 0` is `a`.
pub(crate) fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0., 1.);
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
