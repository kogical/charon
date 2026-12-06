#!/usr/bin/env bash
# Bump the workspace SemVer version in Cargo.toml, sync Cargo.lock + AppStream metainfo,
# commit, and create an annotated git tag `v<version>`.
#
# Usage: scripts/bash/bump.sh <patch|minor|major|X.Y.Z[-pre]> [--no-tag] [--dry-run]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

usage() {
    echo "Usage: just bump <patch|minor|major|X.Y.Z[-pre]> [--no-tag] [--dry-run]" >&2
    exit 2
}

[[ $# -ge 1 ]] || usage

TARGET="$1"
shift

NO_TAG=false
DRY_RUN=false
for arg in "$@"; do
    case "$arg" in
        --no-tag) NO_TAG=true ;;
        --dry-run) DRY_RUN=true ;;
        *) echo "error: unknown flag '$arg'" >&2; usage ;;
    esac
done

# Read current version from [workspace.package] in root Cargo.toml.
CURRENT="$(awk '
    /^\[workspace\.package\]/ { in_sec = 1; next }
    /^\[/ { in_sec = 0 }
    in_sec && /^version[[:space:]]*=/ {
        gsub(/.*=[[:space:]]*"|".*/, "")
        print
        exit
    }
' Cargo.toml)"

if [[ -z "$CURRENT" ]]; then
    echo "error: could not find [workspace.package].version in Cargo.toml" >&2
    exit 1
fi

SEMVER_RE='^([0-9]+)\.([0-9]+)\.([0-9]+)(-[0-9A-Za-z.-]+)?$'
if [[ ! "$CURRENT" =~ $SEMVER_RE ]]; then
    echo "error: current version '$CURRENT' is not valid SemVer" >&2
    exit 1
fi

CUR_MAJOR="${BASH_REMATCH[1]}"
CUR_MINOR="${BASH_REMATCH[2]}"
CUR_PATCH="${BASH_REMATCH[3]}"

case "$TARGET" in
    patch) NEXT="${CUR_MAJOR}.${CUR_MINOR}.$((CUR_PATCH + 1))" ;;
    minor) NEXT="${CUR_MAJOR}.$((CUR_MINOR + 1)).0" ;;
    major) NEXT="$((CUR_MAJOR + 1)).0.0" ;;
    *)
        NEXT="${TARGET#v}"
        if [[ ! "$NEXT" =~ $SEMVER_RE ]]; then
            echo "error: '$TARGET' must be patch, minor, major, or a SemVer version (e.g. 0.2.0 or 0.2.0-rc.1)" >&2
            exit 1
        fi
        ;;
esac

if [[ "$NEXT" == "$CURRENT" ]]; then
    echo "error: new version '$NEXT' is identical to current version" >&2
    exit 1
fi

TAG="v${NEXT}"
echo "Bumping version: ${CURRENT} -> ${NEXT} (tag ${TAG})"

if $DRY_RUN; then
    echo "(dry-run) no files modified"
    exit 0
fi

if ! git diff --quiet || ! git diff --cached --quiet; then
    echo "error: working tree has uncommitted changes; commit or stash them before bumping" >&2
    exit 1
fi

if ! $NO_TAG && git rev-parse -q --verify "refs/tags/${TAG}" >/dev/null; then
    echo "error: git tag '${TAG}' already exists" >&2
    exit 1
fi

# Update [workspace.package].version in Cargo.toml.
tmp="$(mktemp)"
awk -v next_ver="$NEXT" '
    /^\[workspace\.package\]/ { in_sec = 1 }
    /^\[/ && !/^\[workspace\.package\]/ { in_sec = 0 }
    in_sec && !done && /^version[[:space:]]*=/ {
        print "version = \"" next_ver "\""
        done = 1
        next
    }
    { print }
' Cargo.toml >"$tmp"
mv "$tmp" Cargo.toml

# Keep Cargo.lock in sync with the bumped workspace crates.
cargo update --workspace --offline 2>/dev/null || cargo update --workspace

# Record release entry in AppStream metainfo if present.
METAINFO="packaging/com.kogical.charon.manager.metainfo.xml"
FILES_TO_ADD=(Cargo.toml Cargo.lock)
if [[ -f "$METAINFO" ]]; then
    TODAY="$(date -u +%F)"
    if ! grep -q "version=\"${NEXT}\"" "$METAINFO"; then
        tmp="$(mktemp)"
        awk -v ver="$NEXT" -v dt="$TODAY" '
            /<releases>/ && !inserted {
                print
                print "    <release version=\"" ver "\" date=\"" dt "\"/>"
                inserted = 1
                next
            }
            { print }
        ' "$METAINFO" >"$tmp"
        mv "$tmp" "$METAINFO"
    fi
    FILES_TO_ADD+=("$METAINFO")
fi

git add "${FILES_TO_ADD[@]}"
git commit -m "release: ${TAG}"

if ! $NO_TAG; then
    git tag -a "${TAG}" -m "Release ${TAG}"
    echo
    echo "Created commit and tag ${TAG}."
    echo "Push to trigger release builds:"
    echo "  git push origin HEAD && git push origin ${TAG}"
else
    echo
    echo "Created release commit for ${TAG} (skipped tag due to --no-tag)."
fi
