# Contributing

Thanks for looking. This is a small project. Changes are welcome when they keep it simple and safe.

## Build and test

The app needs macOS. The core and the command also build on Linux and Windows. The toolchain is pinned in
`rust-toolchain.toml`, and `rustup` installs it on first use.

```sh
cargo build --workspace
cargo test --workspace
```

Before you send a change, these must pass:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI also runs:

- `scripts/test-isolated.sh`: the tests with an empty `HOME`, a short `PATH`, no git config and no
  locale of yours. It fails if a test depends on your machine, or writes under `~/.bc`.
- `cargo deny check`: the licenses and the advisories of the dependencies (`deny.toml`, `about.toml`).
- The build on Linux and Windows.

Run `scripts/test-isolated.sh` before you send a change that adds a test with a file, a path or an
environment variable.

### Tests

- Tests use fake programs instead of a real Claude Code session: `cat`, `sh -c`, or a fake `claude`
  script set with `BC_CLAUDE`.
- Tests set `BC_HOME` to a temporary folder. A test must never read or write your real data folder.
  Socket paths are short on macOS, so create temporary folders in `/tmp`, as the existing tests do.
- A test must not depend on the machine: no network, no real `claude`, no fixed paths of your computer.

## Package the app locally

```sh
scripts/package.sh --native-only   # this Mac's architecture only; quick
scripts/package.sh                 # universal (arm64 and x86_64), as CI does
scripts/verify-package.sh target/package <version> universal
```

The package goes to `target/package`: the app, the `.dmg`, the archive of the command and `SHA256SUMS`.
The app icon is `assets/icon/AppIcon.icns`. After you change its drawings, run `scripts/icon.sh`
(it needs `rsvg-convert`, from `brew install librsvg`), and commit the result.

## The app and the driver

Build the app with the driver feature, and drive it from a script:

```sh
cargo build -p bc-app --features driver
GPUI_KIT_DRIVER=stdin target/debug/better-code
```

The driver accepts commands such as `click`, `type`, `key`, `scroll` and `screenshot`. It uses your real
clipboard, so keep that in mind.

### The demo

`BC_DEMO=1` starts the app with made-up sessions, projects and plans, and no core. Use it to look at the UI
or to take screenshots:

```sh
BC_DEMO=1 GPUI_KIT_DRIVER=stdin target/debug/better-code
```

The demo data must not contain names, paths or data of real people or machines. `docs/screenshots/capture.sh`
takes the README screenshots from the demo.

## Layout

- `crates/bc-proto`: messages and state types shared by all.
- `crates/bc-term`: the terminal, without UI.
- `crates/bc-store`: the database. Only the core opens it.
- `crates/bc-domain`: the rules, without I/O.
- `crates/bc-agents`: backends, roles and prompts.
- `crates/bc-core`: the background process.
- `crates/bc-client`: connection to the core.
- `crates/bc-cli`: the command line.
- `crates/bc-app`: the app.
- `skills/`: the skills that better-code gives to Claude sessions.
- `scripts/`: packaging, signing, the icon and the isolated tests.

See [docs/architecture.md](docs/architecture.md).

## Rules

- Conventional Commits: `feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `chore:`.
- No AI attribution or co-author trailers in commits, branches or pull requests.
- Commits are small. Each one passes the three checks above.
- UI text is in English.
- Nothing about better-code may end up in a user's repository: no files, hooks or branch names.
- `gpui-kit` is pinned. Import gpui through `gpui_kit`, never from `gpui` directly. Update it on purpose,
  together with `rust-toolchain.toml`.
- A command, setting or button that changes also changes in the README, in `docs/` and in `skills/`.
- Read the skills named in `CLAUDE.md` before you change Rust code or the app.

## How a change gets in

1. Open an issue first if the change is big, or changes a behavior.
2. Work on a branch from `main`, with small commits.
3. Open a pull request. CI must pass on macOS, Linux and Windows.
4. A maintainer reviews it.

Do not change the version in `Cargo.toml` or `CHANGELOG.md`: release-please writes both from the commits, so
use [Conventional Commits](https://www.conventionalcommits.org). A maintainer publishes a release by merging its
pull request, as described in [docs/releasing.md](docs/releasing.md).

## Docs

The README is for people who use better-code. Long explanations go in `docs/`. When a command changes, change
the docs that show it, and run it again as written.
