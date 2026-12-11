---
name: roblox-modern-luau
description: >-
  Coding standards for modern Roblox Luau: --!strict with the New Type Solver,
  const bindings, native string requires, safe casting, Result types, and legacy
  APIs with their modern replacements. Use when writing, refactoring or
  reviewing any .luau file in a Roblox project, or when the user asks to
  "modernize this script", "fix type errors", "make this strict" or "clean up
  this module".
license: MIT
compatibility: >-
  Roblox projects written in Luau with luau-lsp and the New Type Solver
  (LuauSolverV2).
metadata:
  author: kogical
  version: "1.0.0"
---

# Modern Roblox Luau

Write new code as `--!strict` under the New Luau Type Solver (`LuauSolverV2`). If the project has a check script or CI linting (`luau-lsp analyze`, `selene`, `stylua`), run it after every change and fix all errors before finishing.

These are defaults that fill gaps. In an existing project, its own conventions win: syntax, require style, naming, libraries and type-checking mode. Don't switch a nonstrict project to strict, or rewrite working code into this style, without asking. If the user asks for something else or the current docs show a better way, follow that.

## File layout

Order every module top to bottom:

1. `--!strict` on line 1. Add `--!native` or `--!optimize 2` only where a benchmark justifies it.
2. Roblox services: `const Players = game:GetService("Players")`
3. Requires (native string requires only)
4. `export type` and `type` declarations
5. Top-level constants: `const MAX_PARTY_SIZE = 4`
6. Private state and `const function` helpers (not attached to the returned table)
7. The public module table (`const module = {}`) and its functions
8. `return module`

## Syntax and naming

- **`const` over `local`.** Use `const` for every binding that is never reassigned: services, requires, constants, the module table, and ordinary locals inside functions. Use `const function` for private helpers. Use `local` only for variables that are reassigned. `const` says a binding won't be reassigned; it does not make it a constant in the naming sense (see below). `const` is new syntax: if the project's luau-lsp, StyLua or selene version can't parse it, or the project uses `local` throughout, keep using `local`.
- **Native string requires.** Use `@game/...`, `@self/...`, `./...` and `../...` instead of `script.Parent` chains. Don't invent new `.luaurc` aliases (`@shared`, `@packages`); if the project already uses aliases that its tooling resolves, keep using them.
- **Names:**
  - Files, ModuleScripts and types: `PascalCase` (`PlayerDataService.luau`, `EnemyConfig`)
  - Functions and locals: `camelCase`, including `const` locals inside functions (`const target = ...`). Unused parameters: `_camelCase`.
  - **Top-level constants** only: `UPPER_SNAKE_CASE` for fixed configuration values declared at module scope (`const MAX_PARTY_SIZE = 4`, `const RESPAWN_DELAY = 5`). Services, requires and the module table are top-level `const` bindings too, but keep their usual `PascalCase` or `camelCase` names.
  - Suffix every function that can yield with `Async` (`loadProfileAsync`, `teleportPartyAsync`). This makes an illegal yield inside a synchronous context, such as a simulation step or a reactive UI computation, visible at the call site.
- Keep functions small and single-purpose. Separate validation, mutation and side effects.

## Types and casting

- **Signatures.** Annotate every parameter and return type on named functions. Leave out `: ()` on functions that return nothing; `-> ()` belongs only in function *type* annotations. Leave out parameter annotations on inline callbacks when the surrounding type already infers them.
- **Data modeling.** Reuse `export type` contracts instead of repeating table shapes. Mark config fields `read`. Prefer discriminated unions (`{ read kind: "Idle" } | { read kind: "Chasing", read targetId: number }`) and plain data plus functions over metatable classes.
- **Errors without a Promise library.** Write plain yielding functions that return a typed `Result<T, E>`, and use `task.spawn`, `task.delay` and `task.cancel` for concurrency.
- **Casting.** Never let `any` leak into public types.
  1. When narrowing fails, cast directly: `value :: ConcreteType`.
  2. At an engine or library boundary, double-cast and say why in one line:
     ```luau
     -- Type boundary: GetAttribute returns unknown; checked with typeof above.
     const itemId = (rawValue :: any) :: number
     ```
  3. A bare `:: any` is acceptable only when passing into an untyped external sink, with a `-- Type boundary:` comment. Never use it in a return type or an `export type`.

