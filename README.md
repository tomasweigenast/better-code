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
npm --prefix web ci && npm --prefix web run build   # optional: embeds the web dashboard
go build -o bc ./cmd/bc                              # put it on your PATH
```

Without the web build, `bc` still works; the dashboard serves a page that
explains how to build it.

To try the working tree on a machine that has the npm package installed,
`node scripts/dev.mjs` (`--no-web` skips the dashboard build) builds it, swaps
the installed binary and restarts the daemon (interactive sessions are resumed;
while plan stages or headless agents run it skips the restart unless `--force`); `bc version`
then shows `<tag>-dev.<sha>…`. `npm install -g @tomasweigenast/better-code`
goes back to the release.

The first time you run `bc` from a terminal it asks for the global settings
(web dashboard on/off and its port) and saves them to `~/.better-code/config.yml`.
Change them later with `bc setup`.

### Releasing

Push a `vX.Y.Z` tag. The `release` workflow runs checks, builds every
platform with `scripts/release.mjs`, publishes the npm packages (needs the
`NPM_TOKEN` repo secret) and creates the GitHub release. Tags with a
pre-release suffix (`v0.2.0-rc.1`) publish under the npm `next` tag.
Local dry run: `node scripts/release.mjs 0.1.0 --publish --dry-run`.

State lives in `~/.better-code` (override with `$BC_HOME`): `bc.sock`,
`daemon.log`, `events.jsonl`, `config.yml` (global settings), optional `telegram.json`,
`sessions.json`.

Sessions die with the daemon (their PTYs close), but interactive `claude` sessions are
recorded in `sessions.json` with their Claude session id (pinned with `--session-id`,
updated after `/clear`). When the daemon starts again it resumes each one with
`claude --resume <id>` under the same bc id, so the conversation continues. Sessions with a custom command (`bc run -- cmd`) end with the daemon. Plan stages
become `interrupted` and can be resumed with `bc plan retry` (see [Plans](#plans)).

## Usage

| Command | What it does |
|---|---|
| `bc run [dir] [--name n] [-- cmd...]` | Start a session (default: `claude` with bc hooks injected) and attach. The daemon starts automatically. Several sessions can share a dir; `--name` gives one a name (also passed to `claude --name`). |
| `bc ls` | List sessions. |
| `bc rename <id\|name> [name]` | Name a session (no name clears it). Names are unique among running sessions and work wherever an id does (`attach`, `send`, `kill`, Telegram `/attach`). |
| `bc attach <id\|name>` | Attach this terminal. **Ctrl-]** detaches; the session keeps running. |
| `bc send <id\|name> <text>` | Paste text (bracketed paste) into a session and press Enter. |
| `bc kill <id\|name>` | Kill a session. |
| `bc events` | Stream hook events as JSON lines. |
| `bc install-hooks [dir]` | Merge bc hooks into `<dir>/.claude/settings.local.json` (idempotent) for sessions you start yourself. Those can be observed, not injected into. |
| `bc delegate <role> [--brief t \| -f file] [--path p]... [--backend b] [--model m] [--effort e] [--timeout d]` | Run a headless subagent and print its answer. Roles: `review` (read-only, RISK/NIT/INFO findings), `tests` (writes and runs tests), `explore` (read-only), `read` (question about the `--path` files), `analyze` (project-wide question on a read-only snapshot of the git-visible files), `implement` (edits files). Brief can also come from stdin. |
| `bc ask "<question>" [--wait id] [--timeout d]` | From an agent: ask the user and print the answer (see [Agent questions](#agent-questions)). |
| `bc answer <id> <text>` / `bc questions` | Answer / list pending agent questions. |
| `bc backends ls \| test <name>` | List / smoke-test the delegate backends (see [Backends](#backends)). |
| `bc suggested [dir\|--global] [--dry-run] [--uninstall]` | Install the recommended token-saving setup (see [Suggested setup](#suggested-setup)). |
| `bc plan ...` | Multi-stage plans (see [Plans](#plans)). |
| `bc install-skills [dir\|--global]` | Install every `bc-*` skill into `.claude/skills`. |
| `bc dashboard [--no-open]` | Open the local web dashboard (see [Dashboard](#dashboard)). |
| `bc setup [--show\|--defaults]` | Global settings: dashboard on/off and port (alias `bc config --global`). |
| `bc daemon` | Run the daemon in the foreground. |

`bc hook` is called by Claude Code, never by hand. It does nothing unless
`BC_SESSION_ID` is set and the daemon is up, so it cannot break normal sessions.
The only exception is the read guard (`PreToolUse` on `Read|Bash`), which is
local and lets every call through on any doubt.

## Suggested setup

`bc suggested` installs what better-code recommends to keep Claude's context
(and bill) small. It is idempotent, `--dry-run` shows the changes and
`--uninstall` removes only what bc installed and you didn't edit.

- **Skills** (`.claude/skills`): `bc-ask` (ask the user through bc), `bc-delegate`, `bc-review`, `bc-tests`,
  `bc-read` (locate with `rg`/`fd`, bounded reads, then `bc delegate read|analyze`)
  and `bc-plan` (multi-stage plans). bc remembers every skill version it shipped: `bc run`
  updates installed copies you never edited (and adds new bc skills where some are installed);
  edited ones are kept.
- **Read guard hook** (`PreToolUse`, matcher `Read|Bash`): denies `Read` without a
  small `limit` and `cat`/`less`/`head -n N`/`tail -n N` on project files over
  `read_guard.min_lines` (default 350), pointing Claude to bounded reads or
  `bc delegate read`. Pipes and other shell syntax are never blocked. Opt out per
  project in `bc config` (`read_guard.enabled: false`) or with `BC_ALLOW_BIG_READS=1`.
- **Backends** (`~/.better-code/backends.yml`): an example with `opencode` and
  `cmd` enabled and `codex`/`gemini` commented out.

Project scope writes `<dir>/.claude/{skills,settings.local.json}`; `--global` writes
`~/.claude/{skills,settings.json}`.

## Backends

Delegated agents (and workflow checks, and headless plan stages) can run on any
headless CLI. `claude` (`claude -p`) is built in; others are declared in
`~/.better-code/backends.yml` and optionally overridden per project in
`~/.better-code/projects/<folder>-<hash>/backends.yml`:

```yaml
backends:
  opencode:
    command: opencode
    args: [run, --model, "{model}", "{prompt}"]   # {model} {effort} {dir} {prompt}; "" drops the flag before it
    edit_args: [--auto]                           # appended for roles that edit files
    input: argument                               # stdin (default) | argument
    model: opencode-go/deepseek-v4-pro            # when the caller sets none (claude aliases are not passed)
    models: {opus: anthropic/claude-opus-5-5}     # optional alias mapping
    timeout: 30m
    idle_timeout: 20m                             # stop it as hung after this long without output (default: agent_idle_minutes)
    env: {inherit: [PATH, HOME], values: {}}      # default: inherit everything
    response: {format: text}                      # json/jsonl + pointer (+ match, take: last|concat)
    fallback: [claude]                            # tried in order when it fails
