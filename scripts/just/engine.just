# Boot the engine natively and join a place (stops after `seconds`; 0 = run until exit)
[group('engine')]
engine place='2551991523' seconds='10' *args='':
    cargo run -p charon -- run --place {{place}} {{ if seconds == "0" { "" } else { "--seconds " + seconds } }} {{args}}

# Compile (cached under .cache/compiled) and instantiate the engine, then exit
[group('engine')]
engine-instantiate:
    cargo run -p charon -- run --instantiate-only
