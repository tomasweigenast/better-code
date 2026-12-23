# better-code

better-code runs Claude Code for you. It keeps your sessions alive in the
background, lets several of them work on one project, and splits big work into
stages. It runs on macOS and is made with Rust.

You still use Claude Code. better-code adds a window to watch and drive your
sessions, a queue of tasks, delegated agents that do small jobs for a session,
plans that span several repositories, and a memory of decisions for each project.

<!-- Screenshots: docs/images, from the demo. -->
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/overview-dark.png">
  <img alt="better-code main window with a project, its sessions and its task queue" src="docs/images/overview-light.png">
</picture>

## Status

This is version 1.0.0. It is for macOS only. Linux and Windows are not supported,
and the old version 0.25.1 (written in Go) is the last one for Linux. See
[CHANGELOG.md](CHANGELOG.md) for what changed from it.

## Requirements

- macOS 13 or newer, Apple silicon or Intel.
- [Claude Code](https://docs.claude.com/en/docs/claude-code) installed and signed in.
  Check it in Terminal with `claude --version`.
- `git`. Tasks and plans work in git repositories.
- An account for Claude Code. better-code does not sign you in and has no account of its own.

## Install

1. Download `better-code-<version>-macos-universal.dmg` from the
   [Releases page](https://github.com/tomasweigenast/better-code/releases).
2. Open the `.dmg` and drag **better-code** to **Applications**.
3. Open it from Applications.

The app is not notarized yet. The first time, macOS may say that it cannot be
checked for malware. To open it:

1. Try to open the app once, and close the message.
2. Open **System Settings > Privacy & Security**.
3. Scroll down to the message about better-code and click **Open Anyway**.
4. Confirm with your password or Touch ID.

Then install the `bc` command. It is the same program the app uses, and you need
it to run things from a terminal. Open the menu **better-code > Install bc command**
or go to **Settings**. If there is already a `bc` on your PATH, the app shows which
one it is and asks before it changes anything. It never touches `/usr/bin/bc`, which
is the macOS calculator.

Check it:

```sh
bc --version
which -a bc        # the first line should be /usr/local/bin/bc
```

## Your first five minutes

Start from a project folder that is a git repository. This example uses a folder
called `api`.

1. **Create a project.** In the app, click **New project…**, or run:

   ```sh
   bc project new demo ~/work/api
   ```

   A project has one or more folders. The first one is the primary folder.

2. **Start a session.** In the app, click **New session** in the project. Or run:

   ```sh
   cd ~/work/api
   bc run -n first
   ```

   Claude Code opens in the window. Press **Ctrl-]** in a terminal to leave it
   running and go back to your shell. `bc attach first` returns to it.

3. **Give a task.** Put a task in the queue and start it:

   ```sh
   bc queue add "Add a hello function to README.md"
   bc workflow start
   ```

   The session takes the task, works, and says it is ready with `bc ready`. bc then runs the
   checks (a review and the tests), asks you to approve the changes in the **Inbox**,
   and commits them when you approve.

4. **Delegate a small job.** A session can send a job to a separate agent. It
   runs on its own and returns an answer:

   ```sh
   bc delegate review --brief "Review the uncommitted changes for bugs"
   ```

5. **Look at the cost.** When the work is done:

   ```sh
   bc usage --by session
   ```

Nothing is written inside your repository. better-code does not add files, hooks or
branches to it.

## Concepts

- **Core.** A background process that owns the sessions, agents and plans. The app
  and the `bc` command are clients of it. It starts when you need it and keeps
  running when you close the app. Closing the app does not stop your sessions.
- **Project.** A named group of folders that belong to the same work.
- **Folder.** A directory of a project, usually a git repository.
- **Session.** One Claude Code process that bc runs in a terminal. It keeps its
  conversation. You can close it and resume it later.
- **Agent.** A headless process that does one job for a session or a plan, and
  then ends. It runs on Claude Code or on another program (a backend).
- **Task.** Something to do, in the queue of a project. A session takes it, and
  the checks and the approval come after.
- **Plan.** Big work split into stages. Stages can run at the same time and can
  change several folders. Each stage works on its own branch. Nothing reaches your
  branches until every stage is done and tested. See [docs/plans.md](docs/plans.md).
- **Memory.** Decisions, conventions, gotchas and facts about a project, kept so
  that the next session does not learn them again. It is off until you turn it on.
  See [docs/memory.md](docs/memory.md).
- **Inbox.** Where bc waits for you: approvals of changes, questions from agents,
  memories that agents proposed, and plan stages that need a decision.

## Command line

Run `bc <command> --help` for every option. Wherever a command takes a session,
give its id, the start of its id, or its name.

| Command | What it does |
|---|---|
| `bc run [dir] [-n name]` | Start a session in a folder and attach to it. `-d` does not attach. |
| `bc ls` | List the running sessions. `-a` also shows the ones that ended. |
| `bc attach <session>` | Show a session here. Ctrl-] leaves it running. |
| `bc send <session> <text>` | Type text into a session and press Enter. |
| `bc kill <session>` | End a session's process. You can resume it later. |
| `bc resume <session>` | Run an ended session again. Claude continues its conversation. |
| `bc queue add \| ls \| move \| rm` | Manage the tasks of a project. |
| `bc workflow start \| status \| approve \| reject` | Follow tasks from start to commit. |
| `bc delegate <role>` | Send a job to a headless agent and print its answer. Roles: `review`, `tests`, `explore`, `read`, `analyze`, `implement`. |
| `bc agents ls \| log \| stop \| switch` | Follow and control agents. |
| `bc ask "question"` / `bc answer <q> <text>` | An agent asks you; you answer. |
| `bc plan validate \| submit \| start \| status` | Check, hand over and follow a plan. |
| `bc memory status \| enable \| search \| add \| pending` | Use the memory of a project. |
| `bc config show \| set \| checks` | Settings of a project. |
| `bc config general` | Settings for all projects. |
| `bc backends ls \| presets \| add \| rm` | Programs that run agents besides Claude. |
| `bc project ls \| new \| add \| remove` | Projects and their folders. |
| `bc usage [--by day\|project\|plan\|...]` | What the work cost, as an estimate. |
| `bc core status \| stop` | The background process. |
| `bc --version` | The version of `bc`. |