```

**Stalled agents.** bc watches every headless agent: one that writes nothing for
`agent_idle_minutes` (global config, default 15; `idle_timeout` per backend; backends that only
answer at the end, like `response.format: json`, are not timed out) or that prints a usage/rate
limit and goes quiet is stopped. What happens next is `on_agent_stall` in
`~/.better-code/config.yml` (also `bc setup` and the dashboard's settings):

- `ask` (default): the run waits. The dashboard marks it "stalled", Telegram gets an alert with
  buttons, and `bc agents switch <id> --backend b [--model m]` (or **Switch agent** in the
  dashboard, or `/agent <id> switch <backend>`) picks who takes over. `bc agents stop <id>` gives up.
- `fallback`: the backend's `fallback` chain takes over on its own.
- `fail`: the run fails, as any other error.

The agent that takes over gets the handoff (prompt `agent.handoff`): the original brief, why the
previous agent stopped, its last messages and tool calls, and the worktree's `git status`/diff.
You can also switch a running agent at any time: `bc agents ls` lists them. For an interactive
stage session that looks stuck or hits an API limit, bc posts a notice with the command to switch it.

For a backend whose `args` use `{effort}`, set `efforts` to the values its CLI accepts and optionally set `default_effort` to one of them. A stage, check or `bc delegate --effort` can override that default. If the backend has no default, bc uses the role's effort when supported and otherwise leaves the CLI argument unset. Legacy backends without an effort list keep their previous behavior.

For Command Code, add `--output-format json` to `args` and set `response: { format: jsonl, pointer: /finalText, match: { "/type": result } }` to see model requests, tool calls and answers in the transcript. Use **Stop check** in the transcript of a running workflow check to end that check. A stopped check requires a workflow decision once the other checks in its group finish.

Command Code in print mode blocks shell commands unless it runs with `--yolo`, so the `cmd` preset sets `run_args: [--yolo]`: extra arguments appended only for roles that may run shell commands (tests, steps, implement). Remove it to keep shell blocked; blocked tool calls show up in the transcript as failed results.

`codex exec` runs read-only by default, and its sandbox blocks bc's socket, so a codex check can't
send `bc note`/`bc result`. That still works: `bc note ls|get` read the notes from disk when bc
doesn't answer, and when a check leaves no notes bc saves the RISK/NIT/INFO lines and the
`RESULTADO` line of its answer as notes. For real `bc` access, open its sandbox in `args`
(`run_args` is not enough: review never gets it); this lets every codex role write the worktree
and reach the network, the socket included:
`args: [exec, --json, --ephemeral, -s, workspace-write, -c, sandbox_workspace_write.network_access=true, "-"]`.

Children get `BC_DELEGATED=1` (no nested delegation, no read guard), `BC_ROLE`,
`BC_AGENT=<backend>/<model>` (the author `bc note` records) and never
`BC_SESSION_ID`. Choose the backend of the workflow checks in the project config:

```yaml
checks:
  review: {backend: claude, model: sonnet, effort: high}
  tests:  {backend: opencode}
