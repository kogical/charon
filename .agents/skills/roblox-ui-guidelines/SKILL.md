---
name: roblox-ui-guidelines
description: >-
  Engine pitfalls and hard rules for Roblox UI in any framework: scaling,
  TextScaled, CanvasGroup and font atlas limits, safe insets, motion timing,
  GuiService accessibility settings, gamepad navigation, touch targets and IAS
  input hints. Use for any Roblox UI work, including screens, HUDs, menus,
  shops, inventories and modals, or when the user reports "blurry text", "blank
  UI on mobile", "jittery layout", "UI under the notch" or "can't navigate with
  a controller".
license: MIT
metadata:
  author: kogical
  version: "1.0.0"
---

# Roblox UI Guidelines

Engine rules and pitfalls that apply to every Roblox screen, whatever you build it with (Fusion, React-lua, Vide or plain instances). This skill is about what breaks, not about visual style.

The pitfalls are engine behavior. The numbers (durations, sizes, scales) are starting points: if the project has its own design system, the user asks for something else, or testing shows a better value, use that. Fusion-specific wiring lives in `roblox-fusion-ui`.

## Engine pitfalls

| Don't | Why it breaks | Do instead |
| :--- | :--- | :--- |
| Use only `Offset`, or only `Scale` | Pure `Offset` overflows phones and looks tiny on 4K. Pure `Scale` shrinks touch targets on phones and stretches on ultrawide. | Use `Scale` to anchor to the viewport, then `UIFlexItem`, `UISizeConstraint` (min and max) and `UIAspectRatioConstraint` to keep sizes usable, plus a viewport-driven `UIScale` on root containers. |
| Set `TextScaled = true` everywhere | Sibling buttons end up with different font sizes, and it ignores `GuiService.PreferredTextSize`. | Use a fixed type scale of 4 to 6 sizes with `UITextSizeConstraint` and `TextTruncate`. Keep `TextScaled` for rare large callouts. |
| Animate `Size` inside a `UIListLayout` or `UIGridLayout` | The layout recalculates every frame and siblings jitter. | Animate `UIScale`, `Position`, `Rotation` or colors. |
| Tween `TextSize` | Every size is rasterized into the shared font atlas, which causes flickering or missing text on mobile, plus sub-pixel jitter. | Animate a `UIScale` on the label or its container. |
| Nest `CanvasGroup`s or resize them at runtime | Exceeding mobile texture memory renders the group blank. Resizing reallocates the texture each time. | Keep `CanvasGroup` sizes fixed, never nest them, avoid full-screen groups, set the `ScreenGui`'s `ZIndexBehavior` to `Sibling`, and set `Visible = false` once `GroupTransparency` reaches `1`. |
| Wrap small static HUD text in a `CanvasGroup` | Lower graphics quality renders the group at reduced resolution, blurring small text. | Use a `CanvasGroup` only when a composite card or modal needs to fade as one unit. |
| Leave `AutoButtonColor = true` on custom buttons | The engine's built-in tint fights your hover and press states. | Set `AutoButtonColor = false` and drive hover and press yourself. |
| Use `ScreenInsets = None` for interactive UI | Buttons end up under notches, the Dynamic Island and the Roblox top bar. | Use `CoreUISafeInsets` for interactive HUDs and menus, `None` only for full-bleed backgrounds and scrims, `DeviceSafeInsets` for non-interactive framing, and `TopbarSafeInsets` with `GuiService.TopbarInset` for widgets aligned to the top bar. |
| Use `TextStrokeTransparency = 0` for outlines | The legacy stroke is hard, black and aliased. | Put a `UIStroke` on the `TextLabel` with partial transparency. |
| Mount every component and toggle pieces inside | Elements leak into the wrong game state and show placeholder data such as `00:00` or `$0`. | Derive one UI mode at the root and mount or hide whole clusters per mode. |
| Hardcode colors and sizes in each screen | Theming, contrast fixes and consistency become manual work. | Keep tokens (colors, type scale, radii, strokes, shadows) in a `StyleSheet` or shared token module. |
| A `TweenService` hover tween script on every button | Dozens of scripts doing what one rule could, each a place for bugs. | `StyleSheet` rules with `:Hover` and `:Press` states and property transitions, unless the UI framework already animates these. |

## Motion

Motion should feel immediate. Slow, floaty or bouncy UI reads as lag.

Starting values:

| Motion | Value |
| :--- | :--- |
| Frequent actions (inventory clicks, tab switches, hotbar swaps, HUD updates) | Instant, or at most `120` ms. Never delay the next input. |
| Entrances and spatial reveals (drawers, popovers, toasts, modals) | `150` to `250` ms, moving from where they came from |
| Exits | `100` to `160` ms, faster than the entrance |
| Entrance scale | From `0.94` to `0.97` up to `1.0`, while fading in. Never from `0`. |
| Press feedback | Scale to `0.96` to `0.97`, release crisply |
| Lists of 20 or more rows | Reveal the container as one unit, or stagger only the first 3 to 5 visible rows (`15` to `25` ms apart) |
| Reduced motion | Short fades (`80` to `120` ms) or instant changes |

