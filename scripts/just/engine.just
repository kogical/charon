# Boot the engine natively and join a place (stops after `seconds`; 0 = run until exit)
[group('engine')]
engine place='2551991523' seconds='10' *args='':
    cargo run -p charon-player -- run --cache .cache --cookie-file .secrets/roblosecurity --place {{place}} {{ if seconds == "0" { "" } else { "--seconds " + seconds } }} {{args}}

# Compile (cached under .cache/compiled) and instantiate the engine, then exit
[group('engine')]
engine-instantiate:
    cargo run -p charon-player -- run --cache .cache --instantiate-only

# Boot the engine in a window rendered with WebGPU (wgpu); 0 seconds = until the window closes
[group('engine')]
play place='2551991523' seconds='0' *args='':
    cargo run -p charon-player -- run --window --cache .cache --cookie-file .secrets/roblosecurity --place {{place}} {{ if seconds == "0" { "" } else { "--seconds " + seconds } }} {{args}}
