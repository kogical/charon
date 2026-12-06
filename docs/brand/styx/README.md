# Styx brand assets

Vector sources for Styx's mark, logotype, app icons, banners, and Roblox place artwork. The mark is a 32×32 pixel-art stopwatch with the river in its face. All text is outlined paths, so the SVGs render identically without installed fonts.

## Files

| File | Description |
|---|---|
| `styx-mark-on-dark.svg` | The stopwatch mark (carries its own dark face; identical to `-on-light.svg`) |
| `styx-mark-on-light.svg` | The stopwatch mark, named to match the kit |
| `styx-logotype-on-dark.svg` | Mark + "Styx" in Fraunces Semibold (outlined), for dark backgrounds |
| `styx-logotype-on-light.svg` | Mark + "Styx" in Fraunces Semibold (outlined), for light backgrounds |
| `styx-app-icon-square.svg` | Mark on obsidian square |
| `styx-app-icon-rounded.svg` | Mark on obsidian rounded square |
| `styx-app-icon-squircle.svg` | Mark on obsidian superellipse |
| `styx-banner-links.svg` | README and web banner (1280×400) with tagline and links |
| `styx-banner-roblox.svg` | Banner (1280×400) with tagline and no off-platform links (for Roblox) |
| `styx-banner-clean.svg` | Banner (1280×400) with wordmark only |
| `styx-roblox-icon.svg` | Place icon source (exported at 512×512) |
| `styx-roblox-thumbnail.svg` | Place thumbnail source (16:9, exported at 1920×1080) |

## Colours

Shared with Charon's gold and violet.

| Name | Hex | Role |
|---|---|---|
| Obsidian | `#0d0b11` | Background, icon field |
| Night | `#1b1626` | Watch face, mid sky |
| Dusk | `#221b33` | Low sky in scenes |
| Deep | `#30266b` | Deep water |
| Abyss | `#241d52` | Deepest water |
| Bone | `#efe7d8` | Wordmark on dark, hand, ticks, foam |
| Gold | `#e8ab45` | Bezel, crown, hub, lantern |
| Gold light | `#f6d38a` | Coin highlight |
| Gold dark | `#b37a22` | Bezel shade, trim |
| Violet | `#7c64ea` | River |
| Violet light | `#a996ff` | River crest, mono taglines |
| Violet dark | `#3e3185` | Water body |

## Typography

| Role | Family | Weights | Used for |
|---|---|---|---|
| Display | Fraunces (opsz 72, SOFT 0, WONK 0) | 600 | Wordmark, headings |
| Body | IBM Plex Sans | 400, 500 | Body text |
| Mono | JetBrains Mono | 400, 500 | Taglines, links, meta lines |

## Usage notes

- Keep pixel art on its grid: scale raster exports by whole multiples with nearest-neighbour, never smoothing.
- Gold is the instrument (bezel, hand hub, lantern, coin); violet is the river.
- Keep Styx assets neutral: no Roblox logos, no client logos, and no Charon boat.