## Legacy patterns and their replacements

Apply these to code you write or are asked to change. Libraries named below are defaults: if the project already uses an alternative (Janitor or Maid for cleanup, GoodSignal, a different networking library), follow the project and don't migrate without asking.

| Instead of | Write |
| :--- | :--- |
| `local x = ...` that is never reassigned, `local function` | `const x = ...`, `const function foo()` |
| `require(game.ReplicatedStorage.Shared.Types)` | `require("@game/ReplicatedStorage/Shared/Types")`, `./`, `@self/` |
| `wait()`, `spawn()`, `delay()` | `task.wait()`, `task.spawn()`, `task.delay()`, `task.cancel()` |
| Deprecated non-`Async` engine methods (`LoadCharacter`, `Teleport`) | The `*Async` versions (`LoadCharacterAsync`, `TeleportAsync`) |
| `player.UserId` to identify players in new code | `player.User` (a `User` value) and `player.User.Id`. Engine APIs that take a user ID also accept a `User`; `User:ToString()` and `User.fromString()` round-trip it for storage. **Never change existing data store keys** from `UserId` to `User.Id`: the IDs differ, so players would lose their saved data. See `roblox-development`. |
| `UserInputService.InputBegan` or `ContextActionService` for gameplay input | The Input Action System (see `roblox-input`) |
| `Humanoid.WalkSpeed` / `JumpPower` tweaks or `ChangeState()` hacks, in a game that uses the Character Controller Library | CCL abilities (see `roblox-character-controller`). Without CCL, `Humanoid` properties are fine. |
| `BodyVelocity` and other legacy body movers | Constraint-based movers (`LinearVelocity`, `AlignPosition`, `AlignOrientation`) |
| Editing `Motor6D` `C0`/`C1`, `IsA("Motor6D")` checks, moving rig attachments for poses | `AnimationConstraint` joints, `Transform` and `IKControl` (see `roblox-character-controller`) |
| Hand-managed `AnimationTrack` state machines for complex characters | Animation Graphs (see `roblox-character-controller`) |
| `Sound`, `SoundGroup`, `SoundEffect` in new code | The Audio API (see `roblox-audio`) |
| `ObjectValue` links between entities | `InstanceHandle` attributes, or compact numeric IDs sent over the network |
| `RemoteEvent` with unvalidated, hand-built table payloads | Typed, validated payloads; a schema-generated layer such as Blink if the project uses one (see `roblox-blink`) |
| `BindableEvent` for module-to-module events | A typed signal library such as LemonSignal |
| A manual `PlayerAdded` connection plus a `GetPlayers()` loop | One `observePlayers(callback)` helper that covers existing and future players and gives each player a cleanup scope |
| Manual `:Disconnect()` bookkeeping | A cleanup container such as Trove |
| Long `WaitForChild` chains, or `WaitForChild` and `nil` checks on children that are always there | A direct lookup, or a path helper such as Tree: `Tree.Find(root, "A/B", "BasePart") :: BasePart`. Keep `WaitForChild` (or `Tree.Await`) for instances that can genuinely arrive late: created at runtime, replicated after your script starts, or streamed in. See `roblox-replication` for what is guaranteed to exist when. |
| Flat attribute names (`DashCooldown`) | Dot-namespaced names (`Combat.DashCooldown`, `Inventory.SlotCount`), unless the project already uses flat names |
| Per-object colors and fonts, `TweenService` hover tweens on every button | `StyleSheet` rules and transitions (see `roblox-ui-guidelines`) |

## Effects

- **Pooling.** Reuse client effects (sparks, debris, shells) from a fixed-size pool instead of calling `Instance.new()` and `Destroy()` on every hit.
- **Glow on meshes.** For mesh assets, `SurfaceAppearance` emissive maps cost fewer instances than extra `Neon` parts. `Neon` on plain parts (obby kill bricks, signs) is fine.

## Comments

Do not narrate code line by line. Comment only non-obvious engine behavior, the reason behind a deliberate decision, type boundaries (`-- Type boundary:`), and actionable `-- TODO(scope):` notes.

## Examples

- [references/modern-luau-types.luau](references/modern-luau-types.luau): `read` fields, discriminated unions, `Result<T, E>`, boundary casts
- [references/server-service.luau](references/server-service.luau): a server module with a per-player cleanup scope, a typed signal and path lookups
