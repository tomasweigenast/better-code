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
| `bc-domain` | the rules of the workflow and its guards, without I/O |
| `bc-agents` | the programs that run agents, their roles and prompts |
| `bc-core` | sessions, hooks and engines |
| `bc-client` | connection to the core, remote terminals |
| `bc-cli` | the `bc` command |
| `bc-app` | the app (gpui) |

## From a task to its commits

Tasks wait in a queue for each project (Tasks in the app, `bc queue`). A session
of Claude takes one and says that it finished with `bc ready`. Then bc:

1. Runs the checks: a review, tests, and any others that the project has. Groups
   run one after the other, the checks of a group at the same time.
2. Sends what they find back to the session, for two rounds by default.
3. Asks for approval in the Inbox with the diff and a commit message for each
   repository. What had changed before the task is marked and left out.
4. Commits, clears the conversation and starts the next task.

Agents see the changes with `bc diff`: the list of files of every repository, and
then each file, in parts if it is long. The approval shows which files the review
did not open and what a check was not allowed to do, and then nothing is approved
by itself. The commit messages come from an agent of their own, from the session
that did the work, or from you: `bc config set messages agent|session|user`.

A risk that is still there after the last round always waits for the user, and
a task never pushes, tags or merges. Before each commit, a guard refuses
messages, branches and files that mention better-code or an AI. Each project
changes all this in Settings > Workflow or with `bc config`.

Every step is saved: after a crash, it goes on where it was.

## Plans

A plan splits a big piece of work in stages. Ask Claude for one (it has a skill for
it) or write its `plan.yml`:

```yaml
name: orders
title: Order history
stages:
  - id: contract
    prompt: Add the types of the order history to both sides.
    folders: [api, web]
    commit: {message: "feat(orders): add the types of the history"}
  - id: endpoint
    prompt: Serve GET /customers/:id/orders with those types.
    folders: [api]
    depends_on: [contract]
    commit: {message: "feat(orders): list the orders of a customer"}
  - id: page
    prompt: Show the orders in the page of the customer.
    folders: [web]
    depends_on: [contract]
    commit: {message: "feat(orders): show the history"}
```

```sh
bc plan validate plan.yml       # what would run, when, and who does it
bc plan submit plan.yml --start
bc plan status orders
```

`api` and `web` are folders of the project, each one a repository here. The contract
goes first; then the endpoint and the page run at the same time. Each stage works in
worktrees of its own, on `wip/` branches, done by Claude in a terminal or by an agent
of any backend, with the same checks as a task.

When all are done, bc merges them apart in every repository and runs the tests. Your
branches move only if every repository is fine: all of them, or none. If you have
changes in the way it stops, and goes on with `bc plan retry orders`. Conflicts go to
an agent that asks you when in doubt. It pushes and opens PRs only if the plan says so
(`push` or `pr` in its `finish`), and work that is nowhere else is never removed without `--force`.

In the app a plan is a graph. Click a stage to see its prompt, its checks, who worked
on it and what it changed in each repository, or to edit it, hand it over to another
agent, try it again or cancel it. The last card shows the end, one repository at a
time. What a plan needs from you is in the Inbox.

## Memory

Each project can remember decisions, conventions, gotchas and facts, so that nobody finds
them out twice. It is off until you turn it on:

```sh
bc memory enable                        # for all projects; `disable` keeps what is saved
bc memory add --title "Amounts are int64 cents" --type decision --topic billing/amounts < why.txt
bc memory search "cómo se guardan los montos"
bc memory pending                       # what agents propose
bc memory approve --all
```

It is in the same database as the rest: nothing else runs and nothing is downloaded. A
memory belongs to a project, and can be about only one of its folders.

- **Only you save.** Agents propose; you approve in the Inbox, in the Memory of the project,
  or here. Every memory keeps what it said before (`bc memory get m12 --history`).
- **Where they come from.** Claude proposes while it works. When a task, a stage, a session
  or an agent ends, a cheap agent reads what was asked, said and done and proposes too (`--no-extract` stops
  that). `bc memory scan --focus auth` sends one to read the project.
- **Who gets them.** New sessions and agents, also those of plans, start with the pinned ones
  and those that look relevant, as notes that can be out of date.
- **Search** looks for the words, in Spanish and English, with or without accents. If they say
  little, it asks a small model to choose, which costs a fraction of a cent. If that fails or
  takes long, the words decide. `--text`, or `--no-model-search` for all, never asks.
- **Secrets** (tokens, keys, passwords in URLs) are removed before anything is saved, looked for
  or sent to a model, and from what is kept of the agents: what they were asked, their
  transcripts and answers. The agent itself gets what you wrote. It goes by their shape: don't
  write them there. The `plan.yml` of a plan is saved as you wrote it.

If the memory fails or is slow, the work goes on without it. `bc memory log` says what it did.

## Costs

`bc usage`, and Usage in the app, show what the work cost by day, project, plan, stage, task,
session, agent, role or model:

```sh
bc usage --by plan --since 7d
```

Dollars are an **estimate** of Claude Code, not what you are billed. Agents say what they used
when they end. Sessions of Claude tell the core with OpenTelemetry, which only listens on
`127.0.0.1`; if you already have OpenTelemetry configured, bc leaves it alone and reads the cost
from the status line. What a backend does not say is shown as "no data", never as zero.
`bc config general set telemetry off` turns it off.

## Settings

Everything is in Settings in the app, and the same with `bc config`:

```sh
bc config general                       # memory, telemetry, how long things are kept
bc config                               # what the project does with tasks
bc config prompts                       # what agents are told; set, reset
bc backends ls                          # what runs agents; `presets` has ready ones
bc config export bc.yml                 # all of it in a file, for another computer
bc config import bc.yml
```

The file has the environment of your backends as you wrote it, also a key if there is one.

A prompt that would not work is not saved, and bc says why. The activity log is kept for 90 days
and what agents did for 30, unless you change it.

## Development

```sh
cargo test --workspace
cargo run -p bc-app
```

The toolchain is pinned in `rust-toolchain.toml`. Data goes to
`~/.better-code-next`, or to `$BC_HOME`.
