# Format Rust and TOML
[group('rust')]
fmt:
    cargo fmt --all
    taplo fmt

# Check formatting and run clippy (warnings are errors)
[group('rust')]
lint:
    cargo fmt --all --check
    taplo fmt --check
    cargo clippy --workspace --all-targets -- -D warnings

# Run all tests
[group('rust')]
test:
    cargo test --workspace

# Everything CI runs
[group('rust')]
ci: lint test

# Run the charon binary
[group('rust')]
run *args:
    cargo run -p charon -- {{args}}

# Check the system libraries and tools charon needs (add --install to install them)
[group('rust')]
setup *args:
    scripts/bash/setup.sh {{args}}
