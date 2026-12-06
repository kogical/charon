# Render hicolor PNG/SVG icons and Wayland .desktop entry into .cache/icons/
[group('desktop')]
icons:
    scripts/bash/icons.sh build

# Build and install Charon's hicolor icons and .desktop entry into $XDG_DATA_HOME (~/.local/share)
[group('desktop')]
icons-install:
    scripts/bash/icons.sh install

# Remove Charon's installed icons and .desktop entry from $XDG_DATA_HOME (~/.local/share)
[group('desktop')]
icons-uninstall:
    scripts/bash/icons.sh uninstall
