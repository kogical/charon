# Running and testing the player

Verified: 2026-12-11 · Covers: `crates/charon-player/src`, `scripts/just/secrets.just`, `scripts/just/browser.just`

How to run `charon-player` by hand, drive it with scripted input, and handle the login cookie.

## The player

`charon-player` is stateless: every path and credential is passed in. Run `just player run --help` for all flags. A typical windowed run:

```
just player run --window --cache .cache --cookie-file .secrets/roblosecurity \
    --place 4924922222 --seconds 60 --screenshot .cache/shot.png
```

- `--show-debug` draws the FPS / frame-time / memory HUD.
- `--backend llvm|wasmtime` picks the compiler ([backends](../host/backends.md)).
- `RUST_LOG=charon_host=debug` adds thread, fiber and fetch detail.
- Each run also writes a log to `$XDG_STATE_HOME/com.kogical.charon/logs/`.
- Other subcommands: `latest-version`, `fsindex`, `compat-hash`, `llvm-check`.

Brookhaven (`4924922222`) is a good everyday test game; Styx (`88977160148247`, the recipes' default) needs an age-verified account.

## Scripted input

`--input "<seconds> <action>"` (repeatable) plays input through the same path as the window: `move X Y`, `click X Y [button]`, `key CODE [hold]`, `down CODE`, `up CODE`, `wheel DY`, plus text entry (`type`, `ime`; see `script.rs`). Coordinates are canvas pixels; codes are DOM codes (`KeyW`, `Space`). Code: `crates/charon-player/src/script.rs`. Prefer this over OS-level injection (uinput, ydotool), which would drive the user's real desktop.

## Login cookie (`.ROBLOSECURITY`)

Stored in `.secrets/roblosecurity` (dir `0700`, file `0600`, gitignored).

| Recipe | Does |
|---|---|
| `just secret-from-chrome` | Copy it from the logged-in debug Chrome (`just chrome` first) |
| `just secret-set` | Paste it by hand (hidden input) |
| `just secret-check` | Validate it; prints only the username |

Code reads the file at run time. Never put the value in argv, environment dumps, logs, fixtures or error messages. It gives full account access: prefer a throwaway account, and log out of all sessions on roblox.com if it leaks.

## Debug Chrome

`just chrome` starts Chrome with CDP on port 9222 using `.chrome-debug/profile`, a copy of your Chrome profile (Chrome refuses remote debugging on the default profile). `just inspect [url]` loads a page there and dumps console, network errors and a screenshot. Useful for checking what the real web client does.
