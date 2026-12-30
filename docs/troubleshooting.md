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

The core, the background process, was started by an earlier version and keeps running after an update of the app.
Until it restarts, the sessions, the plans and the skills that Claude reads are the ones of the old version: Claude
does not know what is new, and `/reload-skills` reads the old ones again.

Click **Restart core…** in the sidebar, or run `bcode core stop` and open the app again. `bcode core stop` refuses
while sessions or agents run; `--force` stops it anyway. `bcode core status` says which version runs.

Claude sessions start again after a restart. Shells and agents are listed as interrupted. Your tasks, plans and
memories stay.

## A session is not found

Give its id, the start of its id, or its exact name. `bcode ls -a` shows the ones that ended.
An ended session comes back with `bcode resume <session>`.

## An agent stopped

It was silent for `agent-idle-minutes` (10 by default), or it printed a usage limit. While a tool call
runs it gets [more time](settings.md#stalled-agents).

- If its backend has a `fallback`, the next backend takes the work by itself. Check with `bcode agents ls`.
- If no fallback is left, the agent waits as stalled. `bcode agents switch <agent> --backend <name>` gives the work to another backend, and `bcode agents stop <agent>` ends it.
- To change the wait, use `bcode config general set agent-idle-minutes <n>`. `0` waits for ever. The new wait counts for new agents, and for one that you `switch`.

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

The read guard stops a whole read of a file longer than `read-guard` lines (350 by default) in Claude Code
sessions and agents.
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

## Open in editor shows the folder in Finder, or says the editor is not installed

With **Automatic**, the folder opens in Finder when no editor is installed: that is the last fallback, not an
editor. Install VS Code, or set the editor in **Settings > General > Editor**. When a command is set and it is not
found, or it fails, the app says which one, and [Settings](settings.md#open-in-editor) explains what it looks for.

## Telegram does not send anything: the topics are off

Telegram sends nothing to a bot without topics. **Settings > Telegram** shows **Turn on topics for the bot** when
they are off. better-code tries to turn them on by itself; if Telegram does not accept it, do it yourself: in
@BotFather, open your bot, go to **Bot Settings**, and turn on **Threaded Mode**. The app goes on by itself once
Telegram accepts it.

## Telegram says another program uses the bot

Telegram gives a bot to one program at a time. Another program with the same token (another copy of better-code,
or a script) takes the updates. better-code keeps retrying, **Settings > Telegram** stays in "Connecting to
Telegram", and the reason is in the log of the core. Stop the other program, or give it its own bot with
its own token.

## Telegram does not answer while the Mac sleeps

The bot runs in the core, and the core needs the Mac awake. When it sleeps, the bot does not answer, and nothing
reaches your phone. Turn on **Keep the Mac awake** in **Settings > General** (it works only while the Mac is plugged
in), or keep the Mac awake another way. Closing the lid still sleeps it. After a restart of the Mac, open the app or
run any `bcode` command.

## Telegram does not answer, and the bot is blocked

If you blocked the bot in Telegram, it stops sending until you write to it again. Unblock the bot in its chat, and
write to it: the next message wakes it.

## Telegram does not accept the token

**Settings > Telegram** says **Telegram does not accept the token** when the token is wrong, or when it was revoked
in @BotFather. Copy the token again from @BotFather (`/token`), or create a new bot with `/newbot`, and paste it in
**Token from BotFather**.

## Getting help

Open an issue at <https://github.com/tomasweigenast/better-code/issues>. Include the version
(`bcode --version`), what you did, and the output of `bcode core status`. Do not include secrets, paths of
your private repositories, or the contents of your memories.