- Keep ordinary transitions under `300` ms.
- **Reveal from the trigger.** Tooltips, dropdowns and context menus grow from the edge nearest their trigger (set `AnchorPoint` toward it). Centered modals are the exception.
- **Tooltip timing.** Wait `300` to `400` ms before the first tooltip so sweeping the cursor doesn't flicker them. Once one is open, switch to a sibling's tooltip immediately with no re-animation.
- **Everything is interruptible.** Every animation must retarget smoothly when input is spammed, never snap, freeze or queue. Default to springs (damping `0.85` to `1.0`) or strong ease-out curves (`Quint`, `Expo`, `Quart`, `Cubic` Out). Don't use `EaseIn` for entrances, `Linear` except for progress bars and spinners, or `Elastic` and `Bounce` on ordinary controls.
- **Dragging.** Use `UIDragDetector` (with `DragStyle`, `BoundingUI` and min/max bounds, outside any `UIListLayout`) for sliders and draggable panels. Send expensive state or network updates on `DragEnd`, not every frame.
- **Feedback.** Give confirm, press and error states a quiet sound (see `roblox-audio`) and a light haptic pulse on gamepad and mobile (see `roblox-input`). Keep rapid hover sounds very subtle or silent.

## Accessibility settings

Respect all three `GuiService` preferences and update live when they change:

1. **`PreferredTransparency`**: multiply translucent backgrounds' `BackgroundTransparency` by this value (`0` means fully opaque, `1` means your default).
2. **`PreferredTextSize`** (`Medium`, `Large`, `Larger`, `Largest`): use `AutomaticSize` with `UITextSizeConstraint` so containers grow instead of overflowing.
3. **`ReducedMotionEnabled`**: replace slides, scales and springs with short fades (`80` to `120` ms) or instant changes, and stop looping or ambient motion.

Never use color alone to convey meaning. Pair it with an icon, shape or text for status, rarity, team and errors.

## Cross-platform input

Treat desktop, mobile and console as equal platforms. Don't build for PC and shrink it for phones, and don't rely on the virtual cursor for console.

### Input hints

- Never hardcode `[E]` or guess the device from `TouchEnabled` or `LastInputType`; use `UserInputService.PreferredInput`. Show hints with `InputActionLabel` bound to an IAS `InputAction` (a beta feature at the time of writing), or build them from `InputAction.PreferredBinding`. Either way the glyph follows keyboard, gamepad and touch, including after a rebind or device switch.
- Connect on-screen mobile action buttons with `InputBinding.UIButton`.
- See `roblox-input` for the Input Action System itself.

### Console and gamepad

Console players should never have to drag the virtual cursor through a menu, inventory, shop or settings screen.

- Set `Selectable = true` on every interactive control and `false` on decorative containers.
- Set `NextSelectionUp`, `Down`, `Left` and `Right` explicitly on sidebars, grids and uneven layouts instead of trusting automatic navigation.
- **Trap focus in modals.** Set `SelectionGroup = true` with `SelectionBehavior*` set to `Stop` on open modals and drawers, focus the primary control when one opens, and restore the previous focus when it closes.
- Map shoulder buttons to top-level tabs, `A`/Cross to confirm, `B`/Circle to go back, and the right stick to scroll long lists.
- Provide a focus indicator (`SelectionImageObject` or a high-contrast stroke) that is visible from across a room.
- Inset critical HUD elements and text `5` to `10`% from the screen edges for TV overscan.
- Free-cursor picking is acceptable only for truly continuous 2D selection with no discrete targets, such as placing a pin anywhere on a map. Even then, snap to nearby points of interest.

### Mobile and touch

- Interactive targets are at least `44` to `48` px with at least `8` px between them. Give small icons (a `16` px close button, a slider thumb) a larger invisible hit area, and make a checkbox and its label one target.
- Anything shown on hover must also be reachable by tap, select or long-press.
- Keep the bottom-left and bottom-right corners clear of the virtual thumbstick and jump button.
- Reflow dense desktop layouts into scrolling or tabbed layouts on phones instead of shrinking the text.

### Desktop

- Interactive targets are at least `24` to `32` px, with labels included in the hit area.
- Support hover states, the scroll wheel on lists and sliders, and `Escape` to close modals.

## Escape hatches and pending states

- Every full-screen modal, shop or prompt has a visible close or back button and responds to `Escape` and the gamepad back button.
- If a menu needs the mouse cursor, the menu itself frees the cursor when it opens. Never require a hidden toggle key.
- Disable or mark as pending any purchase, confirm or ready button while its request is in flight, so double clicks cannot fire twice.
