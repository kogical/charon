---
name: modern-roblox-luau
description: >-
  Modern Roblox Luau engineering standards, strict New Type Solver rules, and
  legacy-to-modern API anti-patterns. Use before writing or reviewing any
  .luau script (types, services, helpers, instance lookups).
---

# Modern Roblox & Luau Standards

All Luau code targets `--!strict` with the **New Luau Type Solver** (`LuauSolverV2=true`) and must pass the project's checks (`luau-lsp analyze`, `selene`, `stylua --check`). In charon these run from `just lint` (see `docs/bench/styx-place.md`).

## 1. File Layout Order

Structure every `.luau` module top-to-bottom:

1. `--!strict` on line 1 (`--!native` / `--!optimize 2` only where benchmarked)
2. Roblox services (`const Players = game:GetService("Players")`)
3. Module requires (native string requires only)
4. `export type` and `type` declarations
5. Constants (`const MAX_ITEMS = 4`)
6. Private module state & `const function` helpers (never attached to the returned table)
7. Public module table (`const module = {}`) & public functions
8. `return module`

## 2. Modern Luau Syntax & Naming

- **`const` vs. `local`:** Use `const` for non-reassigned bindings (services, requires, constants, non-reassigned locals, `const module = {}`) and `const function` for private helpers. Reserve `local` for reassigned variables.
- **Native string requires only:** Use `@game/...`, `@self/...`, `./...`, `../...`, never `script.Parent` / `WaitForChild` chains and never custom aliases that Studio cannot resolve natively.
  - Inside a client folder, use `@self/...` from `init.client.luau` and relative `./` / `../` paths between its modules.
- **Naming:**
  - Files/ModuleScripts & Types: `PascalCase` (`FrameRecorder.luau`, `SceneConfig`)
  - Functions/locals: `camelCase`; unused params: `_camelCase`; constants: `UPPER_SNAKE_CASE`
  - **Suffix every yielding function with `Async`** (`loadSceneAsync`) so illegal calls inside synchronous paths (`RenderStepped` handlers) stand out.
  - Prefer small, single-purpose functions; split validation, mutation, and side effects.

## 3. Strict Typing & Safe Casting

- **Signatures:** Explicitly type all parameters and returns on named functions. Omit `: ()` on void function declarations (use `-> ()` only in function type annotations). Omit redundant parameter annotations on inline callbacks when upstream types already infer them.
- **Data modeling:** Reuse `export type` contracts instead of duplicating table shapes. Mark static config fields `read`. Prefer discriminated unions (`{ read kind: "Idle" } | { read kind: "Running", read scene: string }`) and plain data + functions over metatable OOP.
- **No Promise library:** Use native yielding functions returning typed `Result<T, E>` and `task.spawn` / `task.delay` / `task.cancel`.
- **Best-effort concrete casting (no leaked `any`):**
  1. Direct cast when narrowing fails: `value :: ConcreteType`.
  2. Engine/library boundary double-cast with a 1-line comment:
     ```luau
     -- Type boundary: GetAttribute returns unknown; validated above.
     const count = (rawValue :: any) :: number
     ```
  3. Bare `:: any` only for untyped external sinks (with `-- Type boundary:` comment), never in return types or `export type` contracts.

## 4. Legacy Anti-Patterns (Do Not Write X -> Write Y)

| Do NOT write | Write THIS instead |
| :--- | :--- |
| `local x = ...` (unreassigned) / `local function` | `const x = ...` / `const function foo()` |
| `require(game.ReplicatedStorage.Shared.Types)` | `require("@game/ReplicatedStorage/Shared/Types")` / `./` / `@self/` |
| `wait()`, `spawn()`, `delay()` | `task.wait()`, `task.spawn()`, `task.delay()`, `task.cancel()` |
| Deprecated non-`Async` engine methods (`LoadCharacter`, `Teleport`) | `*Async` equivalents (`LoadCharacterAsync`, `TeleportAsync`) |
| `UserInputService.InputBegan` / `ContextActionService` for gameplay | `InputContext` + `InputAction` + `InputActionLabel` |
| `WaitForChild` chains / paranoid nil checks on invariants | `FindFirstChild(...) :: Class` with a direct cast; wait only for instances that genuinely arrive later (replication, streaming) |
| `evaera/promise` | Native Luau yielding functions + `Result<T, E>` + `task.*` |
| 9-slice drop-shadow `ImageLabel` hacks | Roblox `StyleSheet` + native UI shadows/glows |

Benchmark code may call legacy or slow APIs on purpose (for example `BindableEvent` churn in an engine-bridge microbenchmark). Say so in a comment.

## 5. Visuals & Comments

- **Visuals & VFX:** Use `SurfaceAppearance` emissive masks instead of spawning extra `Neon` parts. Pool client VFX in ring buffers instead of `Instance.new()` / `Destroy()` per hit.
- **Comments:** Never write line-by-line narration. Only comment non-obvious engine quirks, deliberate "why" decisions, `-- Type boundary:`, and actionable `-- TODO(scope):`.
