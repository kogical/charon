# Charon brand assets

Vector sources for Charon's mark, logotype, app icons and README banner. All text is outlined so the SVGs render identically everywhere without requiring installed fonts.

## Files

| File | Description |
|---|---|
| `charon-mark.svg` | The mark (stepped hull + checkpoint flag), for both light and dark backgrounds |
| `charon-logotype-on-dark.svg` | Mark + "Charon" in Fraunces Semibold (outlined), for dark backgrounds |
| `charon-logotype-on-light.svg` | Mark + "Charon" in Fraunces Semibold (outlined), for light backgrounds |
| `charon-app-icon-squircle.svg` | App icon on obsidian superellipse (source for Linux/Wayland desktop icons) |
| `charon-app-icon-square.svg` | App icon on obsidian square |
| `charon-banner.svg` | README banner (1280×400) |

Raster PNGs and the Wayland `.desktop` entry are generated into `.cache/icons/` (gitignored) via `just icons` and installed for the current user via `just icons-install`.

## Colours

| Name | Hex |
|---|---|
| Obsidian | `#0d0b11` |
| Bone | `#efe7d8` |
| Gold | `#e8ab45` |
| Gold dark | `#b37a22` |
| Pole | `#a36c1c` |
| Violet | `#7c64ea` |
| Violet light | `#a996ff` |
| Violet dark | `#3e3185` |

## Styx

Brand assets for the Styx benchmark suite live in [`styx/`](styx/README.md).

## Third-party marks in the banner

The banner shows the Chromium, Rust, Roblox, WebAssembly and WebGPU logos to describe what Charon interoperates with. They belong to their respective owners (Google, the Rust Foundation, Roblox Corporation, and the W3C WebAssembly and GPU for the Web groups). Charon is not affiliated with or endorsed by any of them.
