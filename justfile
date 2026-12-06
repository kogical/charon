# Recipes live in scripts/just/*.just; this file only wires them together.
set shell := ["bash", "-euo", "pipefail", "-c"]

import 'scripts/just/rust.just'
import 'scripts/just/browser.just'
import 'scripts/just/webclient.just'
import 'scripts/just/secrets.just'
import 'scripts/just/engine.just'
import 'scripts/just/icons.just'
import 'scripts/just/manager.just'
import 'scripts/just/release.just'

# List available recipes
default:
    @just --list
