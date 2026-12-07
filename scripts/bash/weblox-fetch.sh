#!/usr/bin/env bash
# Download the latest published Weblox client bundle (weblox-linux-x64.tar.zst from
# github.com/kingdudely/Weblox releases) into ${XDG_CACHE_HOME:-~/.cache}/charon/weblox/, for the
# Styx cross-client harness. Unmodified: the harness runs it as published.
set -euo pipefail

REPO=kingdudely/Weblox
ASSET=weblox-linux-x64.tar.zst
DEST=${XDG_CACHE_HOME:-$HOME/.cache}/charon/weblox

command -v zstd >/dev/null || { echo "weblox-fetch: zstd not found" >&2; exit 1; }
url=$(curl -fsSL "https://api.github.com/repos/$REPO/releases" |
  node -e '
    let s = ""; process.stdin.on("data", (d) => (s += d)).on("end", () => {
      const asset = process.argv[1];
      for (const r of JSON.parse(s)) {
        const a = r.assets.find((x) => x.name === asset);
        if (a) { console.log(`${a.browser_download_url}\t${r.tag_name}\t${a.updated_at}`); return; }
      }
      process.exit(1);
    });' "$ASSET") || { echo "weblox-fetch: no release has $ASSET" >&2; exit 1; }
IFS=$'\t' read -r link tag updated <<<"$url"

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
echo "downloading $ASSET from $tag (updated $updated)" >&2
curl -fL --retry 3 -o "$tmp/$ASSET" "$link"
rm -rf "$DEST.new" && mkdir -p "$DEST.new"
tar --zstd -xf "$tmp/$ASSET" -C "$DEST.new"
rm -rf "$DEST" && mv "$DEST.new" "$DEST"
printf '%s\n%s\n%s\n' "$tag" "$updated" "$(sha256sum "$tmp/$ASSET" | cut -d' ' -f1)" >"$DEST/release.txt"
echo "weblox: $DEST/weblox-linux-x64/weblox" >&2
