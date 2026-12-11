//! Desktop-parity graphics `FFlag` overrides.
//!
//! The web client ships tuned for phones and low-end laptops: it forces the mobile frame-rate
//! profile and downscales the framebuffer. charon runs natively on WebGPU, so by default it
//! turns those off. Each [`GraphicsOverride`] is one user-facing switch that may set several
//! flags. None of them touch FPS caps or visual quality settings.

/// One switchable group of `FFlag` overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphicsOverride {
    /// Stable id, used in saved settings.
    pub id: &'static str,
    /// Short name shown in UIs.
    pub label: &'static str,
    /// What turning the override on changes, in plain words.
    pub description: &'static str,
    /// The flags set (`KEY`, `VALUE`) when the override is on.
    pub flags: &'static [(&'static str, &'static str)],
}

/// Every graphics override charon applies by default.
pub const GRAPHICS_OVERRIDES: &[GraphicsOverride] = &[
    GraphicsOverride {
        id: "desktop-frame-profile",
        label: "Desktop frame-rate profile",
        description: "Stops the client from forcing the mobile FrameRateManager profile.",
        flags: &[("FFlagFRMWebUseMobileFrameRateProfile", "False")],
    },
    GraphicsOverride {
        id: "full-quality-level",
        label: "Full quality levels",
        description: "Removes the moderate quality-level cap so graphics can go to the top level.",
        flags: &[("FFlagFRMDrawModerateQLProfile", "False")],
    },
    GraphicsOverride {
        id: "native-resolution",
        label: "Native resolution",
        description: "Turns off dynamic resolution scaling, which renders at a lower resolution and stretches it.",
        flags: &[
            ("FFlagRenderDynamicResolutionScale12", "False"),
            ("FFlagAutomaticDRS5", "False"),
            ("FIntAutomaticDRSHundredthPercent", "0"),
        ],
    },
    GraphicsOverride {
        id: "no-webgl-fallbacks",
        label: "Skip WebGL fallbacks",
        description: "Disables the WebGL compatibility render paths; charon renders through native WebGPU.",
        flags: &[("FFlagRenderWebGLWasmCompatibilityFallbacks", "False")],
    },
    GraphicsOverride {
        id: "desktop-cpu-paths",
        label: "Desktop CPU paths",
        description: "Stops treating every PC as a low-core device: culling runs as jobs off the main thread and occlusion culling stays on.",
        flags: &[
            ("FFlagRenderFrustumQueriesOnMainThreadLowCore", "False"),
            ("FFlagRenderShadowCullJobInlineLowCore", "False"),
            ("FFlagRenderDisableSwoccOnLowCoreDevices", "False"),
        ],
    },
];

/// Looks up an override by [`GraphicsOverride::id`].
#[must_use]
pub fn graphics_override(id: &str) -> Option<&'static GraphicsOverride> {
    GRAPHICS_OVERRIDES.iter().find(|o| o.id == id)
}

/// All flags of every override, in order.
pub fn all_graphics_flags() -> impl Iterator<Item = (&'static str, &'static str)> {
    GRAPHICS_OVERRIDES
        .iter()
        .flat_map(|o| o.flags.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique() {
        for (i, a) in GRAPHICS_OVERRIDES.iter().enumerate() {
            assert!(GRAPHICS_OVERRIDES[i + 1..].iter().all(|b| b.id != a.id));
        }
    }

    #[test]
    fn every_override_has_flags() {
        for o in GRAPHICS_OVERRIDES {
            assert!(!o.flags.is_empty(), "{} sets nothing", o.id);
            assert_eq!(graphics_override(o.id).map(|f| f.id), Some(o.id));
        }
        assert_eq!(
            all_graphics_flags().count(),
            GRAPHICS_OVERRIDES
                .iter()
                .map(|o| o.flags.len())
                .sum::<usize>()
        );
    }
}
