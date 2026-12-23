#!/usr/bin/env bash
# Puts the Developer ID Application certificate in a temporary keychain, or removes it.
# Used by .github/workflows/release.yml and, by hand, before scripts/package.sh.
#
#   scripts/signing-keychain.sh create >> "$GITHUB_ENV"   prints BC_SIGN_IDENTITY and BC_SIGNING_STATE
#   scripts/signing-keychain.sh delete                    removes the keychain and restores the search list
#
# Reads MACOS_CERTIFICATE_P12 (base64 of the .p12) and MACOS_CERTIFICATE_PASSWORD from the
# environment. The password is never printed, and never traced: do not run with set -x.
set -euo pipefail

die() {
  echo "signing-keychain.sh: $*" >&2
  exit 1
}

STATE=${BC_SIGNING_STATE:-}

create() {
  [ -z "$STATE" ] || die "a keychain is already set up in $STATE"
  [ -n "${MACOS_CERTIFICATE_P12:-}" ] || die "MACOS_CERTIFICATE_P12 is not set"
  [ -n "${MACOS_CERTIFICATE_PASSWORD:-}" ] || die "MACOS_CERTIFICATE_PASSWORD is not set"
  STATE=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/bc-signing.XXXXXX")
  # Printed first, so that a failure below still lets the caller run delete.
  echo "BC_SIGNING_STATE=$STATE"
  local keychain="$STATE/signing.keychain-db"
  local keychain_password
  keychain_password=$(openssl rand -hex 24)

  # The search list as it was, so that delete can put it back.
  security list-keychains -d user | sed -e 's/^ *"//' -e 's/"$//' > "$STATE/search-list"
  local existing=()
  local line
  while IFS= read -r line; do
    existing+=("$line")
  done < "$STATE/search-list"

  printf '%s' "$MACOS_CERTIFICATE_P12" | base64 -d > "$STATE/certificate.p12"
  security create-keychain -p "$keychain_password" "$keychain" >&2
  security set-keychain-settings "$keychain" >&2
  security unlock-keychain -p "$keychain_password" "$keychain" >&2
  # -P is visible to other users of the machine for a moment; the runner is ours alone.
  security import "$STATE/certificate.p12" -k "$keychain" -P "$MACOS_CERTIFICATE_PASSWORD" \
    -T /usr/bin/codesign -T /usr/bin/security >&2
  rm -f "$STATE/certificate.p12"
  # The intermediate of Developer ID G2: without it codesign cannot build the chain on a fresh keychain.
  curl -fsSL https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer -o "$STATE/DeveloperIDG2CA.cer"
  security import "$STATE/DeveloperIDG2CA.cer" -k "$keychain" >&2
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$keychain_password" "$keychain" >&2

  security list-keychains -d user -s "$keychain" ${existing[@]+"${existing[@]}"}
  local identity
  identity=$(security find-identity -v -p codesigning "$keychain" \
    | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)
  [ -n "$identity" ] || die "no valid Developer ID Application identity in the certificate"

  printf '%s\n' "$keychain" > "$STATE/keychain-path"
  echo "BC_SIGN_IDENTITY=$identity"
  echo "created keychain with: $identity" >&2
}

delete() {
  [ -n "$STATE" ] && [ -d "$STATE" ] || { echo "no keychain to delete" >&2; exit 0; }
  if [ -f "$STATE/keychain-path" ]; then
    security delete-keychain "$(cat "$STATE/keychain-path")" >/dev/null 2>&1 || true
  fi
  if [ -s "$STATE/search-list" ]; then
    local existing=() line
    while IFS= read -r line; do
      existing+=("$line")
    done < "$STATE/search-list"
    security list-keychains -d user -s ${existing[@]+"${existing[@]}"} >/dev/null 2>&1 || true
  fi
  rm -rf "$STATE"
  echo "removed the temporary keychain" >&2
}

case "${1:-}" in
  create) create ;;
  delete) delete ;;
  *) die "usage: scripts/signing-keychain.sh create|delete" ;;
esac