```

### Command Code over ACP

Choose the `cmd-acp` preset in **Settings → Backends**, or add it to
`backends.yml` globally or for the project:

```yaml
backends:
  cmd-acp:
    command: cmd
    args: [acp]
    transport: acp
    model: deepseek/deepseek-v4-flash
    acp_policy: auto
    acp_allow_commands: ['go test ./...']
    timeout: 30m
```

In the plan YAML, set `check_agents.tests.backend: cmd-acp`. The optional
`check_agents.tests.acp_policy` overrides the backend default, and
`acp_policy` on an individual `{role: tests}` step overrides the plan.
The same settings are available in the plan's **Check agents** and
the stage's **Change steps** panels.

- `auto` approves Go test-file edits inside the worktree and exact commands
  from `acp_allow_commands` run at the worktree root. Other requests ask for
  approval through the dashboard, Telegram, or `bc questions`.
- `manual` asks on every permission request that Command Code sends.
- `strict` applies the same automatic approvals as `auto` and rejects
  the remaining requests.

These policies answer Command Code's ACP requests. Command Code's own
permission rules still apply. Use the exact command from your test brief
in the allowlist, including any project-specific wrapper.

## Plans

When Claude plans a milestone and splits it into sub-stages (skill `bc-plan`), it
writes `plan.yml` plus one self-contained prompt per stage into `~/.better-code/projects/<p>/plans/<name>/src/` (never inside the repo; `bc plan new <name>` creates it and prints the path, `bc plan path <name>` prints it again). `bc plan`
runs it:

```
bc plan new m9                              # create the sources dir and print it
bc plan validate m9                         # a name resolves to its src/plan.yml (explicit paths still work); check it and print waves, agents, checks, merge order
bc plan submit m9 [--start]                  # register it (the skill does this right away; re-submitting an unstarted plan replaces it)
bc plan start <plan>                        # or "Start plan" in the dashboard
bc plan ls | status <plan>
bc plan logs <plan> <stage> [-f]            # live output of a stage
bc plan approve|reject <plan> <stage> [feedback]
bc plan answer <plan> <stage> <text>        # answer a stage's pending question (same as bc answer <id>)
bc plan retry <plan> <stage> | cancel <plan> [stage] | clean <plan>
bc plan switch <plan> <stage> [--backend b] [--model m] [--effort e] [--executor session|headless]
                                            # another agent continues the stage's work (stopped stages are retried with it)
