# better-code

Native rewrite (Rust + gpui) of better-code. The Go version is on `main`: read it with `git show main:<path>` when porting behavior.

## Rules
- Before finishing: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Conventional Commits, no AI attribution/trailers. Never push/tag/merge without explicit OK.
- Test with fake commands (`cat`, `sh -c`) instead of a real `claude` session, and with `BC_HOME` set to a temporary directory. `~/.better-code` belongs to the Go version: never write there.
- UI text in English.
- Nothing about better-code may end up in the user's repos: no files, and no trace in branches, commits or PRs.

## Layout
- `crates/bc-proto` protocol and state types, shared by all; `bc-term` PTY + emulator + UI-neutral `Frame`; `bc-store` SQLite (only the core opens it); `bc-domain` rules of the workflow, settings and guards, without I/O; `bc-agents` backends, roles and prompts of agents; `bc-core` background process (`flow.rs` does what `bc-domain` says); `bc-client` connection, `watch` and `RemoteTerminal`; `bc-cli` the `bc` command (also runs the core: `bc core`); `bc-app` gpui app.
- `skills/` the skills bc gives to its Claude sessions.
- `gpui-kit` is pinned to an exact version and re-exports gpui: import from `gpui_kit`, never from `gpui`. Update it on purpose, together with `rust-toolchain.toml`.
- Drive the real app from a script: build with `--features driver` and set `GPUI_KIT_DRIVER=stdin` (commands `click`, `type`, `key`, `scroll`, `screenshot`...). It uses the user's real clipboard.

## Skills
Before writing Rust read `rust-best-practices`; before touching `bc-app`, `gpui-kit` (its Coding Guides) and `gpui-kit-design-guides`. They are third-party (see `skills-lock.json`): where they disagree with this file, this file wins.
