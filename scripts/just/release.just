# Bump workspace version, update Cargo.lock + metainfo, commit, and tag v<semver>
[group('release')]
bump target *args:
    bun scripts/ts/src/release/bump.ts {{target}} {{args}}

# Package .deb from target/release (or CHARON_BIN_DIR)
[group('release')]
package-deb *args:
    bun scripts/ts/src/release/package.ts deb {{args}}

# Package .rpm from target/release (or CHARON_BIN_DIR)
[group('release')]
package-rpm *args:
    bun scripts/ts/src/release/package.ts rpm {{args}}

# Package AppImage from target/release (or CHARON_BIN_DIR)
[group('release')]
package-appimage *args:
    bun scripts/ts/src/release/package.ts appimage {{args}}

# Package Flatpak bundle from target/release (or CHARON_BIN_DIR)
[group('release')]
package-flatpak *args:
    bun scripts/ts/src/release/package.ts flatpak {{args}}
