#!/usr/bin/env bash
# Runs the workspace tests as on a clean machine, and fails if a test depends on this one:
#   - HOME is an empty temporary folder, and nothing may appear in it
#   - PATH is the system directories plus the folder of cargo
#   - no global or system git config, another time zone and locale
#   - no changes under ~/.bc, and no new changes to the working tree
# Works on a laptop and in CI. Extra arguments go to cargo test: scripts/test-isolated.sh -p bc-store
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$ROOT"

die() {
  echo "test-isolated.sh: $*" >&2
  exit 1
}

CARGO=$(command -v cargo) || die "cargo is not in PATH"
CARGO_DIR=$(dirname "$CARGO")
# Toolchains live in CARGO_HOME and RUSTUP_HOME: they are kept, only the rest of the environment is cleared.
CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}
RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}
REAL_HOME=$HOME

# No trailing slash: a "//" in TMPDIR would end up in the paths that tests compare.
BASE=${TMPDIR:-/tmp}
BASE=${BASE%/}
WORK=$(mktemp -d "$BASE/bc-isolated.XXXXXX")
FAKE_HOME="$WORK/home"
mkdir -p "$FAKE_HOME" "$WORK/tmp"
MARK="$WORK/start"
: > "$MARK"
cleanup() {
  rm -rf "$WORK"
}
trap cleanup EXIT

# The real data folder of better-code must not change. ~/.claude is not watched: Claude Code
# writes there all the time, and the fake HOME already keeps the tests out of it.
# ~/.better-code is never looked at.
WATCHED=()
if [ -e "$REAL_HOME/.bc" ]; then
  WATCHED+=("$REAL_HOME/.bc")
fi
BEFORE_TREE=$(git status --porcelain --untracked-files=all)

# Without arguments, everything.
[ "$#" -gt 0 ] || set -- --workspace

echo "==> cargo test --locked $*, isolated (HOME=$FAKE_HOME)"
set +e
env -i \
  HOME="$FAKE_HOME" \
  PATH="$CARGO_DIR:/usr/bin:/bin:/usr/sbin:/sbin" \
  CARGO_HOME="$CARGO_HOME" \
  RUSTUP_HOME="$RUSTUP_HOME" \
  GIT_CONFIG_GLOBAL=/dev/null \
  GIT_CONFIG_NOSYSTEM=1 \
  TZ=Pacific/Kiritimati \
  LANG=C \
  LC_ALL=C \
  TMPDIR="$WORK/tmp" \
  "$CARGO" test --locked --no-fail-fast "$@"
status=$?
set -e

leaks=0
if [ -n "$(ls -A "$FAKE_HOME")" ]; then
  echo "a test wrote to HOME:" >&2
  (cd "$FAKE_HOME" && find . -mindepth 1 | head -50) >&2
  leaks=1
fi
if [ "${#WATCHED[@]}" -gt 0 ]; then
  changed=$(find "${WATCHED[@]}" -newer "$MARK" 2>/dev/null | head -50 || true)
  if [ -n "$changed" ]; then
    echo "a test changed the real home:" >&2
    echo "$changed" >&2
    leaks=1
  fi
fi
if [ "$(git status --porcelain --untracked-files=all)" != "$BEFORE_TREE" ]; then
  echo "a test changed the working tree:" >&2
  git status --porcelain --untracked-files=all >&2
  leaks=1
fi

if [ "$status" -ne 0 ]; then
  die "the tests failed (cargo exit $status)"
fi
[ "$leaks" = 0 ] || die "the tests depend on the machine or write outside temporary folders"
echo "==> isolated tests passed; no writes to the home or the working tree"
