# Data and network

## Where the data is

| What | Where |
|---|---|
| The database, the activity log, the plans' files, the worktrees of plans, the plugin of skills, the settings you changed | `~/.bc` |
| The Telegram token, in `telegram.token`. Only your user can read it (mode `0600`). | `~/.bc` |
| Another folder | the path in `BC_HOME`, when that variable is set. It always wins. |

For a test, use a temporary folder:

```sh
BC_HOME=$(mktemp -d /tmp/bc-test.XXXX) bcode project ls
```

`~/.better-code`, the data of versions 0.x, is never read or changed. `~/.better-code-next`, the data of the builds
before 1.0, is moved to `~/.bc` the first time. If it could not be moved, the app says why.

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
| Telegram (`api.telegram.org`), only if you connect a bot | Your prompts, the answers of the sessions, code excerpts, commands, the permission cards (the tool and what it would run), the questions, the summaries, checks, file names and commit messages of the work to approve, the stages of your plans, the last activity of a stalled agent, and the messages that you write to the bot. Only when you press their button: the screen of a session, and the whole diff of the work to approve, as a file. The token goes only to this address, over HTTPS. | While the bot is connected: from the moment a session runs, and when its turns end or it waits. Off by removing the bot (see [Telegram](telegram.md#unlinking-and-a-lost-phone)). |

Things that stay on your machine:

- The OpenTelemetry listener that receives the cost numbers from Claude Code. It listens only on `127.0.0.1`.
  Off with `bcode config general set telemetry off`.
- The core's socket, in the data folder.
- The Telegram bot's memory (which topic is which project, the messages it has sent, and what it asked you), in the
  database. A diff is in a temporary file, which only your user can read, while it is sent.

## The core

The core is a background process. It runs while a client is connected, while a session,
an agent or a plan is working, or while a Telegram bot is connected. It stops by itself about a minute after nothing is left.

- `bcode core stop` stops it when nothing runs. It refuses otherwise.
- `bcode core stop --force` stops it with sessions running. The core ends the processes of its
  terminals, so the sessions' processes end too.

When the core starts again, with the app or the next `bcode` command:

- Claude sessions start again and continue their conversation.
- Shells and agents are not started again. They are listed as interrupted.
- The stages of a plan that were running are interrupted too. Continue them with `bcode plan retry <plan> <stage>`.

`bcode ls -a` shows the sessions and their state.

## Telegram

A Telegram bot is optional and off until you connect one. When you do, the core keeps running while the bot is
connected, so the bot can answer, and the Mac should stay awake for that (see [Telegram](telegram.md#limits)).
Nothing is sent to Telegram before you connect a bot.

## What the app does not do

- It does not sign in to anything, except that you can connect a Telegram bot yourself, with its token.
- It does not upload crash reports or usage statistics.
- It does not install a login item or a LaunchAgent.

## Secrets

Before text reaches the database, a memory search, a memory model or an extraction, better-code removes what looks
like a secret: tokens, keys, passwords, and passwords in URLs. The agent itself gets what you wrote.

This removal does not apply to what goes to Telegram. The answers of the sessions, the commands they show, the screen
of a session and the diffs are sent as they are.
