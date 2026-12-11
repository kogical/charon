# Boot the engine natively and join a place (stops after `seconds`; 0 = run until exit)
# Default place is Styx (88977160148247); note it requires a 16+ age-verified account.
[group('engine')]
engine place='88977160148247' seconds='10' *args='':
    cargo run -p charon-player -- run --cache .cache --cookie-file .secrets/roblosecurity --place {{place}} {{ if seconds == "0" { "" } else { "--seconds " + seconds } }} {{args}}

# Compile (cached under .cache/compiled) and instantiate the engine, then exit
[group('engine')]
engine-instantiate:
    cargo run -p charon-player -- run --cache .cache --instantiate-only

# Boot the engine in a window rendered with WebGPU (wgpu); 0 seconds = until the window closes
[group('engine')]
play place='88977160148247' seconds='0' *args='':
    cargo run -p charon-player -- run --window --cache .cache --cookie-file .secrets/roblosecurity --place {{place}} {{ if seconds == "0" { "" } else { "--seconds " + seconds } }} {{args}}

# End-to-end smoke test: instantiate the engine, then (with a login) join Styx headless until it renders a scene
[group('engine')]
smoke *args='':
    bun scripts/ts/src/engine/smoke.ts {{args}}
