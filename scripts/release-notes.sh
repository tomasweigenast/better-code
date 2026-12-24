#!/usr/bin/env bash
# Checks a release tag against the workspace version and CHANGELOG.md, and writes the
# release notes: the CHANGELOG section of the version, then how to open the app when
# it is not notarized.
#
#   scripts/release-notes.sh <tag> <notes file> [signing file]
#
# The signing file is target/package/signing.txt, written by package.sh.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$ROOT"

die() {
  echo "release-notes.sh: $*" >&2
  exit 1
}

TAG=${1:?usage: release-notes.sh <tag> <notes file> [signing file]}
NOTES=${2:?usage: release-notes.sh <tag> <notes file> [signing file]}
SIGNING=${3:-}

VERSION=$(cargo metadata --no-deps --locked --format-version 1 | python3 -c '
import json, sys
print([p for p in json.load(sys.stdin)["packages"] if p["name"] == "bc-app"][0]["version"])')
[ "$TAG" = "v$VERSION" ] || die "the tag $TAG is not v$VERSION, the version of Cargo.toml"

# A clean checkout has no target/ yet.
mkdir -p "$(dirname "$NOTES")"

# release-please writes "## [1.1.0](link) (date)", and "## 1.0.0 (date)" for the first one.
# A heading that is not a version, such as "## 1.0 is a rewrite", is part of the section.
{
  # The lines of the section, without its heading and its blank lines at both ends.
  awk -v version="$VERSION" '
    /^## \[?[0-9]+\.[0-9]+\.[0-9]+/ {
      if (inside) exit
      heading = $2
      sub(/^\[/, "", heading)
      sub(/\].*/, "", heading)
      if (heading == version) { inside = 1; next }
    }
    inside { print }
  ' CHANGELOG.md | sed -e '/./,$!d' -e :a -e '/^\n*$/{$d;N;ba' -e '}'
} > "$NOTES"
[ -s "$NOTES" ] || die "CHANGELOG.md has no section for $TAG"
{
  if [ -n "$SIGNING" ] && [ "$(cat "$SIGNING")" != "Developer ID signed, notarized and stapled" ]; then
    cat <<'TEXT'

---

**This build is not notarized by Apple**, so macOS blocks it the first time you open it. This is what to do, once:

1. Move better-code.app to Applications and try to open it. macOS says it cannot verify it. Click Done.
2. Open System Settings > Privacy & Security, scroll to the message about better-code and click **Open Anyway**. Enter your password.
3. From then on it opens normally.

Control-click > Open no longer works since macOS 15 (Sequoia). Checksums are in SHA256SUMS.
TEXT
  fi
} >> "$NOTES"
echo "wrote $NOTES"