```

- Each stage runs in its own worktree (`~/.better-code/projects/.../worktrees/<plan>/<stage>`)
  on branch `bc/<plan>/<stage>`, started from the plan base or from its dependencies
  (the first one's branch with the others merged in). Up to `max_parallel` stages run at once.
  Use `max_parallel: 1` for independent stages that should run one at a time.
- `executor: session` stages are interactive `claude` sessions (`bc attach <id>`), with the
  stage's model/effort, driven by the workflow engine: prompt → checks → fixes → approval →
  commit. `executor: headless` stages run the `implement` role on any backend
  (`opencode`, `cmd`, `claude -p`...), with the same check/fix/approval loop, and bc commits.
- Plans have a `title` and a short `description`. In the dashboard the running plan is on top as a
  big board (stage elapsed time and activity); clicking a stage shows its prompt (checkpoints: what
  their checks are asked, including the prompts of the stages they integrate), lets you change a
  stage that is not running nor done (executor, backend, model, effort, permissions; "Save and
  retry" for a failed/cancelled one), switches or cancels a running stage, and opens its worktree in your editor (`editor` in `~/.better-code/config.yml`,
  default VS Code). "Confirm each stage" sets the plan default `on_done: ask`. Finished plans can be
  deleted (`bc plan rm <plan>`; their branches stay).
- Headless `claude -p` agents stream their progress (text and one line per tool call) to the stage
  log and the dashboard, and every headless brief is written to the log.
- When merging a stage's dependencies conflicts, a resolver agent (role `merge`, `conflict_agent`
  in plan.yml picks backend/model) fixes the conflict. It is told not to assume anything: when the
  right merge is unclear it asks you with `bc ask` and continues with your answer. bc then checks
  that no conflict markers remain (up to 3 runs) and commits the merge.
- bc sessions run Claude with its fullscreen TUI, and the dashboard fits the PTY to its panel while
  no `bc attach` terminal is connected.
- Session stages run with `permission_mode: auto` by default, so they don't block on permission
  prompts nobody sees; every stage agent is told to ask with `bc ask` instead.
- Commits: a stage's `commit: {message}` (proposed by the `bc-plan` skill) is committed by bc after
  approval with every change in the stage's worktree; stages without `commit` are committed by
  their agent.
- Clicking the line (or the round marker) between two stages opens what happens between them: the
  steps that run once the first stage's agent confirms completion, whether bc waits for your OK before moving on,
  and the fix rounds. Steps are presets (review, tests) or custom agents with your own instructions
  (read-only, or allowed to edit files), each with its own backend/model/effort; add them in series
  ("then") or in parallel ("at the same time"). In plan.yml this is `steps`, a list of groups run in
  series whose inner lists run in parallel (`steps: [[review, tests], {name: docs, prompt: ...}]`);
  it replaces `checks`. Findings tagged RISK or a `RESULTADO: FALLA` from any step of a group go
  back to the stage agent in one fix round.
- `checks` run per stage; a `kind: checkpoint` stage runs them once over the merge of its
  dependencies instead. `check_agents` picks the backend/model of each check.
- `on_done: auto` continues when checks pass (a surviving RISK always asks);
  `ask` waits for `bc plan approve` / Telegram buttons.
- A failure blocks its dependents only; the rest continues. State is persisted in
  `~/.better-code/projects/.../plans/<plan>/state.json`; after a daemon restart running stages
  are `interrupted` and can be resumed with `bc plan retry`. Retrying uses the same worktree and resumes a Claude conversation when available. A fresh run gets the original task and saved progress. Checks are rerun if the agent had already confirmed completion before the interruption.
- `finish` picks what happens once every stage is done: `commit` (each stage, after approval),
  `merge`, `tests`, `push`, `pr`, `clean` (default `[commit, merge, tests, clean]`; also in the
  dashboard's plan settings). bc hands them to the session that submitted the plan. If it is
  closed, or the plan was submitted from outside a bc session, bc opens one in the project with
  `handoff_model` (`~/.better-code/config.yml` or the dashboard's settings; default `sonnet`,
  `none` turns it off) and closes it once every step is done. The session
  reports each with `bc plan step <plan> <step> done|failed|skipped [--note]`; a merge is
  checked in git (also when that session ends its turn). The dashboard shows each stage's
  commit card and the finish steps as a column after the stages; `bc plan handoff` resends them.
- Everything is observable: per-stage `output.log`, `bc.plan` events (state changes) and
  `bc.plan.output` events (live output) on `bc events`, and Telegram notices (`/plan [id]`).

## Agent questions

Agents ask you things through bc, not through their own tool's mechanisms, so any agent that can
run a command can ask, and the question reaches you wherever you are:

```
bc ask "¿A o B?"            # run by the agent: blocks, prints your answer (exit 3 after --timeout, default 9m)
bc ask "¿Qué hace mod con b == 0?" --single -o "ZeroDivisionError" -o "None" --recommended 1
                            # one option (--multi: several); the user can also answer "other" and add notes
