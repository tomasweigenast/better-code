#!/usr/bin/env bash
# Makes assets/icon/AppIcon.icns from its drawings. Only after changing them: the result is
# in the repository. Needs rsvg-convert (brew install librsvg).
set -euo pipefail

cd "$(dirname "$0")/../assets/icon"
SET=$(mktemp -d)/AppIcon.iconset
trap 'rm -rf "$(dirname "$SET")"' EXIT
mkdir "$SET"
for size in 16 32 128 256 512; do
  for scale in 1 2; do
    pixels=$((size * scale))
    # Up to 32 pixels, a drawing with fewer and thicker lines.
    drawing=AppIcon.svg
    [ "$pixels" -gt 32 ] || drawing=AppIcon-small.svg
    suffix=
    [ "$scale" = 1 ] || suffix=@2x
    rsvg-convert -w "$pixels" "$drawing" -o "$SET/icon_${size}x${size}$suffix.png"
  done
done
iconutil -c icns "$SET" -o AppIcon.icns
