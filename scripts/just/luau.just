# Styx benchmark place (bench/): Luau formatting, linting, type checks and builds.
# Tools are pinned in rokit.toml; run `rokit install` once.

# Format the place's Luau with stylua
[group('luau')]
luau-fmt:
    bun scripts/ts/src/luau/luau.ts fmt

# stylua --check, selene, luau-lsp strict type check, and a rojo build
[group('luau')]
luau-lint:
    bun scripts/ts/src/luau/luau.ts check

# Build the place file to .cache/styx/styx.rbxl (open it in Studio to publish)
[group('luau')]
bench-place:
    bun scripts/ts/src/luau/luau.ts build

# Supervised `rojo serve` of the place in tmux: start|stop|restart|status|watch|logs|events|attach
[group('luau')]
bench-rojo cmd='status' *args='':
    bun scripts/ts/src/luau/rojo.ts {{cmd}} {{args}}
