# Bump workspace version, update Cargo.lock + metainfo, commit, and tag v<semver>
[group('release')]
bump target *args:
    scripts/bash/bump.sh {{target}} {{args}}

# Package .deb from target/release (or CHARON_BIN_DIR)
[group('release')]
package-deb *args:
    scripts/bash/package-nfpm.sh deb {{args}}

# Package .rpm from target/release (or CHARON_BIN_DIR)
[group('release')]
package-rpm *args:
    scripts/bash/package-nfpm.sh rpm {{args}}

# Package AppImage from target/release (or CHARON_BIN_DIR)
[group('release')]
package-appimage *args:
    scripts/bash/package-appimage.sh {{args}}

# Package Flatpak bundle from target/release (or CHARON_BIN_DIR)
[group('release')]
package-flatpak *args:
    scripts/bash/package-flatpak.sh {{args}}
