# Architecture

better-code is a set of Rust crates in one workspace. The app and the `bcode` command are
two clients of one background process, the core. The core owns everything that runs.

```
better-code (app) ─┐
                   ├─ Unix socket in the data folder ─► core ─► sessions (claude, shells), agents, plans
bcode (CLI) ──────────┘                                      └──► SQLite database (bcode.db)
```

The core starts when a client needs it, and keeps running when the app closes.

## Crates

| Crate | What it holds |
|---|---|
| `bc-proto` | Messages between the core and its clients, and the state types they share. Also where the data folder is decided. |
| `bc-term` | The pseudo-terminal and the terminal emulator, without any UI. |
| `bc-store` | The SQLite database. Only the core opens it. |
| `bc-domain` | The rules of the workflow, plans, memory, guards and settings, without I/O. |
| `bc-agents` | The programs that run agents (backends), their roles and their prompts. |
| `bc-core` | The background process. It does what `bc-domain` says. |
| `bc-client` | The connection to the core, the event stream, and the terminal of a remote session. |
| `bc-cli` | The `bcode` command. `bcode core` runs the core in its process. |
| `bc-app` | The macOS app, built with gpui. |

Rules that hold across the crates:

- The core decides. Clients send requests and show what the core says.
- `bc-domain` does not touch files, sockets or processes. That keeps its rules testable.
- Agents are separate processes. A stalled one is stopped by its process group.

## Where things are

- Data: `BC_HOME` if set, else `~/.bc`. Everything the core writes goes there: the database,
  the socket, the worktrees of plans and the prompts and backends that the user changed.
- Skills: the core gives Claude Code a plugin with the `bcode`, `bcode-plan` and `bcode-memory`
  skills. Nothing is written into your repositories.
- Hooks: each session gets its hooks on the command line (`--settings`). They refuse Claude's questions
  (`AskUserQuestion`), writes of `plan.yml` files in the wrong place, big reads (the read guard), and commits
  that name better-code or an AI. They do not block Claude's own subagents.

## Tests

Tests run with fake programs (`cat`, `sh -c`, a fake `claude` script) and a temporary
`BC_HOME`. The CLI and the core have tests that start a fake core and check what it was asked.
