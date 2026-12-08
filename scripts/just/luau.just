# Styx benchmark place (bench/): Luau formatting, linting, type checks and builds.
# Tools are pinned in rokit.toml; run `rokit install` once.

# Format the place's Luau with stylua
[group('luau')]
luau-fmt:
    scripts/bash/luau.sh fmt

# stylua --check, selene, luau-lsp strict type check, and a rojo build
[group('luau')]
luau-lint:
    scripts/bash/luau.sh check

# Build the place file to .cache/styx/styx.rbxl (open it in Studio to publish)
[group('luau')]
bench-place:
    scripts/bash/luau.sh build

# Supervised `rojo serve` of the place in tmux: start|stop|restart|status|watch|logs|events|attach
[group('luau')]
bench-rojo cmd='status' *args='':
    scripts/bash/rojo.sh {{cmd}} {{args}}
