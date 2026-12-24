# Changelog

All notable changes to better-code are documented in this file.

The project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html). release-please writes the
section of each version from the commits.

## 1.0.0 (2026-12-24)


### ⚠ BREAKING CHANGES

* better-code 1.0, rewritten in Rust with a macOS app

### Features

* better-code 1.0, rewritten in Rust with a macOS app ([f35627e](https://github.com/tomasweigenast/better-code/commit/f35627e9621e8bfc7314d580230cb42eea7de34d))

## 1.0 is a rewrite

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

Commands of 0.25.1 are named here as they were (`bc ...`). Their new names are in the same line.

- Project settings are flat keys of `bcode config`: `max-rounds`, `auto-approve`, `commit`, `clear`, `next`,
  `messages`, `read-guard`, `guard`, `compact-above`. The old keys `pipeline`, `on_done`, `after_approval`,
  `hold`, `limits` and `commit_prompt` are gone. The checks are set with `bcode config checks`.
- A session says it is ready with `bcode ready`. In 0.25.1 it ended its last line with `BC_READY`.
- Tasks never push, tag or merge. A plan pushes or opens pull requests only when its `finish` asks for them.
- `plan.yml`: `commit.files`, `acp_policy`, `compact` and `role` are refused, with a message that says what to
  do. Giving both `checks` and `steps` is refused. `bcode plan new <name>` reads the plan from standard input.
  `bc plan step` and `bc plan handoff` are gone: the core runs the end of a plan.
- Memory keeps its own database. The engram engine and its download are gone. `bc memory enable --no-llm` is now
  `bcode config general set memory-model-search off`.
- Prompts are edited in Settings or with `bcode config prompts`, and their names changed (`plan.*`, `role.*`,
  `workflow.*`, `memory.*`, `hooks.*`). The `prompts.yml` file is gone.
- Backends are managed with `bcode backends add|rm|ls|show|presets`. Each backend is global. `backends.yml` is
  not edited by hand, and there are no per-project ones.
- An agent silent for `agent-idle-minutes` is stopped as stalled. Its backend's `fallback` takes the work over
  by itself. With no fallback left, the agent waits as stalled, for you, until `bcode agents switch` or
  `bcode agents stop`. The default is 10 minutes (0.25.1 used 15).
- Claude's skills and hooks come from the core, as a plugin. Nothing is written into your repositories.
  `bc install-skills` and `bc install-hooks` are gone.
- `bc daemon` is `bcode core`, and `bc status` and `bc stop` are `bcode core status` and `bcode core stop`.
  There is no `bc restart`: the app offers a restart after an update. `bc version` is `bcode --version`.
- `bc config --list` is `bcode project ls`.
- The compaction threshold of a plan stage is `compact_above`, a percentage (it was `compact`). The project
  setting is `compact-above`, 50 by default.
- The commit guard is on by default (messages and branches that name better-code or an AI). Turn it off for one
  project with `bcode config set guard off`.

### Removed

- Telegram, the web dashboard (`bc dashboard`), `bc setup`, `bc events`, `bc suggested`, `bc install-skills`,
  `bc install-hooks`, and `bc backends test`.
- The environment variables `BC_ALLOW_NATIVE_AGENTS`, `BC_ALLOW_ASK_USER_QUESTION` and `BC_ALLOW_BIG_READS`.
- The per-project `backends.yml` and the `prompts.yml` file.

### Always on

These are not settings. They are on in every session:

- Claude's `AskUserQuestion` is refused. Questions go through `bcode ask`, where you answer them.
- Claude's own subagents (the `Agent` tool, `Task` in older versions, and `Workflow`) are refused. Claude delegates with
  `bcode delegate`.
- Agents of Codex and opencode do not start agents of their own.
- Agents that only read start without your MCP servers, your skills and Claude Code's automatic memory, and with four
  tools. With Codex, without your apps. Agents that edit keep them.
- An agent of a plan is stopped if Claude Code does not run the hook that keeps it in its folders.
- Claude's editing tools cannot write a `plan.yml` file anywhere, nor anything in better-code's data folder. In a plan
  stage, they cannot write outside the stage's folders.

These two can be turned off per project:

- The read guard refuses to read a file with more than 350 lines whole (`bcode config set read-guard off`).
- The commit guard refuses messages and branches that name better-code or an AI (`bcode config set guard off`).

### Added

- A macOS app with projects, sessions, the task queue, the Inbox (approvals, questions, memories and plan
  decisions), a plan graph, usage, and settings.
- `bcode usage`: what the work cost, by day, project, plan, stage, task, session, agent, role, model or
  version of better-code. The costs are estimates from Claude Code. By role and by version it also shows how the
  checks went.
- `bcode read` prints what is on a session's screen. `bcode diff` shows the changes, in parts when they are long.
- `bcode note dismiss`: the agent says that a risk of its review is not real, and why. The next review checks the
  reason, and the approval shows it. With `auto-approve` on, a dismissed risk waits for you.
- Memories have keywords, that only the search reads: `--keywords` in `bcode memory add`, `edit` and `propose`, and
  `bcode memory keywords --fill` to have a model write the missing ones.
- A long request is also searched by its sentences, and a session that takes a task gets the memories that a model
  chose for it, without waiting more than 5 seconds.
- A memory says when the files that it names changed since it was saved. **Still true** and `bcode memory confirm` take the
  mark away, and `bcode memory ls --stale` lists the marked ones.
- A proposed memory is shown next to the saved ones about the same, and can take their place: **Replace** in the Inbox, or
  `bcode memory approve p12 --replace m7`. The history keeps both.
- `bcode memory ls --unused` and **Never used** list the memories that no session or agent was given in 30 days.
- `bcode memory scan` reads the accepted decision records of a repository.
- `bcode queue edit`, `move`, and `bcode workflow check`, `skip`, `diff` and `stop`.
- `bcode config checks` to set the checks of a project, and `bcode config export` and `bcode config import`
  for all settings, backends and prompts in one file.
- `bcode agents wait` and `bcode agents rm`, `bcode dismiss` for a question, and `bcode plan show` and
  `bcode plan put` for the files of a plan.
- The `bcode` command can be installed and removed from the app. It never changes `/usr/bin` and asks before
  it replaces another `bcode`.
- Release packages: a universal `.dmg` with the app and the command, and a `.tar.gz` with the command alone.
