#!/usr/bin/env bash
# Says which checks of ci.yml the changed files need, as "name=true|false" lines.
#
#   git diff --name-only --no-renames <base> <head> | scripts/ci-scope.sh
#   scripts/ci-scope.sh all
#
# A file that is not known here needs every check: forgetting one costs minutes, not a bug.
set -euo pipefail

rust=false      # lint, tests, and the builds for Linux and Windows
tests=false     # the macOS tests
package=false   # the macOS package
deps=false      # cargo-deny
workflows=false # actionlint, zizmor and shellcheck

all() {
  rust=true tests=true package=true deps=true workflows=true
}

if [ "${1:-}" = all ]; then
  all
else
  while IFS= read -r file; do
    case $file in
      # Not read by any build or test. skills/ is: it is compiled into the binaries.
      docs/* | .claude/* | .agents/* | skills-lock.json | .gitignore | .github/dependabot.yml) ;;
      README.md | CHANGELOG.md | CONTRIBUTING.md | CLAUDE.md) ;;
      release-please-config.json | .release-please-manifest.json) ;;

      Cargo.toml | Cargo.lock | crates/*/Cargo.toml) rust=true tests=true package=true deps=true ;;
      crates/* | skills/*) rust=true tests=true package=true ;;
      deny.toml) deps=true ;;

      assets/* | about.toml | about.hbs | LICENSE) package=true ;;
      scripts/package.sh | scripts/verify-package.sh) package=true workflows=true ;;
      scripts/test-isolated.sh) tests=true workflows=true ;;
      scripts/release-notes.sh | scripts/signing-keychain.sh | scripts/icon.sh) workflows=true ;;
      .github/workflows/release.yml) workflows=true ;;

      *) all ;;
    esac
  done
fi

printf '%s\n' "rust=$rust" "tests=$tests" "package=$package" "deps=$deps" "workflows=$workflows"
