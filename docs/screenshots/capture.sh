#!/bin/sh
# Takes the screenshots of the docs from the demo, in light and dark.
#
# It uses made-up data only (BC_DEMO=1), so no name, path or secret of this
# machine ends up in a picture. It needs the driver feature, which is a debug
# build of the app. Run it from the root of the repository:
#
#   BC_HOME=$(mktemp -d) sh docs/screenshots/capture.sh [output folder, default docs/images]
#
# BC_HOME must be a non-empty folder of your choice: an empty one counts as not
# set and would open the real data folder. Each step of the script is one line
# for the driver. The driver replies with one line of JSON per step. See
# `.claude/skills/gpui-kit/SKILL.md`.
set -eu

: "${BC_HOME:?set BC_HOME to a temporary folder, e.g. BC_HOME=\$(mktemp -d)}"
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${1:-$ROOT/docs/images}
mkdir -p "$OUT"

cargo build -p bc-app --features driver

THROWAWAY=$(mktemp -d)
STEPS=$(mktemp)
trap 'rm -rf "$THROWAWAY" "$STEPS"' EXIT

# A covered window draws no frames on macOS, and a change starts animations
# (fades, rows entering). Each real shot comes after a few throwaway shots, so
# the animations have finished by then. One app process does the whole run.
cat > "$STEPS" <<STEPS
appearance light
screenshot $THROWAWAY/light-1.png
screenshot $THROWAWAY/light-2.png
screenshot $THROWAWAY/light-3.png
screenshot $OUT/overview-light.png
appearance dark
screenshot $THROWAWAY/dark-1.png
screenshot $THROWAWAY/dark-2.png
screenshot $THROWAWAY/dark-3.png
screenshot $OUT/overview-dark.png
STEPS

BC_DEMO=1 GPUI_KIT_DRIVER=stdin GPUI_KIT_DRIVER_SIZE=1280x800 \
  "$ROOT/target/debug/better-code" < "$STEPS"
