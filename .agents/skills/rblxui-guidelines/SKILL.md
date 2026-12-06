---
name: rblxui-guidelines
description: >-
  General framework-agnostic Roblox UI engineering guidelines, motion craft,
  rendering limits (CanvasGroup, font atlas), scaling fundamentals, GuiService
  accessibility, and critical "do not do" pitfalls. Use for any Roblox UI work.
---

# Roblox UI General Guidelines & Things Not To Do

Core Roblox UI engine rules, tactile motion fundamentals, and rendering pitfalls that apply across every screen and HUD. Purely framework-agnostic—apply these regardless of how UI instances are authored.

## 1. Engine-Level "Do Not Do" Rules

| Do NOT Do This | Why It Breaks on Roblox | Do This Instead |
| :--- | :--- | :--- |
| **Pure `Offset` or pure `Scale` everywhere** | Pure `Offset` overflows phones and shrinks to ants on 4K; pure `Scale` crushes touch targets on phones and stretches on ultrawide | Hybrid model: `Scale` for viewport anchoring, `UIFlexItem` + `UISizeConstraint` (min/max) + `UIAspectRatioConstraint` for ergonomics, and viewport-driven `UIScale` on root containers |
| **Blanket `TextScaled = true`** | Sibling buttons render at random font sizes and silently bypass `GuiService.PreferredTextSize` accessibility | Fixed standardized type scale (`4–6` sizes) + `UITextSizeConstraint` + `TextTruncate`; reserve `TextScaled` for rare hero callouts |
| **Animating `Size` inside `UIListLayout`/`UIGridLayout`** | Forces per-frame layout recalculations and causes visible sibling jitter/shaking | Animate `UIScale`, `Position`, `Rotation`, or `BackgroundColor3` instead |
| **Continuously tweening `TextSize`** | Floods Roblox's shared GPU font atlas (causing mobile text flicker/disappearance) and subpixel jitter | Animate a child `UIScale` on the container or label |
| **Nesting `CanvasGroup` or resizing it dynamically** | Exceeding mobile texture memory triggers the **blank texture bug**; resizing forces constant texture reallocation | Keep `CanvasGroup` sizes static, never nest them, avoid full-screen groups, set ancestor `ZIndexBehavior = Enum.ZIndexBehavior.Sibling`, and set `Visible = false` once faded to `GroupTransparency = 1` |
| **Wrapping crisp static HUD text in `CanvasGroup`** | Lower graphics settings downscale `CanvasGroup` resolution, blurring small text | Only use `CanvasGroup` when you genuinely need unified `GroupTransparency` fading on a composite card/modal |
| **Leaving `AutoButtonColor = true` on custom buttons** | Roblox's built-in tinting fights custom hover/press feedback | Set `AutoButtonColor = false` and drive hover/press states deliberately |
| **Using `ScreenInsets = None` for interactive HUDs** | Buttons collide with mobile notches, dynamic islands, and the Roblox Topbar | Use `Enum.ScreenInsets.CoreUISafeInsets` for interactive HUDs/menus; reserve `None` for full-bleed backdrops/scrims, `DeviceSafeInsets` for non-interactive framing, and `TopbarSafeInsets` + `GuiService.TopbarInset` for topbar-aligned widgets |
| **Boxing HUD text to make it readable** | Turns the HUD into a stack of cards over the game | `UIStroke` on the `TextLabel` itself (`Thickness 1–1.5`, ink color, `Transparency 0.5–0.7`) + full-width low-opacity edge gradients (`Frame` + `UIGradient` transparency ramp) at the top/bottom of the screen |
| **`TextStrokeTransparency = 0` outlines** | Hard black legacy stroke looks cheap and aliased | `UIStroke` on text with partial transparency |
| **Mounting every component always and toggling bits inside** | Elements leak into the wrong game state and show placeholder data | Gate whole clusters on a single computed UI mode at the root |
| **Hardcoding styling in individual screens** | Makes theming, contrast fixes, and consistency maintenance painful | Centralize tokens (colors, type scale, radii, borders, shadows) in a `StyleSheet` / shared token layer |

## 2. Motion & Tactile Micro-Interaction Rules

Great UI motion feels immediate and physical—never floaty, bouncy, or slow.

- **Motion Triage (Know When *Not* to Animate):**
  - *High-frequency actions* (rapid inventory clicks, tab switches, hotbar swaps, HUD ticks): **Instant or micro-snappy (`0–120ms`)**. Never delay the next input.
  - *Spatial reveals* (drawers, popovers, toasts, modals): **Purposeful (`150–250ms`)** showing spatial origin.
  - *Long lists (20+ rows):* Never stagger-fade every row. Reveal the container as one unit or cap stagger to the first `3–5` visible items (`15–25ms` step).
- **Never Animate from `scale(0)`:** Enter popovers, tooltips, cards, and modals from **`0.92–0.97` scale** + opacity (`UIScale` + `CanvasGroup.GroupTransparency`), never from `0`.
- **Tactile Press Feedback:** Depress interactive buttons to **`0.96–0.97` scale** on press-down and release crisply on press-up.
- **Origin-Anchored Reveals:** Tooltips, dropdowns, and context menus expand from their trigger's edge/corner (`AnchorPoint` toward the trigger), not from center (screen-centered modals exempt).
- **Tooltip Group Timing:** Apply **`300–400ms`** initial hover delay to prevent sweep-by flicker; once a tooltip is open, sibling tooltips switch with **`0ms` delay and no re-animation**.
- **Asymmetric Enter / Exit & Hard Ceiling:** Entrances `180–250ms`; exits faster and quieter (`100–160ms`). Standard UI transitions must stay **under `300ms`**.
- **Interruptibility (Non-Negotiable):** Every animation must smoothly retarget mid-flight on rapid hover/toggle spam—never snap, freeze, or queue stale animations. Physics-based springs (`damping 0.85–1.0`) or strong deceleration curves (`Quint`/`Expo`/`Quart`/`Cubic` Out) are the default; **ban** `EaseIn` entrances, **ban** `Linear` (except continuous progress/spinners), and **ban** `Elastic`/`Bounce` slop on ordinary buttons.
- **Direct Manipulation (`UIDragDetector`):** Use `UIDragDetector` (`DragStyle`, `BoundingUI`, min/max bounds, decoupled from `UIListLayout`) for 1:1 sliders and draggable panels; commit expensive state/network updates on `DragEnd`.
- **Subtle Audio & Haptics:** Pair key confirm/press/error states with quiet, pitch-varied UI audio and light `HapticEffect` pulses on console/mobile. Keep rapid grid hovers ultra-subtle or silent.

## 3. Roblox `GuiService` Accessibility Baselines

Always wire these three player preferences into every UI system:

1. **`GuiService.PreferredTransparency`:** Multiply translucent panel `BackgroundTransparency` by `PreferredTransparency` (`0` = opaque, `1` = default) and update live when it changes.
2. **`GuiService.PreferredTextSize` (`Medium` / `Large` / `Larger` / `Largest`):** Use `AutomaticSize` + `UITextSizeConstraint` so containers expand cleanly without overflowing.
3. **`GuiService.ReducedMotionEnabled`:** When `true`, downgrade spatial slides/scales/springs to quick opacity fades (`80–120ms`) or instant snaps (`0ms`), and halt ambient/looping UI motion.