bc ask --wait q3            # keep waiting for a question asked before
bc questions                # pending questions
bc answer q3 "B"            # "2" or "1,3" pick options; or the dashboard (radios/checkboxes), or Telegram /answer q3 2
```

bc knows who asks from `BC_SESSION_ID` or from the agent's working directory (a plan stage's
worktree). Questions show on their agent and project in the dashboard, plan stage questions on
the plan graph, and Telegram gets a message. bc puts its own binary first in `PATH` for every agent
it starts, `bc run` sessions pre-allow `Bash(bc ask:*)`, and a `PreToolUse` hook (matcher
`AskUserQuestion`) denies Claude's own question tool in bc sessions, pointing it at `bc ask`
(`BC_ALLOW_ASK_USER_QUESTION=1` opts out). Delegated `claude -p` agents run with
`--disallowedTools Agent,AskUserQuestion`.

## Prompts

Every prompt bc sends to an agent (delegate role system prompts, review/tests briefs, fix and
reject messages, commit prompts, plan merge and conflict prompts, hook messages) is a Go
`text/template` with a default. Override any of them in `~/.better-code/prompts.yml`
(`key: template`) or from the dashboard's Settings → Prompts; changes apply without restarting.
A project's `commit_prompt` still wins over `workflow.commit`.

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

## Dashboard

The daemon serves a web dashboard on `http://localhost:7777` (port set in
`bc setup` or `$BC_DASHBOARD_PORT`). `bc dashboard` starts the daemon if needed
and opens the dashboard.

- Projects with running agents, grouped by repository. Plan stages are grouped
  under the plan's repository.
- One row per agent (session, session stage or headless stage) showing its state
  and a live trace of how much output it is writing.
- Delegations: when Claude runs `bc delegate` from a `bc run` session, the run appears
  live as a child agent under that session (role, backend/model, brief, streaming
  output, final answer), with start and finish lines in the activity feed. Reporting
  is best-effort and needs a running daemon; `bc delegate` works the same without one.
- Plans drawn as a dependency graph, with approve / reject / retry on stages, and an
  answer box when a stage asks you something (`bc ask`). Running and waiting agents
  come first; finished ones are collapsed at the end.
- A live activity feed with prompts, replies, notifications, workflow decisions
  and plan changes.
- A console per agent: a live terminal you can type into, Esc / Ctrl-C, approve / reject with optional feedback, queue a prompt, start the workflow,
  resize, and kill.
- Settings (sidebar → Settings) edits every config file, validated before saving:
  General (dashboard on/off, port, bind), Prompts (every agent prompt, with restore
  default), Projects (each project's workflow `config.yml`: checks after the agent confirms completion,
  approval, after-approval steps, never-automatic actions, commit prompt, read guard)
  and Backends (`backends.yml`, shared or per project, from presets or blank: command,
  arguments with placeholders, models, reasoning effort, timeout, environment, answer parsing, fallback)
  as forms, no YAML editing,
  and Telegram (allowed users and a write-only token). Prompts, projects and backends
  apply right away; the dashboard address and Telegram after a daemon restart.

It only listens on `127.0.0.1`. Requests with a non-loopback `Host` are refused,
to block DNS rebinding. Writes need an `X-BC` header, which other websites cannot
send. Changing the settings takes effect when the daemon restarts.

