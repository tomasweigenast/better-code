# Contributing

Open an issue first if the change is big or changes a behavior. Then work on a branch from `main` and open a
pull request. [docs/architecture.md](docs/architecture.md) explains how the code is organized.

## Build and test

The app needs macOS. The core and the command also build on Linux and Windows. `rustup` installs the right
toolchain on first use.

```sh
cargo build --workspace
```

These must pass before you send a change:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI also builds on Linux and Windows, checks the dependencies with `cargo deny check`, and runs
`scripts/test-isolated.sh`: the tests with an empty `HOME` and none of your configuration. Run it yourself if
you add a test that uses files, paths or environment variables.

CI runs only the checks that the changed files need: a change to the docs alone runs none. `scripts/ci-scope.sh` decides
it, and a file it does not know runs all of them. A release always runs all of them.

Tests can't depend on the machine:

- No network and no real `claude`. Use `cat`, `sh -c`, or a fake `claude` script set with `BC_CLAUDE`.
- Set `BC_HOME` to a temporary folder in `/tmp`. Socket paths are short on macOS, so longer ones fail.

## Run the app

```sh
cargo build --workspace
target/debug/better-code
BC_DEMO=1 target/debug/better-code    # made-up data, without a core
```

To drive it from a script, build it with the `driver` feature. It reads commands such as `click`, `type`, `key`,
`scroll` and `screenshot` from standard input, and it uses your real clipboard.

```sh
cargo build -p bc-app --features driver
BC_DEMO=1 GPUI_KIT_DRIVER=stdin target/debug/better-code
```

`docs/screenshots/capture.sh` takes the README screenshots from the demo. The demo must not have data of real
people or machines.

## Package it

```sh
scripts/package.sh --native-only   # only for this Mac; quick
scripts/package.sh                 # universal, as CI does
```

The result goes to `target/package`. After you change the drawings of the icon, run `scripts/icon.sh`
(it needs `brew install librsvg`) and commit the result.

## Rules

- [Conventional Commits](https://www.conventionalcommits.org), small, without AI attribution or co-author trailers.
- Nothing about better-code may end up in a user's repository: no files, hooks, commits or branch names.
- UI text and docs are in English.
- When a command, setting or button changes, change it in `docs/`, in `skills/` and, if it is there, in the README.
- Import gpui from `gpui_kit`, never from `gpui`. `gpui-kit` is pinned: update it on purpose, together with
  `rust-toolchain.toml`.
- Do not change the version or `CHANGELOG.md`: release-please writes them.
