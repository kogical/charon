#!/usr/bin/env bash
# Check (default) or install what building and running charon needs on Linux.
#
# Usage: scripts/bash/setup.sh [--install]
#
# Rust itself comes from rustup: rust-toolchain.toml pins the version and rustup fetches it on
# the first cargo command. Everything else here is C libraries and tools from the distro.
set -euo pipefail

install=false
[[ "${1:-}" == "--install" ]] && install=true

# pkg-config module -> why it's needed
declare -A LIBS=(
    [alsa]="audio (cpal)"
    [libpipewire-0.3]="audio (cpal PipeWire backend)"
    [libspa-0.2]="audio (PipeWire)"
    [xkbcommon]="keyboard input (gpui, winit)"
    [xkbcommon-x11]="keyboard input on X11 (gpui)"
    [wayland-client]="windows on Wayland"
    [x11]="windows on X11"
    [xcb]="windows on X11"
    [fontconfig]="font lookup (manager UI)"
    [freetype2]="font rendering (manager UI)"
    [sqlite3]="app state database"
)
TOOLS=(cc clang cmake pkg-config just taplo bun)

missing=()
for module in "${!LIBS[@]}"; do
    if ! pkg-config --exists "$module" 2>/dev/null; then
        missing+=("$module")
        echo "missing library: $module (${LIBS[$module]})"
    fi
done
for tool in "${TOOLS[@]}"; do
    if ! command -v "$tool" >/dev/null; then
        missing+=("$tool")
        echo "missing tool: $tool"
    fi
done
# Read it all first: grep -q exiting early would trip pipefail.
libs=$(ldconfig -p 2>/dev/null || true)
if ! grep -q 'libvulkan\.so\.1' <<<"$libs"; then
    missing+=(vulkan)
    echo "missing runtime: libvulkan.so.1 (GPU rendering)"
fi
if ! command -v rustup >/dev/null; then
    echo "missing: rustup. Install it from https://rustup.rs, then rerun this script."
fi

if [[ ${#missing[@]} -eq 0 ]]; then
    echo "Everything charon needs is installed."
    exit 0
fi
if ! $install; then
    echo
    echo "Run with --install to install these with your package manager (uses sudo)."
    exit 1
fi

if command -v pacman >/dev/null; then
    sudo pacman -S --needed base-devel clang cmake pkgconf alsa-lib pipewire libxkbcommon \
        libxkbcommon-x11 wayland libx11 libxcb fontconfig freetype2 vulkan-icd-loader sqlite \
        just taplo-cli
elif command -v apt-get >/dev/null; then
    sudo apt-get install -y build-essential clang cmake pkg-config libasound2-dev \
        libpipewire-0.3-dev libspa-0.2-dev libxkbcommon-dev libxkbcommon-x11-dev \
        libwayland-dev libx11-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev \
        libfreetype-dev libvulkan1 libsqlite3-dev
elif command -v dnf >/dev/null; then
    sudo dnf install -y gcc gcc-c++ clang cmake pkgconf-pkg-config alsa-lib-devel \
        pipewire-devel libxkbcommon-devel libxkbcommon-x11-devel wayland-devel libX11-devel \
        libxcb-devel fontconfig-devel freetype-devel vulkan-loader sqlite-devel just
else
    echo "Unknown package manager; install the items above by hand." >&2
    exit 1
fi

# Not packaged everywhere (apt has no taplo, older apt has no just).
for tool in just taplo; do
    if ! command -v "$tool" >/dev/null; then
        crate=$tool
        [[ $tool == taplo ]] && crate=taplo-cli
        cargo install --locked "$crate"
    fi
done
# Bun runs scripts/ts/; install the version pinned in its package.json ("packageManager").
if ! command -v bun >/dev/null; then
    bun_version=$(sed -n 's/.*"packageManager": *"bun@\([^"]*\)".*/\1/p' "$(dirname "$0")/../ts/package.json")
    curl -fsSL https://bun.sh/install | bash -s "bun-v${bun_version}"
    echo "Bun was installed into ~/.bun/bin; add it to PATH (the installer prints how), then open a new shell."
fi
echo "Done. Run 'just manager' to build and open the manager."
