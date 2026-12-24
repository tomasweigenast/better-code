<p align="center">
  <img src="docs/images/icon.png" width="128" alt="better-code icon">
</p>

# better-code

better-code runs Claude Code for you. It keeps your sessions alive in the
background, lets several of them work on one project, and splits big work into
stages. It runs on macOS. The command line is `bcode`.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/plan-dark.png">
  <img src="docs/images/plan-light.png" alt="A plan in two repositories: its stages, who works in each one and what needs you, with demo data">
</picture>

You still use Claude Code. better-code adds a window to watch and drive your
sessions, a queue of tasks, agents that do small jobs for a session, plans that
span several repositories, and a memory of decisions for each project.

## Status

Version 1.0.0 is for macOS only. Linux and Windows are not supported yet. This
version is a rewrite, and it starts with no data from earlier versions. See
[CHANGELOG.md](CHANGELOG.md).

## Requirements

- macOS 13 or newer, on Apple silicon or Intel.
- [Claude Code](https://docs.claude.com/en/docs/claude-code) installed and signed in.
  Check it in Terminal with `claude --version`.
- `git`. Tasks and plans work in git repositories.

## Install

1. Download `better-code-<version>-macos-universal.dmg` from the
   [Releases page](https://github.com/tomasweigenast/better-code/releases).
2. Open the `.dmg` and drag **better-code** to **Applications**.
3. Open it from Applications.

Releases are not notarized yet, so macOS blocks the first start. To open it:

1. Try to open the app once, and close the message.
2. Open **System Settings > Privacy & Security**.
3. Scroll down to the message about better-code and click **Open Anyway**.
4. Confirm with your password or Touch ID.

Control-click, Open no longer works on macOS 15 and later.

The app works on its own. The terminal command is optional: see
[Use bcode in your terminal](#use-bcode-in-your-terminal-optional).

## Your first five minutes

Everything here works in the app. The terminal commands are the other way to do
the same, and they need the optional command. Start from a folder that is a git
repository. This example uses a folder called `api`.

1. **Create a project.** In the app, click **New project…** and choose the folder
   `api`. A project has one or more folders. The first one is the primary folder.
   In a terminal, after the optional command is installed:

   ```sh
   bcode project new demo ~/work/api
   ```

2. **Start a session.** In the project, click **New Claude session** (or **+** next to the project). Claude Code opens in
   a terminal of the app. Your session keeps running when you close the app. In a terminal:

   ```sh
   cd ~/work/api
   bcode run -n first
   ```

   Press **Ctrl-]** to leave a session in a terminal running, and `bcode attach first` to return to it.

   <picture>
     <source media="(prefers-color-scheme: dark)" srcset="docs/images/session-dark.png">
     <img src="docs/images/session-light.png" alt="A Claude Code session in the app, with a question from one of its agents, with demo data">
   </picture>

3. **Give a task.** Add a task to the project's queue, and start it. The session
   takes the task and works on it. When it says it is ready, better-code runs the
   checks (a review and the tests) and asks you to approve the changes in the
   **Inbox**. When you approve, the changes are committed. In a terminal:

   ```sh
   bcode queue add "Add a hello function to README.md"
   bcode workflow start
   ```

4. **Delegate a small job.** A session can send a job to a separate agent. The agent
   runs on its own and returns an answer. You see it in the agents of the project.
   In a terminal:

   ```sh
   bcode delegate review --brief "Review the uncommitted changes for bugs"
   ```

5. **Look at the cost.** In the app, open **Window > Usage**. In a terminal:

   ```sh
   bcode usage --by session
   ```

## Use bcode in your terminal (optional)

The `bcode` command drives better-code from a terminal, such as Terminal or iTerm.
Use it to follow a plan, to answer a question an agent asked, or to attach a terminal to
a session. The app does all of this too, and the app and its sessions work without the command.

Install it from the app: choose **Install 'bcode' in Terminal…** from the menu, or use the row
**Use bcode in your terminal** in **Settings**, with its **Install** button. The app shows which `bcode` is already on your PATH, if there is one,
and asks before it changes anything.

What it creates: a link named `bcode` in `/usr/local/bin` that points to the command
inside the app. If that folder is not writable, macOS asks for your administrator
password. If there was another `bcode` there, the app keeps it under another name and
puts it back when you uninstall.

Check it:

```sh
bcode --version
which -a bcode       # the first line should be /usr/local/bin/bcode
```

To undo it, choose **Uninstall 'bcode' from Terminal…** from the menu, or use **Uninstall** in the same
row in **Settings**. If the app is already
deleted, remove the link with `rm /usr/local/bin/bcode`. Remove it only if it points
to better-code (`ls -l /usr/local/bin/bcode`).

## Concepts

- **Core.** A background process that owns the sessions, agents and plans. The
  app and the `bcode` command are its clients. It starts when a client needs it.
  See [When the core runs](#when-the-core-runs).
- **Project.** A named group of folders that belong to the same work.
- **Folder.** A directory of a project, usually a git repository.
- **Session.** One Claude Code process that better-code runs in a terminal. It keeps its
  conversation, so you can close it and resume it later.
- **Agent.** A headless process that does one job for a session or a plan, and
  then ends. It runs on Claude Code or on another program (a backend).
- **Task.** Work to do, in the queue of a project. A session takes it. The checks
  and the approval come after.
- **Plan.** Big work split into stages. Stages can run at the same time and can
  change several folders. Nothing reaches your branches until every stage is done
  and tested. See [docs/plans.md](docs/plans.md).
- **Memory.** Decisions, conventions, gotchas and facts about a project, kept so
  that the next session does not learn them again. It is off until you turn it on.
  It says when the files that a memory names changed.
  See [docs/memory.md](docs/memory.md).
- **Inbox.** Where better-code waits for you: approvals of changes, questions from agents,
  memories that agents proposed, and plan stages that need a decision.

## Command line

Run `bcode <command> --help` for every option. Wherever a command takes a session,
give its id, the start of its id, or its name.

| Command | What it does |
|---|---|
| `bcode run [dir] [-n name]` | Start a session in a folder and attach to it. `-d` does not attach. |
| `bcode ls` | List the running sessions. `-a` also shows the ones that ended. |
| `bcode attach <session>` | Show a session here. Ctrl-] leaves it running. |
| `bcode send <session> <text>` | Type text into a session and press Enter. |
| `bcode kill <session>` | End a session's process. You can resume it later. |
| `bcode resume <session>` | Run an ended session again. Claude continues its conversation. |
| `bcode queue add \| ls \| move \| rm` | Manage the tasks of a project. |
| `bcode workflow start \| status \| approve \| reject` | Follow tasks from start to commit. |
| `bcode delegate <role>` | Send a job to a headless agent and print its answer. Roles: `review`, `tests`, `explore`, `read`, `analyze`, `implement`. |
| `bcode agents ls \| log \| stop \| switch` | Follow and control agents. |
| `bcode ask "question"` / `bcode answer <q> <text>` | An agent asks you, and you answer. |
| `bcode plan validate \| submit \| start \| status` | Check, hand over and follow a plan. |
| `bcode memory status \| enable \| search \| add \| pending \| ls --stale` | Use the memory of a project. |
| `bcode config show \| set \| checks` | Settings of a project. |
| `bcode config general` | Settings for all projects. |
| `bcode backends ls \| presets \| add \| rm` | Programs that run agents besides Claude. |
| `bcode project ls \| new \| add \| remove` | Projects and their folders. |
| `bcode usage [--by day\|project\|plan\|...]` | What the work cost, as an estimate. |
| `bcode core status \| stop` | The background process. |
| `bcode --version` | The version of `bcode`. |

## Where your data is

Everything is in one folder, `~/.bc`. It holds the database (projects, sessions,
tasks, plans, memories and the activity log), the worktrees of plans, the plugin
that gives Claude its skills, and the settings you changed.

When a core starts without `BC_HOME` and `~/.bc` does not exist yet, it moves the data of the
previous build, `~/.better-code-next`, to `~/.bc`. That happens once. It is skipped, and the app says
why, if a core is still running in the old folder, if plans keep worktrees in it, or if the move
fails (the reason goes to `move-failed.txt` in the old folder). `~/.better-code`, the data of
versions 0.x, is never read or changed.

To use another folder, set `BC_HOME`. It always wins:

```sh
BC_HOME=/tmp/bc-test bcode project ls
```

better-code does not read or change `~/.better-code`, the data of earlier versions.

## What better-code writes in your repositories

Nothing that names better-code ends up in your repositories, their branches,
their commits or their pull requests. The guard refuses commit messages and
branch names that do.

What better-code does add, and what happens to it:

- **Plans** make worktrees, and a branch per stage, while they run. Both are
  temporary. `bcode plan clean` removes them, and a plan's `clean` step does it
  when the plan ends. A branch that holds work nowhere else, or a pull request,
  stays and better-code says so.
- **Plan worktrees** live in `~/.bc/worktrees`, not inside your repository.
- **Git metadata** is the only trace in the repository: git keeps a list of
  worktrees in `.git`, until the worktrees are removed.

See [docs/data-and-network.md](docs/data-and-network.md).

## What leaves your machine

- **Claude Code** sends what a session or an agent reads and writes to Anthropic,
  as it does when you use it alone.
- **Backends** (opencode, codex, gemini, or a command you add) send what they are
  given to their own services. This depends on the program.
- **Memory** search and scans can ask a model. By default that is Claude (`haiku`).
  It sees what is searched, or the start of a task, and the memories of the project, after
  better-code removes secrets.
- **GitHub.** better-code runs `gh` only when a plan asks for a pull request. The app also checks
  once a day, with one request to the GitHub API, whether a newer release exists, and shows a note
  with a link to its notes, which you can dismiss. Only the app does this; the core does not.
  Turn it off with `bcode config general set check-updates off`, or in **Settings → Updates**
  (**Check for updates**). Nothing is downloaded or installed.
- **Nothing else.** better-code has no telemetry of its own. Cost numbers come from Claude
  Code, which sends them to a listener on `127.0.0.1`. Turn that off with
  `bcode config general set telemetry off`.

See [docs/data-and-network.md](docs/data-and-network.md) for the details.

## When the core runs

The core starts when the app or a `bcode` command needs it. The core owns the
sessions, so closing the app does not stop them.

The core stops by itself when nothing is left to do: no app or command connected,
and no session, agent or plan working. It waits about a minute before it stops.

To stop it yourself:

```sh
bcode core status          # is it running, and which version
bcode core stop            # refuses while sessions or agents run
bcode core stop --force    # stops it with sessions running; see below
```

`--force` ends the processes of the sessions too. When the core starts again, it
brings the sessions back as far as it can. What comes back is in
[Data and network](docs/data-and-network.md#the-core).

## Keeping the token use low

better-code makes Claude read less, and spend less on the big jobs.

- **Read less, delegate big reads.** The skill for better-code tells Claude to delegate big reads and to do
  small things itself. When the read guard refuses a file, the message tells Claude to search with `rg`
  and read a slice, or to delegate the question.
- **The read guard.** A file with more than 350 lines is not read whole. A read without a line limit is refused, and so
  are `cat`, `less` and `more` of such a file, and `head` or `tail` asking for more lines than the limit.
  Commands with pipes or other shell syntax are not checked. Change the limit or turn it off for one
  project: `bcode config set read-guard 350`, or `bcode config set read-guard off`.
- **Delegate the big reads.** `bcode delegate read --path <file> --brief "<question>"` sends a question to a
  read agent, which returns only the answer. It runs on `sonnet` with low effort by default. For a
  cheaper model, add `--model haiku`.
- **Compact long conversations.** A session is compacted when its checks start, if its context passed
  `compact-above`, 50 % by default. That is a percentage of the limit where Claude Code compacts by itself: with
  400,000 tokens, as in the models of 1M, 50 is about 200,000. Change it with `bcode config set compact-above 70`, or turn it off with
  `bcode config set compact-above off`.

To see what the work cost, see [Costs](docs/costs.md).

## Settings, costs and plans in detail

- [Plans](docs/plans.md): stages, checks, merges, and what the Inbox asks.
- [Memory](docs/memory.md): what it saves, how it finds things, and what it removes.
- [Costs](docs/costs.md): what the numbers mean, and why they are estimates.
- [Settings and backends](docs/settings.md): projects, checks, prompts, backends.
- [Command line](docs/cli.md): the full list of commands.
- [Architecture](docs/architecture.md): how the parts fit together.
- [Troubleshooting](docs/troubleshooting.md): common problems.

## Uninstall

1. Stop the core. It stops by itself about a minute after nothing runs. To stop it now, run
   `bcode core stop` (it refuses while sessions run; add `--force` to end them too).
2. Remove the terminal command, if you installed it: use **Uninstall** in the app (see
   [Use bcode in your terminal](#use-bcode-in-your-terminal-optional)). It removes only a link to better-code.
3. Delete **better-code** from Applications.
4. Delete your data, if you do not want to keep it: `rm -rf ~/.bc`. This removes
   your session history and memories. It does not touch your repositories.

## Common problems

See [docs/troubleshooting.md](docs/troubleshooting.md). The short list:

- `bcode: command not found`: install the command from the app, or run `which -a bcode`.
- "is not in any project": create one with `bcode project new <name> <dir>`.
- The app says the core is an old version: restart the core from the notice. Claude sessions start
  again; shells and agents are listed as interrupted. See [Data and network](docs/data-and-network.md#the-core).
- A commit is refused: its message or its branch names better-code or an AI.
  Change it, or turn the guard off for that project with `bcode config set guard off`.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT. See [LICENSE](LICENSE). The licenses of the libraries that the app ships are in
the app, in `Contents/Resources/THIRD-PARTY-NOTICES.html`.
