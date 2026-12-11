# Render hicolor PNG/SVG icons and Wayland .desktop entry into .cache/icons/
[group('desktop')]
icons:
    bun scripts/ts/src/icons/icons.ts build

# Build and install Charon's hicolor icons and .desktop entry into $XDG_DATA_HOME (~/.local/share)
[group('desktop')]
icons-install:
    bun scripts/ts/src/icons/icons.ts install

# Remove Charon's installed icons and .desktop entry from $XDG_DATA_HOME (~/.local/share)
[group('desktop')]
icons-uninstall:
    bun scripts/ts/src/icons/icons.ts uninstall
