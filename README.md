# better-code

Orchestrator for Claude Code (Codex later). A background daemon owns Claude
sessions in PTYs, so you can drive them from your terminal **and** from
Telegram, with structured events coming from Claude hooks (no screen scraping).

```
Telegram ⇄ bc daemon ⇄ PTY ⇄ claude        bc attach ⇄ unix socket ⇄ same PTY
                ▲  Claude hooks → `bc hook <Event>` → socket
```

## Install

```sh
npm install -g @tomasweigenast/better-code
```

No Go toolchain needed: npm installs a prebuilt binary for your platform
(macOS and Linux, arm64 and x64). Prebuilt tarballs are also attached to each
[GitHub release](https://github.com/tomasweigenast/better-code/releases).
`bc` may shadow the system `bc` calculator; check with `which bc`.

From source:

```sh
go build -o bc ./cmd/bc   # put it on your PATH
```

### Releasing

Push a `vX.Y.Z` tag. The `release` workflow runs checks, builds every
platform with `scripts/release.mjs`, publishes the npm packages (needs the
`NPM_TOKEN` repo secret) and creates the GitHub release. Tags with a
pre-release suffix (`v0.2.0-rc.1`) publish under the npm `next` tag.
Local dry run: `node scripts/release.mjs 0.1.0 --publish --dry-run`.

State lives in `~/.better-code` (override with `$BC_HOME`): `bc.sock`,
`daemon.log`, `events.jsonl`, optional `telegram.json`.

## Usage

| Command | What it does |
|---|---|
| `bc run [dir] [-- cmd...]` | Start a session (default: `claude` with bc hooks injected) and attach. The daemon starts automatically. |
| `bc ls` | List sessions. |
| `bc attach <id>` | Attach this terminal. **Ctrl-]** detaches; the session keeps running. |
| `bc send <id> <text>` | Paste text (bracketed paste) into a session and press Enter. |
| `bc kill <id>` | Kill a session. |
| `bc events` | Stream hook events as JSON lines. |
| `bc install-hooks [dir]` | Merge bc hooks into `<dir>/.claude/settings.local.json` (idempotent) for sessions you start yourself. Those can be observed, not injected into. |
| `bc delegate <role> [--brief t \| -f file] [--model m] [--effort e] [--timeout d]` | Run a headless subagent (`claude -p`) and print its answer. Roles: `review` (read-only, RISK/NIT/INFO findings), `tests` (writes and runs tests), `explore` (read-only). Brief can also come from stdin. |
| `bc install-skills [dir\|--global]` | Install the `bc-delegate`, `bc-review`, `bc-tests` skills into `.claude/skills`. |
| `bc daemon` | Run the daemon in the foreground. |

`bc hook` is called by Claude Code, never by hand. It does nothing unless
`BC_SESSION_ID` is set and the daemon is up, so it cannot break normal sessions.

## Forced delegation

Sessions started with `bc run` carry a `PreToolUse` hook (matcher `Agent`) that
**denies native subagents** and tells Claude to use `bc delegate` instead. The
denial is local and deterministic (it does not need the daemon). The installed
skills teach Claude the contract: self-contained briefs, foreground only, no
nested delegation, RISK findings must be fixed. Delegated agents run with
`--disallowedTools Agent` and without `BC_SESSION_ID`, so their hooks don't
report as the parent session. Set `BC_ALLOW_NATIVE_AGENTS=1` to opt out.

Run `bc install-skills` in each project (or `--global`) once.

## Telegram

Create a bot with @BotFather and find your numeric user ID, then:

```sh
export BC_TELEGRAM_TOKEN=123:abc
export BC_TELEGRAM_USERS=111111111      # comma-separated allowlist
bc daemon
```

or write `~/.better-code/telegram.json`: `{"token": "...", "users": [111111111]}`.
Only allowlisted users are served; everyone else is ignored. It uses long
polling, so no port is exposed.

- Mirrored: end of each Claude turn (with Continue, `/clear`, Esc buttons),
  notifications such as permission prompts (Yes/No buttons), session start/end.
- Commands: `/sessions`, `/attach <id>`, `/send`, `/slash <cmd>`, `/status`,
  `/diff`, `/stop`, `/kill <id>`. Free text and unknown `/commands` go to the
  active session.

## Workflow

Per-project automation. Nothing is ever written inside your repositories: the config and the prompt queue live in `~/.better-code/projects/<folder>-<hash>/` (`config.yml`, `queue/`).

The first time you use `bc run` or `bc workflow start` in a folder from a terminal, an interactive wizard asks for the options (↑/↓, space, Enter, ← back, Esc cancel). Without a terminal (Telegram, daemon) the defaults apply and nothing is saved. Edit any time:

```
bc config [dir]            # interactive editor
bc config --show|--path    # print the stored config / its file path
bc config --list           # configured projects
```

Options (defaults shown):

```yaml
pipeline: [review, tests]               # run via `bc delegate` after every Stop
on_done: ask                            # auto | ask (wait for your OK)
after_approval: [commit, clear, next]   # commit prompt, /clear, next queued prompt
hold: [push, tag, merge]                # told to Claude in the commit prompt; never automatic
limits: {max_review_rounds: 2}          # fix rounds before handing the result to you
# commit_prompt: "..."                  # overrides the default commit prompt
```

```
bc queue add "prompt" | -f prompt.md    # add to the queue (or pipe via stdin); `bc queue ls`
bc workflow start <id>                  # arm the session and send the first queued prompt
bc workflow approve|reject <id> [text]  # answer a pending approval (Telegram: buttons, /approve, /reject)
bc workflow status <id>
```

Loop: `running -> (Stop) -> checking (review, tests) -> fixing (RISK or failing tests, up to max_review_rounds) -> awaiting_approval | auto-approved -> committing -> clearing -> next`.
A RISK that survives the fix rounds blocks `on_done: auto` and asks you. If the queue is empty the session goes idle; a prompt you type yourself while armed also triggers the pipeline. Telegram: `/run`, `/queue [add ...]`, `/approve`, `/reject <feedback>`, `/wf`.

## Layout

`cmd/bc` CLI · `internal/session` PTY + ring buffer · `internal/ipc` wire
protocol · `internal/daemon` · `internal/client` · `internal/events` bus ·
`internal/hooks` · `internal/agent` (delegate backends/roles) · `skills` (embedded) · `internal/transcript` · `internal/channel[/telegram]`.

## Roadmap

- [x] Daemon, PTY sessions, attach/detach
- [x] Hooks and events
- [x] Telegram
- [x] `bc delegate` + hook denying native subagents + skills
- [x] Per-project workflow (`bc config`): queue, review/tests, approve, commit, `/clear`, next
- [ ] Next-prompt generator, launchd
