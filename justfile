# Recipes live in scripts/just/*.just; this file only wires them together.
set shell := ["bash", "-euo", "pipefail", "-c"]
# Recipes only call programs, so PowerShell can run the portable ones on Windows.
set windows-shell := ["pwsh.exe", "-NoLogo", "-NoProfile", "-Command"]

import 'scripts/just/rust.just'
import 'scripts/just/browser.just'
import 'scripts/just/webclient.just'
import 'scripts/just/secrets.just'
import 'scripts/just/engine.just'
import 'scripts/just/bench.just'
import 'scripts/just/luau.just'
import 'scripts/just/icons.just'
import 'scripts/just/release.just'
import 'scripts/just/scripts.just'
import 'scripts/just/docs.just'

# List available recipes
default:
    @just --list

# Explain and run a recipe (or list all recipes when called without arguments)
help *args:
    @just --explain {{args}}
