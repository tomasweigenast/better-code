# better-code

Go orchestrator for Claude Code: a daemon (`bc daemon`) owns Claude sessions in PTYs; `bc` CLI, Telegram and hooks drive them. Plan: see README roadmap.

## Rules
- Before finishing: `gofmt -l .`, `go vet ./...`, `go test ./...`.
- Conventional Commits, no AI attribution/trailers. Never push/tag/merge without explicit OK.
- Test with fake commands (`cat`, `sh -c`) instead of a real `claude` session.

## Layout
- `cmd/bc` CLI entrypoint; `npm/` + `scripts/release.mjs` + `.github/workflows/release.yml` npm distribution (launcher + per-platform binary packages, published on `v*` tags); `internal/session` PTY + ring buffer; `internal/ipc` wire protocol (JSON line + binary frames); `internal/daemon` server; `internal/client` CLI side + terminal attach; `internal/channel` Control/Channel interfaces, `internal/channel/telegram` bot (config: `BC_TELEGRAM_TOKEN` + `BC_TELEGRAM_USERS`, or `~/.better-code/telegram.json`).
- `internal/prompts` registry of every agent prompt (text/template defaults, overrides in `~/.better-code/prompts.yml`, reloaded on change); never hardcode a prompt elsewhere, add a key there.
- `internal/agent` delegate roles + backends (`claude -p` built in, CLI backends from `backends.yml`); `skills/` embedded SKILL.md files installed by `bc install-skills` (`skills/known.txt` lists the hash of every shipped version so `bc run`/`bc suggested` update unedited old copies: when you change a SKILL.md, append its new hash, `TestKnownHasCurrent` prints it); `internal/hooks` also builds the PreToolUse (matcher `Agent`) denial, the read guard (`Read|Bash`) and the settings merge used by `bc suggested`.
- `internal/workflow` per-project `Store` (config + queue under `~/.better-code/projects/`, never inside repos), pure state machine (`machine.go`) and engine (`engine.go`) driven by hook events; the daemon exposes it via `ipc.OpWorkflow` and `channel.Workflow`. `internal/configui` is the interactive config wizard (`bc config`).
- `internal/plan` multi-stage plans: `plan.go` format/validation, `state.go` pure scheduler + persistence, `engine.go` runs stages in worktrees (session stages via `workflow.Engine.ArmWith`, headless stages drive `workflow.Machine` directly); dependency-merge conflicts go to the `merge` role, which can ask the user (`Engine.Answer`); stage `commit` specs are committed by bc (`commitStage`), leftovers by the agent; daemon exposes it via `ipc.OpPlan`.
- `internal/dashboard` web dashboard served by the daemon (net/http, SSE for live data, POST + `X-BC` header for commands; `Backend` interface implemented by `daemon`, see `internal/daemon/dashboard.go`; settings pages use the `Settings` part, `internal/daemon/settings.go`); `internal/delegation` in-memory registry of `bc delegate` runs (fed by `ipc.OpDelegate` events `bc.delegate` / `bc.delegate.output` that `cmd/bc/delegate_report.go` sends best-effort, shown as `kind: "delegate"` agents); React app in `web/` (Vite) builds into `internal/dashboard/dist` (go:embed; only `.gitkeep` is committed, release builds it). `internal/globalcfg` global settings (`~/.better-code/config.yml`, `bc setup`, first-run wizard). Dashboard UI text is in English.
