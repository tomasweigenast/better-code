#!/usr/bin/env bash
# Checks a release tag against the workspace version and CHANGELOG.md, and writes the
# release notes: the CHANGELOG section of the version, then how to open the app when
# it is not notarized.
#
#   scripts/release-notes.sh <tag> <notes file> [signing file]
#
# A pre-release (v1.0.0-rc.1) takes the section of its final version (## [1.0.0]) when it
# has none of its own. The signing file is target/package/signing.txt, written by package.sh.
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

FINAL=${VERSION%%-*}
SECTION=$VERSION
if ! grep -q "^## \[$VERSION\]" CHANGELOG.md; then
  case "$VERSION" in
    *-*) SECTION=$FINAL ;;
  esac
fi
grep -q "^## \[$SECTION\]" CHANGELOG.md || die "CHANGELOG.md has no section [$SECTION] for $TAG"

{
  # The lines of the section, without its heading and its blank lines at both ends.
  awk -v heading="## [$SECTION]" '
    $0 == heading || index($0, heading " ") == 1 { inside = 1; next }
    inside && /^## \[/ { exit }
    inside { print }
  ' CHANGELOG.md | sed -e '/./,$!d' -e :a -e '/^\n*$/{$d;N;ba' -e '}'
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
} > "$NOTES"

[ -s "$NOTES" ] || die "the notes are empty"
echo "wrote $NOTES from the [$SECTION] section"
