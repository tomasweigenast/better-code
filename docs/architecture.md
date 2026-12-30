# Architecture

better-code is a set of Rust crates in one workspace. The app and the `bcode` command are
two clients of one background process, the core. The core owns everything that runs.

```
better-code (app) ─┐
                   ├─ Unix socket in the data folder ─► core ─► sessions (claude, shells), agents, plans
bcode (CLI) ───────┘                                         └─► SQLite database (bcode.db)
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
| `bc-telegram` | The Telegram remote control: it decides what goes to the bot and to whom, and talks to Telegram. Used by the core only. |
| `bc-client` | The connection to the core, the event stream, and the terminal of a remote session. |
| `bc-cli` | The `bcode` command. `bcode core` runs the core in its process. |
| `bc-app` | The macOS app, built with gpui. |

Rules that hold across the crates:

- The core decides. Clients send requests and show what the core says.
- `bc-domain` does not touch files, sockets or processes. That keeps its rules testable.
- Agents are separate processes. A stalled one is stopped with its process group and what descends from it.
- `bc-telegram` cannot reach the core's state or its sessions. It only asks for the actions of its closed `Action` enum
  (such as say, answer, approve or interrupt), and the core checks each one again.

## Telegram

`bc-telegram` depends only on `bc-proto` and `bc-domain`. It has three parts: `bot` (a state machine without I/O: an
input gives effects), `render` (the texts, in Telegram's HTML) and `api` (the calls to Telegram, with `curl`). Its
threads are in `runner`.

The core hangs it on: `bc-core/src/telegram.rs` implements the `Host` trait (what the bot may ask, what it may save and
what the app shows), and keeps the bot's memory in the database. The core stays running while the bot is connected.
The one limit of the bot is the `Action` enum in `crates/bc-telegram/src/lib.rs`: a new thing that Telegram can do
needs a new variant there, and a check in the core. See [Telegram](telegram.md).

A decision names what the user was shown, and the core compares it under its lock before it does anything: the
`revision` of a flow, the `mark` of a plan (`bc_domain::waits::plan::mark`), the `stalled_at` of an agent, the `since`
of a turn, the `claude_id` of a conversation. A button only carries a number: what it stands for is in the memory of the
bot (`bot/subject.rs`), and numbers are never used again. What the bot asks before it acts is in `bot/asks.rs`.

What the core does for the app and for Telegram is the same function, and what an approval commits by default is
`bc_domain::approval::Draft` in both. Reading a diff, approving and starting a plan may take a while, so they run in a
thread of their own.

## Where things are

- Data: `BC_HOME` if set, else `~/.bc`. Everything the core writes goes there: the database,
  the socket, the worktrees of plans, the prompts and backends that the user changed, and the
  Telegram token (`telegram.token`, mode `0600`).
- Skills: the core gives Claude Code a plugin with the `bcode`, `bcode-messages`, `bcode-plan` and
  `bcode-memory` skills. Nothing is written into your repositories.
- Hooks: each session gets its hooks on the command line (`--settings`). The `Stop` hook tells whether
  background work of the session still runs (`background_tasks` of its input): then the turn is not over
  (see [Plans](plans.md)). They refuse Claude's questions
  (`AskUserQuestion`), its own subagents (`Agent`, or `Task` in older versions, and
  `Workflow`), writes of `plan.yml` files
  anywhere and of anything in the data folder, big reads (the read guard), and commits that name better-code
  or an AI.
- Messages: a session and the agents that it delegated to write to each other with `bcode message`, and the core tells the
  session when one ends (`bc-core/src/messages.rs`). They are kept in the database until they are read. Whoever works gets
  them from its hooks: `PostToolUse`, and for an agent also `Stop`, which does not let it end with one that it did not read. A
  session that does nothing gets them typed in its terminal, never over a dialog. They are not requests of the user: the
  task of the session does not change. An agent of another backend has no hooks, and is told to run `bcode message ls`.
- What an agent of Claude Code starts with depends on its role:

  | | Agents that read | Agents that edit |
  |---|---|---|
  | Roles | `review`, `read`, `explore`, `analyze`, custom checks, commit messages, memory | `implement`, `tests`, custom checks that edit, conflicts of a merge |
  | Tools | `Read`, `Grep`, `Glob` and `Bash`, with the commands of the role | All, except the ones that start agents or ask you, `ScheduleWakeup`, `ListAgents` and `ReportFindings` |
  | Your MCP servers and skills | No | Yes |
  | Claude Code's own automatic memory | Off | As you have it |

  `CLAUDE.md` is loaded in both. Their `PreToolUse` hook applies the project's read guard to `Read` and `Bash`.
- An agent of a plan that edits gets a hook that keeps it in the folders of its stage. If it uses `Edit`, `Write`,
  `MultiEdit`, `NotebookEdit` or `Bash` and the hook told the core nothing, it is stopped.

## Protocol

The app, the core and the `bcode` command talk over a socket in `BC_HOME`, with a protocol
version (`PROTOCOL` in `crates/bc-proto`). A client and a core of another protocol version
do not work together: the command says so, and the app offers a restart of the core.

## Prompts

The prompts in `crates/bc-agents/prompts` are written in English. Where a prompt is about the
answer, it asks for the answer in the language of the request (or of the project's
documentation, for memories). Prompts that ask for JSON say so and reply with JSON only.
Users can see and change them with `bcode config prompts`, and `bcode config prompts reset <name>` restores one.

## Accepted risks

A check can report a risk (a note of kind `risk`). When a check finds only risks, the user
has answered them, and a review's verdict is not a test failure, the check passes, and the
answer is kept as the settled risk. The reviewers are told the settled risks by id, so they
do not raise the same one again. A failed test is never settled by an answer: it stays a failure.
A risk that the user did not answer yet stops the plan and waits in the Inbox.

## Dismissed risks

Whoever does the work can say that a risk is not real, with `bcode note dismiss <risk> --body "<why>"`. It is
the word of the author, not an answer of the user, so it is kept apart (`Flow::dismissed`) and nothing is settled:

- The next review gets the risk and the reason. If it reports the risk again, it is a risk like any other.
- If it does not, the work goes to the approval, which shows the risk and the reason. With `auto-approve`, or in a
  stage with `on_done: auto`, it waits for the user.
- Only an open risk can be dismissed, and not one of a tests check that says that a test fails.
