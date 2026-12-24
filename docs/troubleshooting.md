# Troubleshooting

## `bcode` is not found

The command is installed from the app, in **Settings** or from the menu. Check where your shell finds it:

```sh
which -a bcode
```

The first line should be the path that the app shows after the install. If it is missing, install the command again from the app.

## "is not in any project"

The folder you are in is not a folder of a project. Create one, or add the folder:

```sh
bcode project new demo ~/work/api
bcode project add demo ~/work/web
```

## The app says the core is an old version

The background process was started by an earlier version. The app offers a restart. The
Claude sessions start again after a restart; shells and agents are listed as interrupted, and the
database keeps your tasks, plans and memories. You can also restart from
the terminal: `bcode core stop`, then open the app or run any `bcode` command again.

The sidebar says **Core runs <version>** when the running core is older than the app. **Restart…** asks, and a dialog titled **Restart the core?** lists what the restart ends.

`bcode core stop` refuses while sessions or agents run. `--force` stops the core anyway: the processes of
its sessions end too, and Claude sessions start again when the core does.

## A session is not found

Give its id, the start of its id, or its exact name. `bcode ls -a` shows the ones that ended.
An ended session comes back with `bcode resume <session>`.

## An agent stopped

It was silent for `agent-idle-minutes` (10 by default), or it printed a usage limit.

- If its backend has a `fallback`, the next backend takes the work by itself. Check with `bcode agents ls`.
- If no fallback is left, the agent waits as stalled. `bcode agents switch <agent> --backend <name>` gives the work to another backend, and `bcode agents stop <agent>` ends it.
- To change the wait, use `bcode config general set agent-idle-minutes <n>`. `0` waits for ever.

## An agent does not see an MCP server or a skill

Agents that only read (`review`, `read`, `explore`, `analyze` and custom checks that do not edit) start without your
MCP servers and skills, to cost less. A brief that begins with a skill, such as `/my-skill`, does not work in them either.
Give the work to one that edits: `bcode delegate implement`, or a custom check with **edits** on. With Codex, agents
that read go without your apps, and keep your MCP servers.

## "Claude Code did not run the hook of better-code"

An agent of a plan changed something, or ran a command, and the hook that keeps it in its folders said nothing. It is
stopped, and what it changed stays in the worktree of its stage, where you can see it.

- Check that hooks are not turned off in your Claude Code settings (`disableAllHooks`).
- Then try the stage again: `bcode plan retry <plan> <stage>`.
- If it happens again after an update of Claude Code, open an issue with the output of `claude --version`.

## A commit is refused

The guard refuses commit messages, branches and files that name better-code or an AI. Change
the message or the branch name. For one project you can turn the guard off:

```sh
bcode config set guard off
```

## Reading a big file is refused

The read guard stops a whole read of a file longer than `read-guard` lines (350 by default).
Read it in parts, or ask a read agent: `bcode delegate read --path big.rs --brief "..."`. To turn
the guard off for a project, `bcode config set read-guard off`.

## Memory finds nothing

- Check that it is on: `bcode memory status`.
- If it is on but few memories exist, search by words with `--text`.
- Memories saved without keywords are harder to find: `bcode memory keywords --fill`.
- Proposals wait for you: `bcode memory pending`, then `bcode memory approve --all`.
- `bcode memory log` says what happened with the memory.

## The model for memory search is slow

Searches time out after 30 seconds, and a search that times out uses the words only. A task waits for it at most
5 seconds.
Turn the model off with `bcode config general set memory-model-search off`.

## The app does not open: "cannot be checked for malware"

The app is not notarized yet. Open **System Settings > Privacy & Security**, find the message about
better-code, and click **Open Anyway**. See [Install](../README.md#install).

## A session or an agent cannot find claude, git or another program

The app starts with a minimal PATH, the one that Finder gives, and it reads the PATH of your login
shell for the programs it runs. Check that `claude --version` works in Terminal. If it does
and the app still cannot find it, say so in an issue, with the output of `which claude`.

## Getting help

Open an issue at <https://github.com/tomasweigenast/better-code/issues>. Include the version
(`bcode --version`), what you did, and the output of `bcode core status`. Do not include secrets, paths of
your private repositories, or the contents of your memories.
