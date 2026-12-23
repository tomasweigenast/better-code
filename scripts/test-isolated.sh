#!/usr/bin/env bash
# Runs the workspace tests as on a clean machine, and fails if a test depends on this one:
#   - HOME is an empty temporary folder, and nothing may appear in it
#   - PATH is the system directories plus the folder of cargo
#   - no global or system git config, another time zone and locale
#   - no changes under ~/.claude or ~/.bc, and no changes to the working tree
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

WORK=$(mktemp -d "${TMPDIR:-/tmp}/bc-isolated.XXXXXX")
FAKE_HOME="$WORK/home"
mkdir -p "$FAKE_HOME" "$WORK/tmp"
MARK="$WORK/start"
: > "$MARK"
cleanup() {
  rm -rf "$WORK"
}
trap cleanup EXIT

# Paths of the real home that no test may touch. ~/.better-code is never looked at.
WATCHED=()
for p in "$REAL_HOME/.claude" "$REAL_HOME/.bc"; do
  if [ -e "$p" ]; then
    WATCHED+=("$p")
  fi
done

echo "==> cargo test --workspace --locked, isolated (HOME=$FAKE_HOME)"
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
  "$CARGO" test --workspace --locked "$@"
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
dirty=$(git status --porcelain --untracked-files=all)
if [ -n "$dirty" ]; then
  echo "a test left changes in the working tree:" >&2
  echo "$dirty" >&2
  leaks=1
fi

if [ "$status" -ne 0 ]; then
  die "the tests failed (cargo exit $status)"
fi
[ "$leaks" = 0 ] || die "the tests depend on the machine or write outside temporary folders"
echo "==> isolated tests passed; no writes to the home or the working tree"
