# Format Rust, TOML, the TypeScript scripts and the benchmark place's Luau
[group('rust')]
fmt: luau-fmt scripts-fmt
    cargo fmt --all
    taplo fmt

# Check formatting, run clippy (warnings are errors), and type-check the scripts and the benchmark place
[group('rust')]
lint: luau-lint scripts-lint
    cargo fmt --all --check
    taplo fmt --check
    cargo clippy --workspace --all-targets -- -D warnings

# Run all tests (Rust and the scripts)
[group('rust')]
test: scripts-test
    cargo test --workspace

# Run the Rust tests with many more random cases (property tests, LLVM fuzzing, fiber model)
[group('rust')]
test-soak cases='2000':
    PROPTEST_CASES={{cases}} PBT_PROFILE=nightly CHARON_REQUIRE_LLVM=1 cargo test --workspace --release

# Everything CI runs
[group('rust')]
ci: lint docs-check test

# Build `charon` and `charon-player` (debug)
[group('rust')]
build:
    cargo build -p charon -p charon-player

# Build `charon` and `charon-player` (release)
[group('rust')]
build-release:
    cargo build --release -p charon -p charon-player

# Build `charon-player` and start the `charon` desktop app (debug)
[group('rust')]
run *args:
    cargo build -p charon-player
    cargo run -p charon -- {{args}}

# Build `charon-player` and start the `charon` desktop app (release)
[group('rust')]
run-release *args:
    cargo build --release -p charon-player
    cargo run --release -p charon -- {{args}}

# Run the `charon-player` programmatic runner CLI directly
[group('rust')]
player *args:
    cargo run -p charon-player -- {{args}}

# Check the system libraries and tools charon needs (add --install to install them)
[group('rust')]
setup *args:
    scripts/bash/setup.sh {{args}}
