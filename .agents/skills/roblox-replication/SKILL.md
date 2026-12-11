---
name: roblox-replication
description: >-
  What exists where and when in a Roblox game: client load order (ReplicatedFirst,
  game.Loaded, then PlayerScripts), what is safe to index directly versus what
  can arrive late, which containers replicate and in which direction, where
  scripts run, streaming, and event ordering. Use when writing client code that
  reads instances, when deciding whether WaitForChild is needed, or when the
  user reports "infinite yield possible", nil instances on the client, or code
  that works in Studio but not live.
license: MIT
metadata:
  author: kogical
  version: "1.0.0"
---

# Roblox Replication

Two opposite mistakes come from not knowing replication order. Putting `WaitForChild` on everything hides real bugs and stalls scripts forever on typos. Indexing directly at the wrong time fails only on slow connections, so it passes in Studio and breaks live. Know the guarantees and wait only where they end.

These are defaults that fill gaps. If the project handles loading differently (a loading screen that waits for everything, a framework with its own startup order), follow it, and check the current docs when in doubt.

## Client load order

The engine guarantees this order on join:

1. The client receives `ReplicatedFirst`.
2. Client scripts in `ReplicatedFirst` run. They can index `ReplicatedFirst` directly, but **nothing else is guaranteed to exist yet**.
3. The rest of the game loads.
4. `game.Loaded` fires and `game:IsLoaded()` becomes true.
5. Scripts in `PlayerScripts` (copied from `StarterPlayerScripts`) and client `Script`s in `ReplicatedStorage` run. **The initial contents of `ReplicatedStorage` are present**; index them directly.
6. The character spawns.
7. Scripts copied from `StarterCharacterScripts` run inside the character.

On the server, everything saved in the place exists before any script runs.

## Wait, or index directly?

| Situation | Do |
| :--- | :--- |
| Server script reading anything saved in the place | Index directly |
| `PlayerScripts` code reading `ReplicatedStorage` content that was saved in the place | Index directly, or `require` with a path. No `WaitForChild`. |
| `ReplicatedFirst` code reading anything outside `ReplicatedFirst` | Move what it needs into `ReplicatedFirst`, or wait for `game.Loaded` first |
| A module reaching its own children | Index directly (or `@self/...` requires) |
| Instances the server creates or parents at runtime (`leaderstats`, spawned items, folders made in a script) | `WaitForChild` with a sensible timeout, or listen with `ChildAdded` |
| Anything in `Workspace` with `StreamingEnabled` on | Assume it may be missing or disappear. Wait, listen, or use `ModelStreamingMode` (below). |
| The character's parts on the client | Get the character from `CharacterAdded` (it fires before the character is parented to `Workspace`), then `WaitForChild` for the parts you need. Accessories arrive later; use `CharacterAppearanceLoaded` or `ChildAdded`. |
| `PlayerGui` contents | They're copied from `StarterGui` after join and on each respawn (if `ResetOnSpawn` is on). Wait for them, or create UI from code. |

**Smells:**

- `WaitForChild` on `game:GetService(...)` results, or on content saved in `ReplicatedStorage` from `PlayerScripts`.
- A chain of five `WaitForChild` calls to reach one object. Wait for the one ancestor that can arrive late, then index.
- `WaitForChild` with no timeout on something that might never exist, which hangs silently.
- `task.wait(1)` "to let things load". Wait for the actual thing, or the event that signals it.

## Direction and visibility

| Container | Replicates |
| :--- | :--- |
| `ReplicatedFirst` | Server to every client, once, first |
| `ReplicatedStorage` | Server to every client |
| `Workspace` | Server to every client (subject to streaming) |
| `ServerScriptService`, `ServerStorage` | Never to clients |
| `StarterGui`, `StarterPack`, `StarterPlayerScripts`, `StarterCharacterScripts` | Copied into each player's `PlayerGui`, `Backpack`, `PlayerScripts` or character |

