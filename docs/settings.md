# Settings and backends

Settings live in the app (**Settings**) and in the `bcode config` command. Both write the same values.

## Settings for all projects

```sh
bcode config general                         # show them
bcode config general set telemetry off
bcode config general set agent-idle-minutes 15   # 0 keeps a silent agent for ever
bcode config general set log-days 90         # 0 keeps it for ever
bcode config general set transcript-days 30  # the agents that ended, with what they did
bcode config general set keep-awake on       # keep the Mac awake while work runs, plugged in only
bcode config general set sound off           # the app makes no sound
bcode config general set editor "code --new-window"   # what Open in editor starts; empty is automatic
bcode config general set review-window on    # Review opens in a window of its own, maximized
bcode config general reset telemetry
```

| Key | Default | Meaning |
|---|---|---|
| `telemetry` | on | Get the cost and tokens of sessions from Claude Code. |
| `agent-idle-minutes` | 10 | How long an agent may be silent before it is stopped as stalled. A tool call that runs gets [more](#stalled-agents). |
| `log-days` | 90 | How long the activity log is kept. |
| `transcript-days` | 30 | How long the ended agents and what they did are kept. Plans that go on keep theirs. |
| `memory` | off | Remember things of each project. |
| `memory-extract` | on | Look for memories to propose when work ends. |
| `memory-model-search` | on | Ask a model when a search finds little, and at the start of a task or an agent. |
| `memory-backend` | claude | What runs the memory model. |
| `memory-model` | haiku | The model for the memory. |
| `check-updates` | on | The app asks GitHub once a day whether there is a newer version. |
| `keep-awake` | off | Keep the Mac awake while a session, an agent or a plan runs. Only while it is plugged in. |
| `sound` | on | The app plays a short sound when something new waits for you. |
| `editor` | empty | The editor for Open in editor: a command, with its arguments. Empty is automatic. |
| `review-window` | off | Clicking Review opens the review in a window of its own, maximized, instead of a tab. |

`keep-awake` is also **Keep the Mac awake** in **Settings > General**. It uses `caffeinate`, and only while work
runs: when nothing runs, the Mac sleeps as usual. Closing the lid still puts a Mac to sleep.

`review-window` is also **Review in a window** in **Settings > General**. The review opens in its own window, which fills
the usable area of the screen where the main window is (the menu bar and the Dock stay visible, and the window keeps its
title bar). It is a normal window of the same Space, not the full screen of macOS. The first one is maximized; when you
move or resize it, its place and size are kept for the next review window. Esc or Cmd+W closes it, and a draft that you
wrote stays. The window closes by itself when the work no longer waits for your review, as the tab does.

`sound` is also **Play a sound** in **Settings > General**. The app plays it each time something new waits for you, also
when you are looking at it: a permission, a question, work that needs your approval, an agent or a plan that cannot go
on, or a session that ended its turn.

A session that only ended its turn stops waiting for you as soon as you look at it: its tab is the current one and the
window of the app is active. What asks for something, such as a permission or a question, waits until you answer it.

## Open in editor

**Open in editor** opens a folder in an editor. It is in the menu of a project folder, of a session (the folder
where it works), of a stage of a plan (its worktree; with several repositories, one item for each), of an agent,
and of a review (**More** in its header). The command palette has it for the session or the review in front of
you. The app does it, not the core: the editor opens on the screen where you look, and only the folders that
better-code shows are offered.

The editor is set in **Settings > General > Editor**, or with `bcode config general set editor`:

- **Automatic** (empty): VS Code if it is installed, else Cursor, Zed or Sublime Text if one of them is, else the
  system's handler for folders. VS Code is found by its command `code`, in PATH or inside the application, or by
  its application when there is no command. The same goes for the others: `cursor`, `zed` and `subl`.
- A known editor, from the list in **Settings > General > Editor** (only those that are installed).
- A command of your own, such as `code --new-window` or `"/Applications/My Editor.app/Contents/MacOS/cli" --new-window`.
  It is split into words the way a shell splits them, but nothing else is run by a shell: `$HOME`, `~`, pipes and
  `;` are just characters. Spaces separate words, quotes group them, and a backslash escapes the next character.
  The folder is added as the last argument, so a path with spaces is one argument.

**The last fallback is not an editor.** When no editor is installed, the folder opens with `open <folder>`, which
on macOS shows it in **Finder**. Install VS Code, or set a command, to open it in an editor.

If the app cannot open the folder, it shows why, and names this setting: the command is not installed, it ends
with an error, or the quotes in the setting do not close. An app started from Finder has a short PATH, so
better-code also looks for the editors in `/usr/local/bin`, `/opt/homebrew/bin` and inside the applications.

## Sizes

The app keeps the place and size of its window, the width of the sidebar, the splits between tabs, and the dividers of a
review and of a plan: the next one opens as you left the last one. There is nothing to turn on.

## Remote control

The Telegram bot is set up in **Settings > Telegram**, not here. See [Telegram](telegram.md).

## Settings for one project

```sh
bcode config show                    # the settings of the project of this folder
bcode config set max-rounds 3        # how many times checks can send work back
bcode config set auto-approve on     # go on without asking when nothing was found
bcode config set commit on           # commit after approval
bcode config set clear on            # clear the conversation after the commit
bcode config set next on             # take the next task of the queue
bcode config set read-guard 350      # bigger files are not read whole; `off` turns it off
bcode config set guard off           # the guard that refuses commits naming bcode or an AI
bcode config set compact-above 50    # compact a session when its checks start, above this percentage
bcode config set messages agent      # who writes commit messages: agent, session or user
bcode config set messages-model sonnet
```

Use `-p <project>` when you run the command outside the project's folder.

With `auto-approve` on, better-code still asks you when something is not clear: a risk is left after the last round,
the agent dismissed a risk (it says that it is not real, and why), or a check did not open every file or could not do
all that it tried.

`read-guard` limits large reads in Claude Code sessions and agents, including review, tests, and custom checks.
It covers `Read` and simple `cat`, `less`, `more`, `head`, or `tail` commands. When a read exceeds the limit,
Claude is told to search and read a part, or to ask a read agent. Commands with pipes or other shell syntax and
agents on other backends are outside the read guard.

`compact-above` is looked at when the checks start, and at no other moment: a session in the middle of a task is
not compacted by better-code. The percentage is of the limit where Claude Code compacts by itself, not of the whole
context of the model. In the models of 1M that limit is 400,000 tokens, so 50 is about 200,000.

## Checks

The checks run after an agent says it is finished. Each check is a step; steps in one
group run at the same time, and groups run one after the other.

```sh
bcode config checks                          # list them
bcode config checks add lint --prompt "Run the linter and report failures"
bcode config checks edit review --model sonnet
bcode config checks move tests --before review   # put tests in a group before review
bcode config checks rm lint
```

The default is a review, then the tests.

### When you write to a session

**While its checks run**, they go on, and what they find waits until the session has answered you. The agent decides what
to do with them:

- It only answers: they go on.
- It changes files: it says whether they go on (`bcode checks keep`) or start again when its turn ends
  (`bcode checks run`). If it says nothing, they stop and you are asked.
- You ask it not to check the work: they stop (`bcode checks skip`), and the work goes to your approval.

**When it had already finished**, and files changed since, the checks don't start by themselves. The Inbox, the session and
Telegram ask you:

- **Run checks**: all of them, from the start.
- **Let agent decide**: the session looks at what changed, and runs them or says why they are not needed.
- **Don't run**: the work goes to your approval as it is.

The same happens when a session without a task says that it finished. If nothing changed, the work goes back to
your approval. Work without its checks always waits for your approval, also with `auto-approve` on, and says why.

You are not asked after **Send back**, nor when the agent corrects what the checks found: the checks run again.

## Prompts

Every prompt that better-code sends to an agent can be changed. A prompt uses `{{ name }}`
for the values bcode fills in. The list is in `bcode config prompts`:

```sh
bcode config prompts                 # every prompt, what it is for, and whether it changed
bcode config prompts reset workflow.fix
```

A prompt that would not work is not saved, and better-code says why. Prompts are also in
**Settings > Prompts**, which marks the ones you modified. **Restore default…** drops your text, after asking.

## Backends

A backend is a program that runs agents, besides Claude Code. Claude is built in.

```sh
bcode backends presets               # the ready ones: cmd, cmd-acp, codex, gemini, opencode
bcode backends add opencode --preset opencode
bcode backends ls
bcode backends show opencode         # its spec as JSON
bcode backends rm opencode
```

To write one, give its spec as JSON on standard input to `bcode backends add <name>`. The keys:

- `command`, `args`: the program and its arguments. `{model}`, `{effort}`, `{dir}` and `{prompt}`
  are filled in. An argument that ends up empty is dropped with the option before it.
- `edit_args`: added for roles that may edit files. `run_args`: added for roles that may run commands.
- `input`: `stdin` (default) or `argument`.
- `model`, `models` (aliases), `efforts`, `default_effort`.
- `timeout` (for example `30m`) and `idle_timeout`.
- `env`: `inherit` (only these variables of yours) and `values`.
- `response`: `format` (`text`, `json` or `jsonl`), `pointer` (a JSON pointer to the text),
  `match`, `take`.
- `fallback`: backends that take over, in order, when this one fails.
- `transport: acp`, `acp_policy` (`auto`, `manual`, `strict`), `acp_allow_commands`: for backends that speak
  the Agent Client Protocol. With `auto` and `strict`, the tests agent edits test files without asking. They are known
  by their name, such as `a_test.go`, `test_a.py`, `a_spec.rb`, `a.test.ts` or `ATest.java`.

An agent does not start agents of its own, because you would not see them. For `codex exec`, better-code turns off
`multi_agent` and `multi_agent_v2` when it says that they are on. For opencode it sets `OPENCODE_CONFIG_CONTENT` to
deny the `task` tool. If your backend already names `multi_agent` in its `args`, or you already have that variable,
yours stays.

Codex agents that only read also go without `apps`, the ones that you connected to Codex. If your backend turns `apps`
on or off in its `args`, yours stays. Your MCP servers of Codex stay.

Choose the backend of the checks with `bcode config checks`, and of a delegation with `--backend`.

## Stalled agents

An agent that writes nothing for `agent-idle-minutes` is stopped as stalled. The same
happens when it prints a usage or rate limit and goes quiet.

A tool call that runs, such as a long command, is not silence by itself. While it runs, the
agent gets that much more: the `timeout` that its command asks for, or 10 minutes if it asks for
none, up to 2 hours. With the default of 10, a command with a timeout of 10 minutes can keep the
agent quiet for 20.

Stopping an agent ends its commands too, also those that opened a process group of their own.
What it left running and no longer descends from it, such as a daemon, is not ended.

What happens next:

- If its backend has `fallback` entries, the next one takes the work over by itself. It gets
  the original task, why the first one stopped, and what that one did.
- If no fallback is left, the agent waits as stalled, for you. Give the work to another backend
  with `bcode agents switch <agent> --backend <name>`, or end it with `bcode agents stop <agent>`.
- Memory jobs (the extraction and the scan) that stall just fail. They do not wait for you.

There is no setting that makes an agent wait for you before a fallback takes over.

## Costs

The Usage window and `bcode usage` show what the work cost, by day, project, plan, session, model and more.

- The amounts are an estimate made by Claude Code, not your bill.
- `no data` means that the program did not report its usage. It is not zero, and it is left out of the sums.
- `bcode config general set telemetry off` stops getting the numbers of the sessions. If you already have
  OpenTelemetry configured, better-code leaves it alone and reads the cost from the status line.
- By role and by version, it also shows how the checks went: how many ran and failed, and the rounds of corrections.

## Export and import

```sh
bcode config export settings.yml           # settings, backends and prompts, in one file
bcode config import settings.yml           # apply them here; `-` reads standard input
```
