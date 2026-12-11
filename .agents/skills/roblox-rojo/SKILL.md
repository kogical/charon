---
name: roblox-rojo
description: >-
  Working in a Rojo-synced Roblox project (one with a *.project.json file)
  alongside Roblox Studio and the Studio MCP server: running rojo serve without
  blocking, knowing when to wait for the Studio connection, checking sync before
  playtests, and using MCP for playtests and inspection. Use in a Rojo project
  before syncing or playtesting, or when the user says "playtest", "sync to
  Studio", "Rojo isn't connecting" or "my changes aren't showing up".
license: MIT
compatibility: >-
  Requires Rojo and Roblox Studio with the Rojo plugin. Playtesting and
  inspection steps need a Roblox Studio MCP server.
metadata:
  author: kogical
  version: "1.0.0"
---

# Rojo, Roblox Studio and the Studio MCP Server

This applies to projects synced with Rojo (they have a `default.project.json` or another `*.project.json`). For other sync tools (Argon, Studio-only projects), use the same ideas with that tool's commands. If the project has its own instructions for running Rojo, follow those.

## Ground rules

- **Files on disk are the source of truth for code.** Edit Luau in the local files that Rojo syncs. Don't edit scripts through Studio or the Studio MCP server; those edits are lost on the next sync.
- **One Rojo server.** If the project has a script that manages `rojo serve` (a supervisor with health checks and restarts), use it instead of running `rojo serve` by hand. Check before starting a second server on the same port.
- **Report missing connections.** If Rojo or the Studio MCP server is down when you need it, tell the user right away and repeat it in your final message.

## Running `rojo serve`

`rojo serve` runs until it's stopped, so never run it in the foreground of your own shell; you'll hang. Either:

- **Run it in the background** with your environment's background-process support (or `rojo serve > rojo-serve.log 2>&1 &`), note how to stop it, and read the log when something goes wrong; or
- **Ask the user** to run `rojo serve` in a separate terminal and keep it open.

## When to wait for Studio

Only sync-dependent steps need Studio connected. Editing files, type checking and linting don't.

1. **Before a playtest or Studio inspection,** check that `rojo serve` is running. If it isn't, start it as above.
2. **Ask the user to connect.** "Rojo is running; press Connect in the Rojo plugin in Studio and let me know." Agents can't press the button. Keep working on anything that doesn't need sync while you wait.
3. **Check Studio MCP.** List connected Studio instances (for example `list_roblox_studios`). If none are connected, tell the user, but keep going with file work.
4. **Reconnect after restarts.** After any Rojo restart or crash, the plugin needs reconnecting before syncing or playtesting.
5. **If Studio can't be reached** (a headless or cloud session, or the user is away), finish the file work, run the project's checks, and report what still needs a playtest.

## Using the Studio MCP server

- Use it for **playtesting**, **runtime inspection** (console output, instance trees, screenshots) and **Studio-only instances and properties** that don't map well to Rojo files. Tool names vary between versions; look for the equivalent if one named here doesn't exist.
- **Verify sync before playtesting.** Rojo can leave stale scripts behind after files are moved or renamed. Read back the scripts you changed (for example with a `script_read` tool) and compare them with the files on disk.
- **Docs lookup** is covered in `roblox-development`.

## Troubleshooting

**Changes on disk don't appear in Studio.**
The Rojo plugin is disconnected or connected to the wrong port. Check that `rojo serve` is running, then ask the user to reconnect the plugin. If the server restarted, the plugin always needs reconnecting.

**A playtest runs old code after files were moved or renamed.**
Rojo left the old script in place. Compare the script in Studio with the file on disk, and ask the user to delete the stale instance or resync the project.

**`rojo serve` fails with "address already in use".**
Another Rojo server is already on that port, often from an earlier session. Reuse it if it serves the same project; otherwise stop it before starting a new one.

**`rojo serve` fails because a `$path` doesn't exist.**
A folder in the project file (often `Packages` before `wally install`) is missing. Install the packages, or mark the path optional: `"$path": { "optional": "Packages" }`.

**The Studio MCP server lists no Studio instances.**
Studio is closed, the MCP plugin is disabled, or the MCP server started before Studio. Ask the user to open the place and enable the plugin. File work can continue meanwhile, but playtesting and inspection have to wait.
