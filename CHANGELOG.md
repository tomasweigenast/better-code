# Changelog

All notable changes to better-code are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] - Unreleased

Version 1.0.0 is a rewrite. It is written in Rust, with a macOS app, and it replaces the version 0.25.1
that was written in Go. It starts from zero: nothing is imported from the earlier version, and its data
is not read, changed or deleted.

### If you used 0.25.1

- **Start from zero.** Your projects, sessions, plans and memories of 0.25.1 are not in 1.0. Create
  the projects again with `bcode project new`.
- **The command is `bcode`.** It was `bc`. The skills are `bcode`, `bcode-plan` and `bcode-memory`.
- **Your old data stays where it is.** 0.25.1 kept its data in `~/.better-code`. 1.0 does not open, change
  or delete that folder. 1.0 keeps its data in `~/.bc`, and `BC_HOME` changes it.
- **Install from the app.** Download the `.dmg` from the Releases page, and install the command from the app.
- **Old npm install.** 1.0 is not published to npm, and the earlier packages are deprecated there, pointing
  to this repository. To remove the old command, run `npm uninstall -g @tomasweigenast/better-code`.
  Version 0.25.1 stays on npm for Linux, which 1.0 does not support.
- **No Telegram and no web dashboard.** The app covers what the dashboard did: projects, agents, plans,
  the workflow, memory, usage and settings.
- **Linux is not supported.** 1.0 is for macOS only. Linux stays on 0.25.1.

### Changed

- Project settings are flat keys of `bcode config`: `max-rounds`, `auto-approve`, `commit`, `clear`, `next`,
  `messages`, `read-guard`, `guard`, `compact-above`. The keys `pipeline`, `on_done`, `after_approval`,
  `hold`, `limits` and `commit_prompt` are gone. The checks are set with `bcode config checks`.
- A session says it is ready with `bcode ready`, not with a `BC_READY` line at the end of a turn.
- Tasks never push, tag or merge. A plan pushes or opens pull requests only when its `finish` asks for them.
- `plan.yml`: `commit.files`, `acp_policy`, `compact` and `role` are refused, with a message that says what to
  do. Giving both `checks` and `steps` is refused. `bcode plan new <name>` reads the plan from standard input.
  The steps `bcode plan step` and `bcode plan handoff` are gone: the core runs the end of a plan.
- Memory keeps its own database. The engram engine and its download are gone. The `--no-llm` flag is replaced
  by `bcode config general set memory-model-search off`.
- Prompts are edited in Settings or with `bcode config prompts`. Their names changed (`plan.*`, `role.*`,
  `workflow.*`, `memory.*`, `hooks.*`). The `prompts.yml` file is gone.
- Backends are managed with `bcode backends add|rm|ls|show|presets`. Each backend is global. The `backends.yml`
  files are not edited by hand, and there are no per-project ones.
- An agent that stays silent for `agent-idle-minutes` is stopped as stalled. Its backend's `fallback` takes
  the work over by itself. With no fallback left, the agent waits as stalled for you, and
  `bcode agents switch` or `bcode agents stop` decides. The default is 10 minutes (it was 15).
- Claude's skills and hooks come from the core. `bcode install-skills`, `bcode install-hooks` and
  `bcode suggested` are gone, and nothing is written into your repositories.
- `bcode core status` and `bcode core stop` replace `bcode status` and `bcode stop`. `bcode core` runs the core
  in a terminal, and `bcode --version` prints the version.
- The compaction threshold of a plan stage is `compact_above`, a percentage (it was `compact`). The project
  setting is `compact-above`.
- The commit guard (messages and branches that name better-code or an AI) is on by default. Turn it off for one
  project with `bcode config set guard off`.

### Removed

- Telegram, the web dashboard, `bcode setup`, `bcode events` and `bcode install-hooks`.
- `bcode install-skills` and `bcode suggested`, and `bcode backends test`.
- The environment variables `BC_ALLOW_NATIVE_AGENTS`, `BC_ALLOW_ASK_USER_QUESTION` and `BC_ALLOW_BIG_READS`.
  The guards that cannot be turned off are fixed. The read guard turns off with `bcode config set read-guard off`.

### Added

- A macOS app with projects, sessions, the task queue, the Inbox (approvals, questions, memories and plan
  decisions), a plan graph, usage, and settings.
- `bcode usage`: what the work cost, by day, project, plan, stage, task, session, agent, role or model.
  The costs are estimates from Claude Code.
- `bcode read` prints what is on a session's screen. `bcode diff` shows the changes, in parts when they are long.
- `bcode queue edit`, `move`, and `bcode workflow check`, `skip`, `diff` and `stop`.
- `bcode config checks` to set the checks of a project, and `bcode config export` and `bcode config import`
  for all settings, backends and prompts in one file.
- `bcode agents wait` and `bcode agents rm`, `bcode dismiss` for a question, and `bcode plan show` and
  `bcode plan put` for the files of a plan.
- The `bcode` command can be installed and removed from the app. It never changes `/usr/bin` and asks before
  it replaces another `bcode`.
- Release packages: a universal `.dmg` with the app and the command, and a `.tar.gz` with the command alone.
