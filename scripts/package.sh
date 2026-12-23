#!/usr/bin/env bash
# Builds the macOS release into target/package: better-code.app (with bc inside),
# the .dmg, the tar.gz of bc and SHA256SUMS. The same script runs on a laptop and in CI.
#
#   scripts/package.sh                 universal build (arm64 and x86_64)
#   scripts/package.sh --native-only   quick local run: this Mac's architecture only
#
# Environment:
#   BC_ICON             .icns to use (default assets/icon/AppIcon.icns)
#   BC_SIGN_IDENTITY    "Developer ID Application: ..." identity. Unset: ad hoc signature.
#   APP_STORE_CONNECT_KEY_P8, APP_STORE_CONNECT_KEY_ID, APP_STORE_CONNECT_ISSUER_ID
#                       notarize the app and the .dmg (only with BC_SIGN_IDENTITY).
# See docs/releasing.md.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$ROOT"

die() {
  echo "package.sh: $*" >&2
  exit 1
}

NATIVE_ONLY=0
case "${1:-}" in
  "") ;;
  --native-only) NATIVE_ONLY=1 ;;
  *) die "usage: scripts/package.sh [--native-only]" ;;
esac

[ "$(uname -s)" = Darwin ] || die "this is the macOS package; Linux and Windows are not released"
command -v python3 >/dev/null || die "python3 is needed to read the version from cargo metadata"

# The lowest macOS the binaries run on. The Info.plist says the same (LSMinimumSystemVersion).
export MACOSX_DEPLOYMENT_TARGET=13.0

OUT="$ROOT/target/package"
WORK="$ROOT/target/package-work"
ICON=${BC_ICON:-$ROOT/assets/icon/AppIcon.icns}
IDENTITY=${BC_SIGN_IDENTITY:-}
KEY_FILE=""

cleanup() {
  [ -z "$KEY_FILE" ] || rm -f "$KEY_FILE"
  rm -rf "$WORK"
}
trap cleanup EXIT

VERSION=$(cargo metadata --no-deps --locked --format-version 1 | python3 -c '
import json, sys
print([p for p in json.load(sys.stdin)["packages"] if p["name"] == "bc-app"][0]["version"])')
case "$VERSION" in
  [0-9]*.[0-9]*.[0-9]*) ;;
  *) die "unexpected version in Cargo.toml: $VERSION" ;;
esac
# CFBundleVersion takes the numeric part only: 1.0.0-rc.1 -> 1.0.0.
BUILD_VERSION=${VERSION%%-*}

if [ "$NATIVE_ONLY" = 1 ]; then
  ARCHS=$(uname -m)
  LABEL=$ARCHS
else
  ARCHS="arm64 x86_64"
  LABEL=universal
fi
triple_for() {
  case "$1" in
    arm64) echo aarch64-apple-darwin ;;
    x86_64) echo x86_64-apple-darwin ;;
    *) die "unknown architecture $1" ;;
  esac
}

# Notarization needs all three App Store Connect values, or none of them.
if [ -n "$IDENTITY" ]; then
  case "$IDENTITY" in
    "Developer ID Application: "*) ;;
    *) die "BC_SIGN_IDENTITY must be a 'Developer ID Application' identity" ;;
  esac
fi
NOTARY_SET=0
if [ -n "${APP_STORE_CONNECT_KEY_P8:-}${APP_STORE_CONNECT_KEY_ID:-}${APP_STORE_CONNECT_ISSUER_ID:-}" ]; then
  [ -n "${APP_STORE_CONNECT_KEY_P8:-}" ] && [ -n "${APP_STORE_CONNECT_KEY_ID:-}" ] && [ -n "${APP_STORE_CONNECT_ISSUER_ID:-}" ] \
    || die "set all three APP_STORE_CONNECT_* values or none"
  NOTARY_SET=1
fi
if [ "$NOTARY_SET" = 1 ] && [ -z "$IDENTITY" ]; then
  die "notarization needs BC_SIGN_IDENTITY too"
fi
if [ -n "$IDENTITY" ] && [ "$NOTARY_SET" = 0 ]; then
  die "a Developer ID signature that is not notarized is blocked by Gatekeeper: set the APP_STORE_CONNECT_* values too"
fi

# Release builds must not carry the paths of the machine that built them.
SYSROOT=$(rustc --print sysroot)
export RUSTFLAGS="--remap-path-prefix=$ROOT=/build --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$SYSROOT=/rustc"

INSTALLED_TARGETS=$(rustup target list --installed 2>/dev/null || true)
for arch in $ARCHS; do
  t=$(triple_for "$arch")
  grep -qx "$t" <<<"$INSTALLED_TARGETS" || die "missing Rust target $t: run rustup target add $t"
done

[ -f "$ICON" ] || die "missing icon $ICON (the lead makes assets/icon; BC_ICON=path for a test build)"

echo "==> building better-code $VERSION for $ARCHS (MACOSX_DEPLOYMENT_TARGET=$MACOSX_DEPLOYMENT_TARGET)"
for arch in $ARCHS; do
  # The driver feature (scripted UI) is never part of a release: it is not enabled here.
  cargo build --release --locked --target "$(triple_for "$arch")" -p bc-app -p bc-cli
done

rm -rf "$OUT" "$WORK"
mkdir -p "$OUT" "$WORK"
APP="$OUT/better-code.app"
MACOS_DIR="$APP/Contents/MacOS"
RES_DIR="$APP/Contents/Resources"
mkdir -p "$MACOS_DIR" "$RES_DIR"