Frontend development: run `npm --prefix web run dev` (Vite, proxies `/api` to the
daemon), then `npm --prefix web run build` to embed it.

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
pipeline: [review, tests]               # run via `bc delegate` after explicit agent confirmation
on_done: ask                            # auto | ask (wait for your OK)
after_approval: [commit, clear, next]   # commit prompt, /clear, next queued prompt
hold: [push, tag, merge]                # told to Claude in the commit prompt; never automatic
limits: {max_review_rounds: 2}          # fix rounds before handing the result to you
# commit_prompt: "..."                  # overrides the default commit prompt
# checks: {review: {backend: claude, model: sonnet}}   # backend/model per check
read_guard: {enabled: true, min_lines: 350}            # see Suggested setup
```

```
bc queue add "prompt" | -f prompt.md    # add to the queue (or pipe via stdin); `bc queue ls`
bc workflow start <id>                  # arm the session and send the first queued prompt
bc workflow approve|reject <id> [text]  # answer a pending approval (Telegram: buttons, /approve, /reject)
bc workflow status <id>
```

Loop: `running -> (BC_READY at end of turn) -> checking (review, tests) -> fixing (RISK or failing tests, up to max_review_rounds) -> awaiting_approval | auto-approved -> committing -> clearing -> next`.
The agent ends its final response with a standalone `BC_READY` when the work is ready for checks. A normal end of turn leaves the workflow waiting for that signal. Approve accepts the result and runs `after_approval`. Reject sends the feedback back for a correction.

A RISK that survives the fix rounds blocks `on_done: auto` and asks you. If the queue is empty the session goes idle; a prompt you type yourself while armed also triggers the pipeline. Telegram: `/run`, `/queue [add ...]`, `/approve`, `/reject <feedback>`, `/wf`.

## Memory

Each project keeps a memory of decisions, conventions, gotchas and facts that later agents
recall. It is off until you turn it on:

```sh
bc memory enable               # downloads engram 3.8.0 (SHA-256 checked) into ~/.better-code/engram
bc memory add --type decision --title "Montos en centavos" < body
bc memory search "cómo guardamos montos"   # text search; the memory role picks by meaning when it is weak
bc memory propose --type fact --title "..." < body   # agents suggest; you approve
bc memory scan [--focus "auth"] [--model haiku]   # an agent reads the codebase and proposes memories
bc memory pending | approve --all | reject <id>
bc memory status | disable
```

- **Engine:** [engram](https://github.com/Gentleman-Programming/engram) (MIT), supervised by the
  daemon: `engram serve` on a Unix socket under `~/.better-code/engram/`, restarted when it dies.
  Nothing else on the machine is touched (its own data dir, `ENGRAM_*` variables cleared).
- **Who is the project:** the repository (a git worktree or a plan stage maps to its repo), else the directory.
- **Recall:** the text search (engram, `all` on the query, filled with `any` on its keywords)
  runs first. When fewer than 3 strict hits come back, the claude CLI (`haiku` by default, no
  tools, no project context) picks the relevant memories: the whole project when it fits 24,000
  characters, the complete id/type/title index up to 2,500 entries, and above that a keyword
  rewrite of the query plus a candidate set (capped at 50). An empty answer means "nothing
  relevant" and is not filled with weak text hits. Timeouts: 30 s for `bc memory search`, 12 s
  for a headless or delegated start, none for SessionStart. Off with `bc memory enable --no-llm`
  or `POST /api/memory/config {"llm_recall": false}`. Measured on the engram evaluation (51
  labelled queries, 10 no-answer): see `internal/memory/policy.go`.
- **Extraction:** a finished stage, delegation or session proposes memories in the background
  (skipped for trivial runs and for the memory role itself). Off with `--no-extract`.
- **Context:** pinned and relevant memories go into new sessions (`SessionStart`) and headless
  agents, framed as notes that may be outdated. Sandboxed agents read a read-only copy.
- `model` semantics: extraction runs on `backend` with `model`. Recall always runs on the claude CLI
  with `model` when `backend` is `claude`; for any other backend recall uses `haiku`, so a model name
  of another backend never reaches claude. Secrets are redacted before text reaches the store, the
  extractor or the recall model (queries included).
- Settings the dashboard can change: `POST /api/memory/config` with any of `extract`,
  `llm_recall`, `backend`, `model` (validated; unknown fields are rejected); the answer is the status.
- Every memory and proposal keeps its author, stage and time; the dashboard's project view lists
  them live. Policy (thresholds, budgets, timeouts) lives in `internal/memory/policy.go`.

## Layout

`cmd/bc` CLI · `internal/session` PTY + ring buffer · `internal/ipc` wire
protocol · `internal/daemon` · `internal/client` · `internal/events` bus ·
`internal/hooks` (hook settings, read guard) · `internal/agent` (delegate backends/roles) ·
`internal/workflow` (per-project loop) · `internal/plan` (multi-stage plans) · `skills` (embedded) ·
`internal/dashboard` (web dashboard server, embeds `web/` build) · `internal/delegation` (live `bc delegate` registry) · `internal/globalcfg` (`bc setup`) ·
`internal/proctree` (kill a running agent command) · `internal/transcript` · `internal/channel[/telegram]` ·
`internal/memory` (per-project memory: engram store behind an interface, supervisor, project resolver, proposals, recall, extraction).

## Roadmap

- [x] Daemon, PTY sessions, attach/detach
- [x] Hooks and events
- [x] Telegram
- [x] `bc delegate` + hook denying native subagents + skills
- [x] Per-project workflow (`bc config`): queue, review/tests, approve, commit, `/clear`, next
- [x] Configurable backends (opencode, cmd, codex, gemini), read guard, `bc suggested`
- [x] Multi-stage plans (`bc plan`): worktrees, parallel waves, per-stage model/backend, checkpoints, final merge
- [x] Local web dashboard (projects, agents, plans, live output, commands)
- [ ] Next-prompt generator, launchd
