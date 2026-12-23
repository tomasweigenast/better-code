#!/bin/sh
# Takes the screenshots of the docs from the demo, in light and dark.
#
# It uses made-up data only (BC_DEMO=1), so no name, path or secret of this
# machine ends up in a picture. It needs the driver feature, which is a debug
# build of the app. Run it from the root of the repository:
#
#   sh docs/screenshots/capture.sh [output folder, default docs/images]
#
# Each step of the script is one line for the driver. The driver replies with
# one line of JSON per step. See `.claude/skills/gpui-kit/SKILL.md`.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${1:-$ROOT/docs/images}
mkdir -p "$OUT"

cargo build -p bc-app --features driver

STEPS=$(mktemp)
trap 'rm -f "$STEPS"' EXIT
cat > "$STEPS" <<STEPS
appearance light
screenshot $OUT/overview-light.png
appearance dark
screenshot $OUT/overview-dark.png
STEPS

BC_DEMO=1 GPUI_KIT_DRIVER=stdin GPUI_KIT_DRIVER_SIZE=1280x800 \
  "$ROOT/target/debug/better-code" < "$STEPS"
