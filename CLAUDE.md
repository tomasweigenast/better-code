# better-code

macOS app (Rust + gpui) and `bcode` command that run and orchestrate Claude Code sessions. Both are clients of one background process, the core, which owns the sessions, agents, plans and the database. Details in `docs/architecture.md`.

## Crates
- `bc-proto`: protocol and state types, shared by all.
- `bc-term`: PTY and terminal emulator, without UI.
- `bc-store`: SQLite. Only the core opens it.
- `bc-domain`: rules of the workflow, plans, memory, settings and guards. No I/O.
- `bc-agents`: backends, roles and prompts of agents.
- `bc-core`: the core. Does what `bc-domain` decides.
- `bc-telegram`: the Telegram remote control. Decides what goes to the bot and to whom, and talks to Telegram. Used by the core only.
- `bc-client`: connection to the core, and the install of `bcode`.
- `bc-cli`: the `bcode` command. `bcode core` runs the core.
- `bc-app`: the app.

`skills/` has the skills delivered to the Claude sessions of the users, not the ones for working on this repo.

## Before finishing
```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Rules
- Nothing about better-code may end up in the user's repos: no files, and no trace in branches, commits or PRs.
- Tests can't depend on the machine: fake commands (`cat`, `sh -c`) instead of `claude`, and `BC_HOME` in a temporary directory, never the real `~/.bc`. CI runs them with `scripts/test-isolated.sh`.
- Import gpui from `gpui_kit`, never from `gpui`. `gpui-kit` is pinned: update it only on purpose, together with `rust-toolchain.toml`.
- UI text and docs in English.
- A command, setting or button that changes also changes in `docs/`, `skills/` and, if it is there, README.md.
- Conventional Commits, no AI attribution or trailers. Never push, tag, merge or publish without explicit OK.
- Don't edit the version or CHANGELOG.md: release-please writes them (see Releases).

## Releases
- Each push to `main` updates the release PR, `chore(main): release <version>`. Merging it publishes: `release.yml` makes the tag and a draft, builds, and publishes. It runs the checks first only if the PR was not green or was behind `main`: update its branch before merging to skip them.
- `feat` makes a minor version, `fix` and `perf` a patch, `!` or `BREAKING CHANGE:` a major. `Release-As: 2.0.0` in a commit footer forces one.
- Before merging: CI green, and try the `.dmg` that the **macOS package (unsigned)** job of the PR keeps for 3 days.
- If the checks fail after the merge, fix it in `main`: the next push makes the tag and the draft, but does not build. For that, or if it fails after the tag: `gh workflow run release.yml --ref v1.2.3`.
- A published release is never changed: publish a new version.
- Without the signing secrets the build is signed ad hoc and macOS blocks its first start. To notarize, set the five `MACOS_CERTIFICATE_*` and `APP_STORE_CONNECT_*` secrets of `release.yml`, all or none.

## Skills to read first
- Rust: `rust-best-practices`.
- `bc-app`: `gpui-kit` (its Coding Guides) and `gpui-kit-design-guides`.

They are third-party: where they disagree with this file, this file wins.

## Running the app
`BC_DEMO=1` shows made-up data, without a core. To drive it from a script, build with `--features driver` and set `GPUI_KIT_DRIVER=stdin`; it uses the user's real clipboard. See CONTRIBUTING.md.
