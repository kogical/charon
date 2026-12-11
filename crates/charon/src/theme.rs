//! Charon brand tokens: Obsidian / Bone / Violet / Gold palette, bundled fonts, and vector
//! brand assets (`assets/brand/`).

use std::borrow::Cow;

use gpui::{App, AssetSource, Rgba, SharedString, rgb};

/// Embedded path for Charon's mark (`assets/brand/charon-mark.svg`).
pub(crate) const BRAND_MARK_PATH: &str = "brand/charon-mark.svg";
/// Embedded path for Charon's illustrated hero banner (`assets/brand/charon-banner.svg`).
pub(crate) const BRAND_BANNER_PATH: &str = "brand/charon-banner.svg";

/// Embedded brand SVGs served directly from `assets/brand/` to GPUI's image/SVG renderer.
#[derive(Debug, Default)]
pub(crate) struct BrandAssets;

impl AssetSource for BrandAssets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let bytes = match path {
            BRAND_MARK_PATH => {
                Some(include_bytes!("../../../assets/brand/charon-mark.svg").as_slice())
            }
            BRAND_BANNER_PATH => {
                Some(include_bytes!("../../../assets/brand/charon-banner.svg").as_slice())
            }
            _ => None,
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        if path.is_empty() || path == "brand" {
            Ok(vec![BRAND_MARK_PATH.into(), BRAND_BANNER_PATH.into()])
        } else {
            Ok(Vec::new())
        }
    }
}

// --- Surfaces (Stitch Charon Desktop Design System) -----------------------------------------

/// Main application canvas — `surface` (`#050507`).
pub(crate) fn canvas() -> Rgba {
    rgb(0x0005_0507)
}
/// Inset wells, inputs, wafer box, command block, account trigger — `surface-container-lowest` (`#020203`).
pub(crate) fn well() -> Rgba {
    rgb(0x0002_0203)
}
/// Topbar and left navigation rail — `surface-container-low` (`#09090c`).
pub(crate) fn surface_low() -> Rgba {
    rgb(0x0009_090c)
}
/// Secondary buttons, chips, flag pills, popovers — `surface-container` (`#0e0e13`).
pub(crate) fn surface() -> Rgba {
    rgb(0x000e_0e13)
}
/// Active sidebar item, button hover, pending wafer cells — `surface-container-high` (`#15151c`).
pub(crate) fn surface_high() -> Rgba {
    rgb(0x0015_151c)
}
/// Off toggle track, active progress track — `surface-container-highest` (`#1d1d26`).
pub(crate) fn surface_highest() -> Rgba {
    rgb(0x001d_1d26)
}

// --- Outlines -------------------------------------------------------------------------------

/// 1px structural hairlines & dividers — `outline-variant` (`#1f1e28`).
pub(crate) fn line() -> Rgba {
    rgb(0x001f_1e28)
}
/// Emphasised control borders, inactive icons, muted hints — `outline` (`#7f778d`).
pub(crate) fn outline() -> Rgba {
    rgb(0x007f_778d)
}

// --- Ink (Typography) -----------------------------------------------------------------------

/// Primary text — Bone / `on-surface` (`#efe7d8`).
pub(crate) fn ink() -> Rgba {
    rgb(0x00ef_e7d8)
}
/// Secondary text — `on-surface-variant` (`#aba298`).
pub(crate) fn ink_soft() -> Rgba {
    rgb(0x00ab_a298)
}
/// High-contrast dark ink on Violet primary controls & active toggle knobs — `on-primary` (`#0d0d0d`).
pub(crate) fn on_primary() -> Rgba {
    rgb(0x000d_0d0d)
}

// --- Brand Accents --------------------------------------------------------------------------

/// Primary accent / active mechanism — Violet / `primary` (`#7c64ea`).
pub(crate) fn violet() -> Rgba {
    rgb(0x007c_64ea)
}
/// Bright Violet highlight — `primary-container` / `secondary` (`#a996ff`).
pub(crate) fn violet_light() -> Rgba {
    rgb(0x00a9_96ff)
}
/// Deep Violet for cached / reused artifacts — `secondary-container` (`#3e3185`).
pub(crate) fn violet_dark() -> Rgba {
    rgb(0x003e_3185)
}
/// Secondary highlight / step numbers / setup badges — Gold / `tertiary` (`#e8ab45`).
pub(crate) fn gold() -> Rgba {
    rgb(0x00e8_ab45)
}
/// Deep Gold (`#b37a22`).
pub(crate) fn gold_dark() -> Rgba {
    rgb(0x00b3_7a22)
}
/// Soft coral-red for errors — `error` (`#f28b82`).
pub(crate) fn fault() -> Rgba {
    rgb(0x00f2_8b82)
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