## Where your data is

Everything is in one folder: `~/.bc`. It holds the database (projects, sessions,
tasks, plans, memories and the activity log), the worktrees of plans, and the
backend settings.

To use another folder, set `BC_HOME`. It always wins:

```sh
BC_HOME=/tmp/bc-test bc run -d
```

## What leaves your machine

- **Claude Code** sends what a session or an agent reads and writes to Anthropic,
  as it does when you use it alone. That includes your prompts and the code it reads.
- **Backends** (opencode, codex, gemini, or any command you add) send what they
  are given to their own services. Which ones depends on the program.
- **Memory** search and scans can ask a model. With the default setting, that is Claude
  (`haiku`). It sees only what it is asked to search, after bc removes secrets.
- **GitHub.** bc runs `gh` only when you ask for a pull request. bc also checks once
  a day, with one request to the GitHub API, whether there is a newer version. It sends
  nothing about you. Turn it off with `bc config general set check-updates off`, or in
  **Settings**. bc never downloads or installs an update by itself.
- **Nothing else.** bc has no telemetry of its own. The cost numbers come from
  Claude Code, which sends them to a listener on `127.0.0.1` on your machine
  (`telemetry` setting). Turn it off with `bc config general set telemetry off`.

See [docs/data-and-network.md](docs/data-and-network.md) for the details.

## Settings, costs and plans in detail

- [Plans](docs/plans.md): stages, checks, merges, and what the Inbox asks.
- [Memory](docs/memory.md): what it saves, how it finds things, what it removes.
- [Costs](docs/costs.md): what the numbers mean, and why they are estimates.
- [Settings and backends](docs/settings.md): projects, checks, prompts, backends.
- [Command line](docs/cli.md): the full list of commands.
- [Architecture](docs/architecture.md): how the parts fit together.
- [Troubleshooting](docs/troubleshooting.md): common problems.

## Uninstall

1. Stop the background process. It refuses while sessions run, so end them first, or
   use `--force` to stop it anyway:

   ```sh
   bc core stop
   ```

2. Remove the `bc` command. In the app, use **Settings > Install bc command > Uninstall**.
   It removes only the link that points to better-code, and gives back the one it replaced.
3. Delete **better-code** from Applications.
4. Delete your data, if you do not want to keep it: `rm -rf ~/.bc`. This removes
   your sessions history and memories. It does not touch your repositories.
5. Notifications: remove them in **System Settings > Notifications** if you do not want
   the entry there.

better-code installs no background service or login item. Nothing runs after you quit it.

## Common problems

See [docs/troubleshooting.md](docs/troubleshooting.md). The short list:

- `bc` runs the macOS calculator, or runs an old version: run `which -a bc`, then
  **Install bc command** again.
- "is not in any project": create one with `bc project new <name> <dir>`.
- The app says the core is an old version: restart the core from the notice. Your
  sessions come back.
- A commit is refused: its message or branch names better-code or an AI. Change it,
  or turn the guard off for that project with `bc config set guard off`.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT. See [LICENSE](LICENSE). The licenses of the libraries that the app ships are in the
app, in `Contents/Resources/THIRD-PARTY-NOTICES.html`.
