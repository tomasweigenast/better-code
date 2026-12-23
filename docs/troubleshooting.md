# Troubleshooting

## `bc` is the calculator, or an old version

macOS has a `bc` calculator in `/usr/bin`. Check which one you run:

```sh
which -a bc
```

The first line should be `/usr/local/bin/bc`, or the path shown in **Settings > Install bc command**.
If it is not, open the app and install the command again. better-code never changes `/usr/bin/bc`.
If another `bc` comes first in your PATH, the app says which one it is.

## "is not in any project"

The folder you are in is not a folder of a project. Create one, or add the folder:

```sh
bc project new demo ~/work/api
bc project add demo ~/work/web
```

## The app says the core is an old version

The background process was started by an earlier version. The app offers a restart. The
sessions come back after a restart. Your tasks and plans stay. You can also restart from
the terminal: `bc core stop`, then open the app or run any `bc` command again.

`bc core stop` refuses while sessions or agents run. End them, or use `--force`.

## A session is not found

Give its id, the start of its id, or its exact name. `bc ls -a` shows the ones that ended.
An ended session comes back with `bc resume <session>`.

## An agent stopped

It was silent for `agent-idle-minutes` (10 by default), or it printed a usage limit.

- If its backend has a `fallback`, the next backend takes the work by itself. Check with `bc agents ls`.
- Otherwise, `bc agents switch <agent> --backend <name>` gives the work to another backend.
- To change the wait, use `bc config general set agent-idle-minutes <n>`. `0` waits for ever.

## A commit is refused

The guard refuses commit messages, branches and files that name better-code or an AI. Change
the message or the branch name. For one project you can turn the guard off:

```sh
bc config set guard off
```

## Reading a big file is refused

The read guard stops a whole read of a file longer than `read-guard` lines (350 by default).
Read it in parts, or ask a read agent: `bc delegate read --path big.rs --brief "..."`. To turn
the guard off for a project, `bc config set read-guard off`.

## Memory finds nothing

- Check that it is on: `bc memory status`.
- If it is on but few memories exist, search by words with `--text`.
- Proposals wait for you: `bc memory pending`, then `bc memory approve --all`.
- `bc memory log` says what happened with the memory.

## The model for memory search is slow

Searches time out after 30 seconds, and a search that times out uses the words only.
Turn the model off with `bc config general set memory-model-search off`.

## The app does not open: "cannot be checked for malware"

The app is not notarized yet. Open **System Settings > Privacy & Security**, find the message about
better-code, and click **Open Anyway**. See [Install](../README.md#install).

## A session or an agent cannot find claude, git or another program

The app starts with a minimal PATH, the one that Finder gives, and it reads the PATH of your login
shell for the programs it runs. Check that `claude --version` works in Terminal. If it does
and the app still cannot find it, say so in an issue, with the output of `which claude`.

## Getting help

Open an issue at <https://github.com/tomasweigenast/better-code/issues>. Include the version
(`bc --version`), what you did, and the output of `bc core status`. Do not include secrets, paths of
your private repositories, or the contents of your memories.
