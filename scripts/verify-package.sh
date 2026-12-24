#!/usr/bin/env bash
# Checks what scripts/package.sh wrote: architectures, minimum macOS, linked libraries,
# no driver and no paths of the build machine, the Info.plist, the signatures, the
# version printed by bcode, the .dmg mounted read only, the archive and SHA256SUMS.
#
#   scripts/verify-package.sh <package dir> <version> <universal|arm64|x86_64>
set -euo pipefail

OUT=${1:?usage: verify-package.sh <package dir> <version> <label>}
VERSION=${2:?usage: verify-package.sh <package dir> <version> <label>}
LABEL=${3:?usage: verify-package.sh <package dir> <version> <label>}
BC_DIR="bcode-$VERSION-macos-$LABEL"
DMG="$OUT/better-code-$VERSION-macos-$LABEL.dmg"
TAR="$OUT/$BC_DIR.tar.gz"
APP="$OUT/better-code.app"

die() {
  echo "verify-package.sh: FAILED: $*" >&2
  exit 1
}
ok() { echo "ok: $*"; }

case "$LABEL" in
  universal) EXPECTED_ARCHS="arm64 x86_64" ;;
  arm64) EXPECTED_ARCHS="arm64" ;;
  x86_64) EXPECTED_ARCHS="x86_64" ;;
  *) die "unknown label $LABEL" ;;
esac

