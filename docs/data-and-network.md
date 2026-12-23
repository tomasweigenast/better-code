# Data and network

## Where the data is

| What | Where |
|---|---|
| Everything bc keeps: database, sessions' logs, plans' worktrees, settings you changed | `~/.bc` |
| Another folder | the path in `BC_HOME`, when that variable is set. It always wins. |

`BC_HOME` is read on every start. For a test, use a temporary folder:

```sh
BC_HOME=$(mktemp -d /tmp/bc-test.XXXX) bc project ls
```

Your repositories are not changed by bc. bc does not write files, hooks or branches into them,
except the commits and worktrees that you approve, which git records as usual.

## What leaves your machine

| Who | What is sent | When |
|---|---|---|
| Claude Code | Your prompts, the files it reads, and its answers. | Whenever a session or an agent runs. |
| A backend (opencode, codex, gemini, your own command) | What it is given: the brief, the files, the answer. | When an agent uses that backend. Each backend sends to its own service. |
| Memory model (Claude `haiku` by default) | A search, or a short list of memories. Secrets are removed first. | Only for a search that finds little, an extraction, or a scan. Off with `memory-model-search off` or `--text`. |
| `gh` (GitHub CLI) | Your branch and pull request text. | Only when a plan or a task asks for a pull request. |
| GitHub API | One request a day to read the latest release, so bc can say that a new version exists. Nothing about you is sent. | Once a day. Off with `bc config general set check-updates off`, or in Settings. Nothing is downloaded or installed. |

Things that stay on your machine:

- The OpenTelemetry listener that receives the cost numbers from Claude Code. It listens only on
  `127.0.0.1`, with a random token in its address. Off with `bc config general set telemetry off`.
- The command socket in the data folder. Only your user can use it.

## What the app does not do

- It does not sign in to anything.
- It does not upload crash reports or usage statistics.
- It does not install a background service, a login item or a LaunchAgent.

## Secrets

Before text reaches the database, the memory search, a memory model or an extraction,
bc removes what looks like a secret: tokens, keys, passwords, and passwords in URLs.
The agent itself gets what you wrote.
