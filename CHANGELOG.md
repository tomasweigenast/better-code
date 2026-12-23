# Changelog

All notable changes to better-code are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - Unreleased

This version replaces the Go version (0.25.1). It is a rewrite in Rust, with a macOS app.
It starts from zero: nothing is imported from the Go version.

### For people who used the Go version

- **Start from zero.** better-code 1.0 does not read, import or change the data of the Go version.
  Its folder, `~/.better-code`, is never opened. Your projects, sessions, plans and memories of
  the Go version are not in 1.0. Add your projects again with `bc project new`.
- **No Telegram.** The Telegram bot is not part of 1.0. Ask in an issue if you need it.
- **No web dashboard.** The dashboard in the browser is gone. The app covers its features: projects,
  agents, plans, the workflow, memory, usage and settings.
- **No npm.** The packages `@tomasweigenast/better-code` and its platform packages are not published
  any more. They are deprecated on npm with a message that points here.
- **Linux is not supported.** Version 1.0 is for macOS. The last version for Linux is 0.25.1, which
  stays on npm.
- **Install from the app.** Download the `.dmg` from the Releases page, and install the `bc`
  command from the app.

### Changed

- The data folder is `~/.bc`. `BC_HOME` overrides it. If a previous build left its data in
  `~/.better-code-next` and nothing else uses it, the first `bc core` run moves it to `~/.bc` once.
  The move keeps the data. If both folders exist, nothing moves and bc says which one it uses.
- Project settings are in `bc config` as flat keys: `max-rounds`, `auto-approve`, `commit`, `clear`,
  `next`, `messages`, `read-guard`, `guard`, `compact-above`. The old `pipeline`, `on_done`,
  `after_approval`, `hold`, `limits` and `commit_prompt` keys are not there. The checks are set with
  `bc config checks`.
- Tasks are a queue per project: `bc queue add|ls|edit|move|rm`. The session says it finished with
  `bc ready`, not with a `BC_READY` line.
- A task never pushes, tags or merges. Plans can push or open pull requests only when their `finish`
  asks for it.
- Plans: a stage is committed as a whole. `commit.files` is gone. `acp_policy`, `compact` and `role` are refused, and giving both `checks` and `steps` is refused with a message that says what to do.
- Plan commands: `bc plan new <name> < plan.yml` saves a plan from standard input. `bc plan submit`
  and `bc plan start` are separate steps. `bc plan step` and `bc plan handoff` are gone: the core
  runs the final steps of a plan.
- Memory uses its own database. The engram engine, its download and its `--no-llm` flag are gone.
  Turn the model search off with `bc config general set memory-model-search off`.
- Prompts are edited in Settings or with `bc config prompts`. Their names changed (`plan.*`, `role.*`,
  `workflow.*`, `memory.*`, `hooks.*`). A prompt file from the Go version is not read.
- Backends are set with `bc backends add|rm|ls|show|presets`. The file `backends.yml` is not edited by
  hand any more. The presets are `opencode`, `codex`, `gemini`, `cmd` and `cmd-acp`.
- An agent that goes silent is stopped after `agent-idle-minutes` (10 by default; it was 15). The
  stopped agent's work goes to the backend's `fallback` list when there is one. There is no setting to
  wait for you before that. `bc agents switch` moves an agent to another backend.
- Skills are given by the core as a plugin. `bc install-skills` and `bc suggested` are gone, and
  nothing is written into your repositories.
- Hooks are not installed in your repositories. `bc install-hooks` is gone.
- `bc daemon` is `bc core`. `bc core status` and `bc core stop` replace `bc status` and `bc stop`.
  There is no `bc restart`: the app offers a restart after an update.
- `bc version` is `bc --version`.
- The guard for commit messages (naming better-code or an AI) is on by default. Turn it off per project
  with `bc config set guard off`.

### Removed

- Telegram, the web dashboard (`bc dashboard`), `bc setup`, `bc events`, `bc statusline` (internal now),
  `bc install-hooks`, `bc install-skills`, `bc suggested`, `bc backends test`.
- The environment escapes `BC_ALLOW_NATIVE_AGENTS`, `BC_ALLOW_ASK_USER_QUESTION` and
  `BC_ALLOW_BIG_READS`. The guards are fixed, except the read guard (`read-guard off`) and the commit
  guard (`guard off`).
- The per-project `backends.yml` and the `prompts.yml` file.

### Added

- A macOS app with projects, sessions, the task queue, the Inbox for approvals, questions, memories and
  plan stages, a plan graph, the usage view, and settings.
- `bc usage`: what the work cost, by day, project, plan, stage, task, session, agent, role or model.
  Costs are estimates from Claude Code.
- `bc resume` and `bc read`: run an ended session again, and print what is on a session's screen.
- `bc agents log`, `bc agents wait`, `bc agents rm`, `bc dismiss`.
- `bc plan show`, `bc plan put`, `bc plan path`.
- `bc memory get`, `edit`, `rm`, `pin`, `unpin`, `context` and `log`.
- `bc config export` and `bc config import`, for all settings, backends and prompts in one file.
- The guard reads the shell commands of a session: a commit or pull request they write that names better-code or an AI is refused.
- `compact-above`: compacts a session when its context passes a percentage.
- Install and uninstall of the `bc` command from the app, with a confirmation when another `bc` exists.
- Release packages: a universal `.dmg` with the app and `bc`, and a `.tar.gz` with `bc` alone.

### Security

- Secrets (tokens, keys, passwords in URLs) are removed before anything is saved, searched or sent to a
  model, and from what is kept of the agents.
- The core only listens on a Unix socket in the data folder, and on `127.0.0.1` for cost data.

## Earlier versions

The versions up to 0.25.1 were written in Go and published on npm. Their history is in the
`main` branch of the repository before this release.