WORK=$(mktemp -d "${TMPDIR:-/tmp}/bc-verify.XXXXXX")
MNT="$WORK/mnt"
mkdir -p "$MNT"
cleanup() {
  if [ -d "$MNT" ] && grep -q " on $MNT " <<<"$(mount)"; then
    hdiutil detach -quiet "$MNT" >/dev/null 2>&1 || hdiutil detach -force -quiet "$MNT" >/dev/null 2>&1 || true
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT

# Works for a bundle, a folder with the executables and the .dmg.
check_binary() {
  local bin=$1 arch archs
  archs=$(lipo -archs "$bin")
  for arch in $EXPECTED_ARCHS; do
    case " $archs " in *" $arch "*) ;; *) die "$bin has no $arch slice (has: $archs)" ;; esac
  done
  [ "$(wc -w <<<"$archs" | tr -d ' ')" = "$(wc -w <<<"$EXPECTED_ARCHS" | tr -d ' ')" ] || die "$bin has unexpected slices: $archs"
  for arch in $EXPECTED_ARCHS; do
    grep -q 'minos 13.0' <<<"$(vtool -arch "$arch" -show-build "$bin")" || die "$bin ($arch) does not say minos 13.0"
    otool -arch "$arch" -L "$bin" | tail -n +2 | awk '{print $1}' | while read -r lib; do
      case "$lib" in
        /System/Library/*|/usr/lib/*) ;;
        *) echo "unexpected library in $bin ($arch): $lib" >&2; exit 1 ;;
      esac
    done || die "$bin links outside the system"
  done
  if grep -aq 'GPUI_KIT_DRIVER' "$bin"; then die "$bin has the driver feature"; fi
  if grep -aqF "$HOME/" "$bin"; then die "$bin carries the home directory of the build machine"; fi
  if grep -aq '/Users/' "$bin"; then die "$bin carries a /Users path"; fi
  ok "$(basename "$bin"): $archs, minos 13.0, system libraries only, no driver, no build paths"
}

check_signature() {
  local target=$1
  codesign --verify --deep --strict --verbose=2 "$target" >/dev/null 2>&1 || die "codesign --verify fails for $target"
  local info
  info=$(codesign -dv "$target" 2>&1 || true)
  if grep -q 'Authority=Developer ID Application' <<<"$info"; then
    grep -Eq 'flags=0x[0-9a-f]+\([^)]*runtime' <<<"$info" || die "$target is not signed with the hardened runtime"
    ok "$(basename "$target"): Developer ID, hardened runtime"
  else
    grep -Eq 'flags=0x[0-9a-f]+\([^)]*runtime' <<<"$info" || die "$target has no hardened runtime"
    ok "$(basename "$target"): ad hoc signature, hardened runtime"
  fi
}

check_plist() {
  local plist=$1
  plutil -lint "$plist" >/dev/null || die "plist does not lint: $plist"
  [ "$(plutil -extract CFBundleShortVersionString raw -o - "$plist")" = "$VERSION" ] || die "CFBundleShortVersionString is not $VERSION"
  [ "$(plutil -extract CFBundleVersion raw -o - "$plist")" = "${VERSION%%-*}" ] || die "CFBundleVersion is not ${VERSION%%-*}"
  [ "$(plutil -extract CFBundleIdentifier raw -o - "$plist")" = "dev.better-code.app" ] || die "bundle id changed"
  ok "Info.plist $VERSION, bundle id dev.better-code.app"
}

check_bundle() {
  local app=$1
  check_plist "$app/Contents/Info.plist"
  check_binary "$app/Contents/MacOS/better-code"
  check_binary "$app/Contents/MacOS/bcode"
  for f in AppIcon.icns LICENSE THIRD-PARTY-NOTICES.html; do
    [ -s "$app/Contents/Resources/$f" ] || die "missing Contents/Resources/$f"
  done
  check_signature "$app/Contents/MacOS/bcode"
  check_signature "$app/Contents/MacOS/better-code"
  check_signature "$app"
}

echo "==> bundle"
check_bundle "$APP"

echo "==> version printed by bcode"
# Only --version: nothing that starts a core or reads a data folder.
PRINTED=$(env -i HOME="$WORK/home" BC_HOME="$WORK/bc-home" LANG=C.UTF-8 PATH=/usr/bin:/bin "$APP/Contents/MacOS/bcode" --version)
[ "$PRINTED" = "bcode $VERSION" ] || die "bcode --version printed '$PRINTED'"
ok "$PRINTED"

echo "==> dmg (mounted read only)"
[ -s "$DMG" ] || die "missing $DMG"
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$MNT" "$DMG" >/dev/null || die "cannot mount $DMG"
[ -d "$MNT/better-code.app" ] || die "the .dmg has no better-code.app"
[ "$(readlink "$MNT/Applications")" = "/Applications" ] || die "the .dmg has no link to /Applications"
check_bundle "$MNT/better-code.app"
[ -z "$(find "$MNT" -maxdepth 1 -mindepth 1 ! -name better-code.app ! -name Applications)" ] || die "unexpected files in the .dmg"
ok "$(basename "$DMG"): app and link to /Applications, read only"
hdiutil detach -quiet "$MNT" || hdiutil detach -force -quiet "$MNT" || die "cannot unmount $MNT"

if [ "$(cat "$OUT/signing.txt" 2>/dev/null)" != "ad hoc signed, not notarized" ]; then
  echo "==> Gatekeeper (signed build)"
  grep -q 'accepted' <<<"$(spctl --assess --type execute -vv "$APP" 2>&1)" || die "spctl rejects $APP"
  xcrun stapler validate "$APP" >/dev/null || die "the app has no notarization ticket"
  grep -q 'accepted' <<<"$(spctl --assess --type open --context context:primary-signature -vv "$DMG" 2>&1)" || die "spctl rejects $DMG"
  xcrun stapler validate "$DMG" >/dev/null || die "the .dmg has no notarization ticket"
  ok "spctl accepts the app and the .dmg; tickets stapled"
fi

echo "==> archive of bcode"
LISTING=$(tar -tzf "$TAR")
EXPECTED_LISTING=$(printf '%s\n' "$BC_DIR/" "$BC_DIR/LICENSE" "$BC_DIR/THIRD-PARTY-NOTICES.html" "$BC_DIR/bcode")
[ "$(printf '%s\n' "$LISTING" | sort)" = "$(printf '%s\n' "$EXPECTED_LISTING" | sort)" ] || die "archive content: $LISTING"
tar -xzf "$TAR" -C "$WORK"
check_binary "$WORK/$BC_DIR/bcode"
PRINTED=$(env -i HOME="$WORK/home" BC_HOME="$WORK/bc-home" LANG=C.UTF-8 PATH=/usr/bin:/bin "$WORK/$BC_DIR/bcode" --version)
[ "$PRINTED" = "bcode $VERSION" ] || die "bcode from the archive printed '$PRINTED'"
ok "$BC_DIR.tar.gz: bcode, LICENSE, THIRD-PARTY-NOTICES.html"

echo "==> checksums"
(cd "$OUT" && shasum -a 256 -c SHA256SUMS >/dev/null) || die "SHA256SUMS does not match"
ok "SHA256SUMS"
echo "verify: all checks passed"
