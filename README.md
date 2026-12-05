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
go build -o bc ./cmd/bc   # put it on your PATH
```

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

## Layout

`cmd/bc` CLI · `internal/session` PTY + ring buffer · `internal/ipc` wire
protocol · `internal/daemon` · `internal/client` · `internal/events` bus ·
`internal/hooks` · `internal/agent` (delegate backends/roles) · `skills` (embedded) · `internal/transcript` · `internal/channel[/telegram]`.

## Roadmap

- [x] Daemon, PTY sessions, attach/detach
- [x] Hooks and events
- [x] Telegram
- [x] `bc delegate` + hook denying native subagents + skills
- [ ] Per-project workflow (`.better-code.yml`): queue, review/tests, approve, commit, `/clear`, next
- [ ] Codex backend, next-prompt generator, launchd
