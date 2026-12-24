# better-code

macOS app (Rust + gpui) and `bcode` command that run and orchestrate Claude Code sessions. README.md is for users, `docs/` has the details, CONTRIBUTING.md how to build and test.

## Rules
- Before finishing: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. CI runs the tests with `scripts/test-isolated.sh`: they can't depend on the machine.
- Conventional Commits, no AI attribution/trailers. Never push/tag/merge/publish without explicit OK.
- Data lives in `~/.bc`; `BC_HOME` overrides it. Test with fake commands (`cat`, `sh -c`) instead of a real `claude` session, and with `BC_HOME` set to a temporary directory: never against the real folder.
- UI text in English.
- Nothing about better-code may end up in the user's repos: no files, and no trace in branches, commits or PRs.
- A command, setting or button that changes also changes in README.md, `docs/` and `skills/`.

## Layout
- `crates/bc-proto` protocol and state types, shared by all; `bc-term` PTY + emulator + UI-neutral `Frame`; `bc-store` SQLite (only the core opens it); `bc-domain` rules of the workflow, settings and guards, without I/O; `bc-agents` backends, roles and prompts of agents; `bc-core` background process (`flow.rs` does what `bc-domain` says); `bc-client` connection, `watch`, `RemoteTerminal` and the installed `bcode` command; `bc-cli` the `bcode` command (also runs the core: `bcode core`); `bc-app` gpui app.
- `skills/` the skills better-code gives to its Claude sessions: all of them are delivered.
- `scripts/package.sh` makes the .app and the .dmg, the same way here and in CI.
- `gpui-kit` is pinned to an exact version and re-exports gpui: import from `gpui_kit`, never from `gpui`. Update it on purpose, together with `rust-toolchain.toml`.
- Drive the real app from a script: build with `--features driver` and set `GPUI_KIT_DRIVER=stdin` (commands `click`, `type`, `key`, `scroll`, `screenshot`...). It uses the user's real clipboard. `BC_DEMO=1` shows made-up data.

## Releases
release-please writes the version and CHANGELOG.md from the commits, in a pull request: don't edit them by hand. Merging it publishes the release: see `docs/releasing.md`.

## Skills
Before writing Rust read `rust-best-practices`; before touching `bc-app`, `gpui-kit` (its Coding Guides) and `gpui-kit-design-guides`. They are third-party (see `skills-lock.json`): where they disagree with this file, this file wins.