- **Client changes stay on that client.** Properties, attributes and new instances made on the client don't replicate to the server, and the server can overwrite them. To change shared state, the client asks the server through a remote.
- **Exceptions the engine replicates for you:** physics of parts the client has network ownership of (including its own character), and animations played on the character's `Animator`. Treat all of these as untrusted on the server.
- **Values only the sender can see arrive as `nil`.** An instance in `ServerStorage`, or one the client created, passed through a remote, becomes `nil` on the other side. With streaming, send IDs instead of instances that the receiver might not have.

## Where scripts run

| Script | Runs in |
| :--- | :--- |
| `Script`, `RunContext = Legacy` (the default) | Server, only in server containers such as `ServerScriptService` and `Workspace` |
| `Script`, `RunContext = Server` | Server, wherever it is (don't put it in `ReplicatedStorage`; clients can read it) |
| `Script`, `RunContext = Client` | Client, in `ReplicatedStorage` and other client-visible containers |
| `LocalScript` | Client, only inside `PlayerScripts`, `PlayerGui`, `Backpack`, the character, or `ReplicatedFirst`. **Not** in `ReplicatedStorage`. |
| `ModuleScript` | Wherever it's required from |

Don't put a `Client` `Script` in a `Starter*` container: both the original and the copy run.

## Event and change ordering

- **Remote messages arrive in the order they were fired**, even across different `RemoteEvent`s. Ordering applies to when each handler starts, not when it finishes. `RemoteFunction` calls and `RemoteEvent` messages are not ordered relative to each other, and `UnreliableRemoteEvent`s guarantee neither order nor delivery.
- **Property changes and remote messages are not ordered relative to each other.** If the server sets a property and then fires a remote, the client may see either first. Listen for the change (`GetPropertyChangedSignal`, `GetAttributeChangedSignal`) instead of assuming it already arrived. Changes of the same kind, such as two attribute changes, generally arrive in order.
- **Remote messages with no listener are queued** until a handler connects, up to a limit, after which they're dropped. Connect handlers early.
- **Deferred signal behavior** runs event handlers later in the frame, not at the moment the event fires. Don't rely on a handler having run immediately after triggering it.

## Streaming

With `Workspace.StreamingEnabled` on, the client only has the part of `Workspace` near the player.

| Instead of | Do |
| :--- | :--- |
| Indexing world objects from client scripts as if they exist | Handle them arriving and leaving (`ChildAdded`, `CollectionService` instance signals) |
| `WaitForChild` on each part inside a model | Make the model `Atomic` so it arrives whole, then wait for the model only |
| Expecting key objects (a lobby, a scoreboard) to stay loaded | `ModelStreamingMode = Persistent`, and wait for `Workspace.PersistentLoaded` before using them |
| Teleporting the player into an area that hasn't streamed in | `Player:RequestStreamAroundAsync` before moving them |
| Client-only changes to streamed instances | Expect them to be lost when the instance streams out and back in |
| `ObjectValue` links or instance references in attributes that break when the target streams out | `InstanceHandle` attributes: `handle:Wait()` waits for the target to stream in |
| Raising `StreamingTargetRadius`, or hand-made low-poly stand-ins, so distant scenery stays visible | SLIM (below) |

### SLIM: distant models stay visible

SLIM renders cloud-built, low-detail stand-ins for models and R15 avatars that have streamed out, so skylines, distant landmarks and crowds stay visible cheaply. It's a beta at the time of writing; check the docs (`create.roblox.com/docs/workspace/streaming/slim`) before relying on it.

- Set `Model.LevelOfDetail = SLIM` on models of **static** parts. Group them in `Model`s, not `Folder`s.
- Skip models with a `Humanoid`, animations or parts that change at runtime. Put changing parts in their own model and add or remove it as a whole.
- `Workspace.EnableSLIMAvatars` covers distant player avatars.
- It needs `StreamingEnabled`, a published place and Team Create, which only the user can set up. If it has no visible effect, tell the user it may need the beta instead of faking it another way.

## Studio hides timing bugs

Studio playtests load almost instantly with no latency, so code that races replication often works there and fails live. Test with network simulation (50 to 150 ms each way) and a two-player local server before trusting timing-sensitive code. If you can't run that yourself, ask the user to, or flag the code as untested under latency.
