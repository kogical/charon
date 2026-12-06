---
name: rojo-studio-workflow
description: >-
  Rojo project layout, building and syncing a place, and verifying the synced
  result in Roblox Studio. Use when changing a Rojo project file, syncing to
  Studio, playtesting, or publishing a place built from local files.
---

# Rojo & Studio Workflow

**Hard boundaries:**
- Local files are the single source of truth. Never edit scripts in Studio; edit the files Rojo syncs.
- Anything Rojo can express (instances, properties, attributes) goes in the project file, not in a hand-edited place.
- Studio-only settings that Rojo cannot set (game settings such as max players or HTTP access) are documented as a checklist next to the project, and re-checked before every publish.

## 1. Building and syncing

1. `rojo build <project>.project.json -o <place>.rbxl` produces a place file from disk. Use it for CI checks and for publishing a clean build.
2. `rojo serve <project>.project.json` serves the project for live sync. After starting (or restarting) it, the user must press Connect in the Rojo plugin in Studio; an agent cannot click it, so ask and wait.
3. `rojo sourcemap <project>.project.json -o sourcemap.json` writes the instance tree for `luau-lsp`, which needs it to resolve string requires. Regenerate it whenever files are added, moved or renamed.
4. **Pre-playtest sync check:** Rojo can leave stale scripts after file moves or renames. Before trusting a playtest, confirm the synced script `Source` matches disk (or rebuild from scratch with `rojo build`).

## 2. Project file rules

- One `$path` per source folder (`src/server`, `src/client`, `src/shared`); `init.server.luau` / `init.client.luau` turn a folder into a script whose children are its modules.
- Set service properties (`Workspace`, `Lighting`, `Players`, `SoundService`) with `$properties` so a fresh build reproduces the place.
- Properties Rojo does not know, or that are not serialised, must be set at runtime or listed in the Studio checklist.

## 3. Studio usage & docs lookup

- Use Studio for playtesting, runtime inspection, and Studio-only settings that don't map cleanly to Rojo.
- Check the Roblox Creator documentation for an API before guessing its behaviour, especially security levels (some `Stats` and `Lighting` members are not readable or writable from game scripts) and client/server restrictions.

## 4. Procedural content & asset hygiene

- Prefer content built from code (parts, terrain, `EditableMesh`) when it must be reproducible and auditable; seed every random choice.
- Any inserted Creator Store asset must be stripped of unknown scripts, stray `Weld`s and oversized textures before it is committed.