# One executable per name, joined with lipo when there are two architectures.
for name in better-code bc; do
  paths=()
  for arch in $ARCHS; do
    paths+=("$ROOT/target/$(triple_for "$arch")/release/$name")
  done
  if [ "${#paths[@]}" = 1 ]; then
    cp "${paths[0]}" "$MACOS_DIR/$name"
  else
    lipo -create -output "$MACOS_DIR/$name" "${paths[@]}"
  fi
done

echo "==> notices"
cargo about generate --fail --config about.toml about.hbs -o "$WORK/THIRD-PARTY-NOTICES.html"

echo "==> bundle"
cp "$ICON" "$RES_DIR/AppIcon.icns"
cp LICENSE "$WORK/LICENSE"
cp LICENSE "$RES_DIR/LICENSE"
cp "$WORK/THIRD-PARTY-NOTICES.html" "$RES_DIR/THIRD-PARTY-NOTICES.html"
sed -e "s/__VERSION__/$VERSION/g" -e "s/__BUILD_VERSION__/$BUILD_VERSION/g" assets/macos/Info.plist \
  > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"
plutil -lint "$APP/Contents/Info.plist" >/dev/null

# Inside out, never --deep: each executable first, then the bundle. No entitlements (see docs/releasing.md).
sign() {
  if [ -n "$IDENTITY" ]; then
    codesign --force --options runtime --timestamp --sign "$IDENTITY" "$1"
  else
    codesign --force --options runtime --timestamp=none --sign - "$1"
  fi
}

notarize() {
  local file=$1 out id
  echo "==> notarizing $(basename "$file")"
  if ! out=$(xcrun notarytool submit "$file" --key "$KEY_FILE" --key-id "$APP_STORE_CONNECT_KEY_ID" \
    --issuer "$APP_STORE_CONNECT_ISSUER_ID" --wait 2>&1); then
    printf '%s\n' "$out" >&2
    die "notarytool failed for $(basename "$file")"
  fi
  printf '%s\n' "$out"
  if ! grep -q 'status: Accepted' <<<"$out"; then
    id=$(printf '%s\n' "$out" | sed -n 's/^ *id: //p' | head -1)
    [ -z "$id" ] || xcrun notarytool log "$id" --key "$KEY_FILE" --key-id "$APP_STORE_CONNECT_KEY_ID" \
      --issuer "$APP_STORE_CONNECT_ISSUER_ID" >&2 || true
    die "Apple did not accept $(basename "$file")"
  fi
}

if [ "$NOTARY_SET" = 1 ]; then
  KEY_FILE="$WORK/AuthKey.p8"
  (umask 077 && printf '%s' "$APP_STORE_CONNECT_KEY_P8" | base64 -d > "$KEY_FILE")
fi

echo "==> signing (${IDENTITY:-ad hoc})"
sign "$MACOS_DIR/bc"
sign "$MACOS_DIR/better-code"
sign "$APP"

if [ "$NOTARY_SET" = 1 ]; then
  ditto -c -k --keepParent "$APP" "$WORK/better-code.zip"
  notarize "$WORK/better-code.zip"
  xcrun stapler staple "$APP"
fi

echo "==> dmg"
mkdir -p "$WORK/dmg"
ditto "$APP" "$WORK/dmg/better-code.app"
ln -s /Applications "$WORK/dmg/Applications"
DMG="$OUT/better-code-$VERSION-macos-$LABEL.dmg"
attempt=1
until hdiutil create -quiet -volname "better-code $VERSION" -srcfolder "$WORK/dmg" -format UDZO \
  -imagekey zlib-level=9 -ov "$DMG"; do
  [ "$attempt" -lt 5 ] || die "hdiutil could not create $DMG"
  attempt=$((attempt + 1))
  echo "hdiutil failed (resource busy?), retry $attempt of 5" >&2
  sleep 5
done
if [ -n "$IDENTITY" ]; then
  codesign --force --timestamp --sign "$IDENTITY" "$DMG"
fi
if [ "$NOTARY_SET" = 1 ]; then
  notarize "$DMG"
  xcrun stapler staple "$DMG"
fi

echo "==> archive of bc"
BC_DIR="bc-$VERSION-macos-$LABEL"
mkdir -p "$WORK/$BC_DIR"
cp "$MACOS_DIR/bc" "$WORK/$BC_DIR/bc"
cp LICENSE "$WORK/$BC_DIR/LICENSE"
cp "$WORK/THIRD-PARTY-NOTICES.html" "$WORK/$BC_DIR/THIRD-PARTY-NOTICES.html"
COPYFILE_DISABLE=1 tar -czf "$OUT/$BC_DIR.tar.gz" -C "$WORK" --uid 0 --gid 0 --uname root --gname wheel "$BC_DIR"

echo "==> checksums"
if [ -n "$IDENTITY" ] && [ "$NOTARY_SET" = 1 ]; then
  echo "Developer ID signed, notarized and stapled" > "$OUT/signing.txt"
elif [ -n "$IDENTITY" ]; then
  echo "Developer ID signed, not notarized" > "$OUT/signing.txt"
else
  echo "ad hoc signed, not notarized" > "$OUT/signing.txt"
fi
(cd "$OUT" && shasum -a 256 "$(basename "$DMG")" "$BC_DIR.tar.gz" > SHA256SUMS)

echo "==> verify"
"$ROOT/scripts/verify-package.sh" "$OUT" "$VERSION" "$LABEL"
echo "==> done: $OUT"
ls -lh "$OUT"
