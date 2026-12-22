# better-code

Native app that runs and orchestrates Claude Code: projects with one or more
folders, the terminals where `claude` runs, agents, workflows and plans.

This branch is a rewrite in Rust and is not usable yet. The current version
(Go) is on `main`.

## How it works

```
better-code (app) ─┐
                   ├─ Unix socket ─► bc core ─► terminals (claude, shells) and agents
bc (CLI, hooks) ───┘                    └─────► bc.db (SQLite)
```

The core is a background process that the app or the CLI starts when needed.
Closing the app leaves everything running.

| Crate | Contents |
|---|---|
| `bc-proto` | messages between the core and its clients |
| `bc-term` | PTY and terminal emulator, without UI |
| `bc-store` | the database |
| `bc-core` | sessions, hooks and engines |
| `bc-client` | connection to the core, remote terminals |
| `bc-cli` | the `bc` command |
| `bc-app` | the app (gpui) |

## Development

```sh
cargo test --workspace
cargo run -p bc-app
```

The toolchain is pinned in `rust-toolchain.toml`. Data goes to
`~/.better-code-next`, or to `$BC_HOME`.
