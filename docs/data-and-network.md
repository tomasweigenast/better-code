# Data and network

## Where the data is

| What | Where |
|---|---|
| The database, the activity log, the plans' files, the worktrees of plans, the plugin of skills, the settings you changed | `~/.bc` |
| Another folder | the path in `BC_HOME`, when that variable is set. It always wins. |

`BC_HOME` is read on every start. An empty `BC_HOME` counts as not set, so it is the same as leaving it out. For a test, use a temporary folder:

```sh
BC_HOME=$(mktemp -d /tmp/bc-test.XXXX) bcode project ls
```

better-code never reads or changes `~/.better-code`, the data of earlier versions.

## What better-code writes into your repositories

Nothing that names better-code ends up in your repositories, their branches, commits or pull requests.
The guard refuses commit messages and branch names that do, and it can be turned off per project only with
`bcode config set guard off`.

Git objects are the only thing better-code adds, and only while a plan runs:

- **Worktrees** of the stages, in `~/.bc/worktrees/<plan>/`. They are outside your repository. Git records
  them in the repository's `.git` folder until they are removed.
- **Branches** `wip/<plan>-<stage>`, one per stage, in each repository the stage changes. They are temporary.
- **The merge** is done in a worktree of its own (`~/.bc/worktrees/<plan>/end/`). Your branches move only when
  every repository is fine.

When a plan ends, its `clean` step removes the worktrees and the `wip/` branches. A branch that holds work that
exists nowhere else, or a pull request, stays, and better-code says where. `bcode plan clean <plan>` does the same at any time.

Claude gets its settings and its skills without a file in your repository: hooks are passed on the command line
(`--settings`), and the skills are a plugin folder in `~/.bc/plugin` (`--plugin-dir`).

better-code reads the conversations that Claude Code keeps in `~/.claude/projects`, to resume a session and to find
memories. It does not write there.

## What leaves your machine

| Who | What is sent | When |
|---|---|---|
| Claude Code | Your prompts, the files it reads, and its answers. | Whenever a session or an agent runs. |
| A backend (opencode, codex, gemini, or your own command) | What it is given: the brief, the files, the answer. | When an agent uses that backend. Each backend sends to its own service. |
| Memory model (Claude `haiku` by default) | A search, or the start of a task, with a list of memories. Secrets are removed first. | When an agent starts or a session takes a task, for a search that finds little, for `bcode memory keywords --fill`, an extraction or a scan. Off with `memory-model-search off`, or with `--text` for one search. |
| `gh` (GitHub CLI) | The branch and the text of a pull request. | Only when a plan asks for a pull request (`pr` in its `finish`). Its branch is pushed first, when the plan asks for `push` or `pr`. |
| GitHub API | One request a day, from the app only, to read the latest release, so it can show that a newer version exists. Nothing about you is sent. | Once a day. Off with `bcode config general set check-updates off`, or in **Settings → Updates**. Nothing is downloaded or installed. |

Things that stay on your machine:

- The OpenTelemetry listener that receives the cost numbers from Claude Code. It listens only on `127.0.0.1`.
  Off with `bcode config general set telemetry off`.
- The core's socket, in the data folder.

## The core

The core is a background process. It runs while a client is connected, or while a session,
an agent or a plan is working. It stops by itself about a minute after nothing is left.

- `bcode core stop` stops it when nothing runs. It refuses otherwise.
- `bcode core stop --force` stops it with sessions running. The core ends the processes of its
  terminals, so the sessions' processes end too.

When the core starts again (the next `bcode` command, or the app), it restores what was running.
What we saw, with a fake `claude` that writes its process id and its arguments:

| What | After a forced stop and a new start |
|---|---|
| Claude session | Its process is started again, with the same session id. If Claude has a saved conversation for it, it resumes it (`--resume`). Without one, it starts a new conversation with that id (`--session-id`). The fake has no conversation, so we saw `--session-id`. The `--resume` branch is in the code (`claude.rs`, `has_conversation`), not run here. |
| Shell session (`--shell`) | Not started again. Listed as `interrupted`. We saw this. |
| Agent (`bcode delegate`, a plan's agent) | Marked interrupted, not started again. From the code (`interrupt_agents`); not run. |
| Plan stage that was running | Marked interrupted. Nothing restarts it by itself; `bcode plan retry <plan> <stage>` does. From the code (`plans/stage.rs`); not run. |
| Task of the queue in a workflow | Not tested. |

`bcode ls -a` shows what came back, and its state.

## What the app does not do

- It does not sign in to anything.
- It does not upload crash reports or usage statistics.
- It does not install a login item or a LaunchAgent.

## Secrets

Before text reaches the database, a memory search, a memory model or an extraction, better-code removes what looks
like a secret: tokens, keys, passwords, and passwords in URLs. The agent itself gets what you wrote.
