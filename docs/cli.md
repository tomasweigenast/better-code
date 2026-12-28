# Command line

`bcode` is the command line of better-code. Run `bcode <command> --help` for every option.
Wherever a command takes a session, give its id, the start of its id, or its exact name.
Commands that act on a project use the project of the current folder, or `-p <project>`.

## Install

In the app, choose **Install 'bcode' in Terminal…** from the menu, or **Settings > Use bcode in your terminal**.
It creates a link in `/usr/local/bin` to the command inside the app. macOS may ask for your administrator password.
If there was another `bcode` there, it is kept under another name, and put back when you uninstall.

To remove it, choose **Uninstall 'bcode' from Terminal…**. If you already deleted the app, check that the link points
to better-code with `ls -l /usr/local/bin/bcode`, and delete it.

## Sessions

| Command | What it does |
|---|---|
| `bcode run [dir] [-n name] [-p project] [--shell] [-d] [-- args]` | Start a session and attach to it. `-d` does not attach. `--shell` runs a shell. |
| `bcode ls [-a] [--json]` | List sessions. `-a` includes the ones that ended. |
| `bcode attach <session>` | Show a session here. Ctrl-] leaves it running. |
| `bcode read <session> [--history n]` | Print what is on the session's screen. |
| `bcode send <session> <text> [--no-enter]` | Type text into a session. `-` reads standard input. |
| `bcode rename <session> [name]` | Name a session, or remove its name. |
| `bcode kill <session>` | End the process. The session can be resumed. |
| `bcode resume <session> [-d]` | Run an ended session again. Claude continues its conversation. |
| `bcode rm <session>` | Forget a session that ended. |

## Questions and notes

| Command | What it does |
|---|---|
| `bcode ask "text" [-o option]... [--single\|--multi] [--recommended n] [--risk R...\|none] [--timeout 9m] [--wait q]` | Ask the user and print the answer. Without an answer in time, exit code 3. `--risk` names the open risks (ids like `R1`) that the question is about; `none` says it is about something else. It is needed while risks are open. |
| `bcode answer <question> <answer>` | Answer with an option number (`2`, `1,3`) or with text. |
| `bcode questions [--json]` | List the open questions. |
| `bcode dismiss <question>` | Close a question without an answer. |
| `bcode note add \| ls \| get` | Leave and read short notes for the agents of a project. |
| `bcode note dismiss <risk> --body "why"` | Say that a risk that the checks found (an id like `R1a2b3c`) is not real. Only for the session or the agent that does the work, while it corrects it. A test that fails cannot be dismissed. The next review checks the reason, and you see it before you approve. |
| `bcode result ok\|fail <summary>` | Leave the verdict of a check as a note. |
| `bcode criterion <n> met\|unmet <basis>` | Say whether a criterion of the stage is met, and on what you based it. Only the review of a plan stage can say it; a criterion that is not met is a risk. |

In the app, a question waits in the Inbox, and it also covers the terminal of the session that asked it, or whose agent
did. **Hide**, Escape or a click outside leave it for later: it stays in a bar under the terminal, with an **Answer**
button. **Dismiss** closes it, and the agent goes on without an answer.

## Agents and delegation

| Command | What it does |
|---|---|
| `bcode delegate <role> [--brief text \| -f file] [--path file]... [--backend b] [--model m] [--effort e] [--timeout 9m] [-d]` | Run a headless agent and print its answer. Roles: `review`, `tests`, `explore`, `read`, `analyze`, `implement`. |
| `bcode delegate <role> ... --detach` | The same, without waiting: it prints the id of the agent, and better-code writes to the session when it ends. |
| `bcode message send <agent> "text"` | From a session, write to an agent that it delegated to and that is working. `-` reads the text from the standard input. |
| `bcode message send parent "text" [--wait] [--timeout 9m]` | From an agent, write to the session that gave it the work. `--wait` prints the reply; without one in time, exit code 3. |
| `bcode message wait [--timeout 9m]` | From an agent, wait for the next message. |
| `bcode message ls [--json]` | The last messages that this session or agent received. |
| `bcode agents ls` | List the agents that are working. |
| `bcode agents wait <agent>` | Wait for an agent and print its answer. |
| `bcode agents log <agent>` | Print what an agent did. |
| `bcode agents stop <agent>` | Stop an agent. |
| `bcode agents commands <agent>` | The commands that a Claude agent left running in the background, and for how long. |
| `bcode agents stop-command <agent> [command]` | Stop a command of a Claude agent, also one in the background, and not the agent: it sees the command fail and goes on. With several, say which one by its id. Only the user can do it; an agent can't. It is refused if the command can't be told apart from another one. The app has a **Stop command** button for each. |
| `bcode agents switch <agent> --backend b [--model m] [--effort e]` | Give the work to another backend, under the same id. |
| `bcode agents rm <agent>` | Forget an agent whose work is over. |
| `bcode backends ls \| presets \| show <name> \| add <name> [--preset p] \| rm <name>` | The programs that run agents, besides Claude. |

In the app, an agent is under the session that delegated to it, also in a plan. When it ends, fails or gets stuck, better-code
tells that session, unless it waited for the answer: with the next tool call if it works, or as a new message in its terminal if it
does not. It waits while a dialog is open.

## Tasks and the workflow

| Command | What it does |
|---|---|
| `bcode queue [ls] \| add [text] [-s session] \| edit \| move <task> <n> \| rm` | The tasks waiting for a session. `add` reads standard input without text. |
| `bcode workflow start [task]` | Give a session a task. Without one, the next task of the queue. |
| `bcode workflow status` | How the tasks go. |
| `bcode workflow diff` | The changes that wait for approval, as a patch. |
| `bcode workflow check <session> [--agent]` | Run the checks for a session that stopped without saying it finished, or that changed something after it had finished, or run again the ones that could not run. `--agent` lets the agent decide, for a session that had finished. `<session>` can also be a stage, `<plan>/<stage>`. |
| `bcode workflow skip <session>` | Go on without the checks, to your approval. |
| `bcode workflow approve <session>` | Commit and go on with the next task. |
| `bcode workflow reject <session> [text]` | Send the work back to the session. |
| `bcode workflow stop <session>` | Forget the task. The session and the files stay. |
| `bcode ready [--review points] [summary]` | Say that the task of this session is done. `--review` goes before the summary and is what the reviewer has to look at: 3 to 5 short points, at most 600 characters; `-` reads them from the standard input. Run by Claude. |
| `bcode checks run \| keep \| skip <why>` | Say what happens with the checks of the session's own work: all of them again when its turn ends, the ones that run go on, or none and why. Only while they run and you write to the session, or when you leave it to the agent. Run by Claude. |
| `bcode propose [--repo name] [message]` | Propose the commit message for the user to approve. Run by an agent. |
| `bcode diff [files] [--part n]` | See the changes, in parts when they are long. |

## Plans

| Command | What it does |
|---|---|
| `bcode plan validate <name\|file>` | Check a plan and show how it would run, with the criteria of every stage. |
| `bcode plan criteria <plan> [--set]` | Print the criteria of all the stages as one sheet; with `--set`, save the sheet of the standard input, all at once, in the stages that have not started. |
| `bcode plan new <name> < plan.yml` | Save a plan from standard input, and check it. |
| `bcode plan put <plan> <file>` | Save a file that the plan mentions (for `prompt_file`). |
| `bcode plan show <plan> [file]` | Print a saved file of a plan. |
| `bcode plan path <plan>` | Print the folder with the saved files of a plan. |
| `bcode plan submit <plan>` | Hand the plan over. It does not start yet. |
| `bcode plan start <plan>` | Start it, or continue a cancelled one. |
| `bcode plan ls` | List the plans of the project. |
| `bcode plan status <plan>` | How the plan goes, stage by stage. |
| `bcode plan logs <plan> <stage> [-f]` | What the agents of a stage did. `end` is the final step. |
| `bcode plan approve <plan> <stage>` | Commit the work of a stage and go on. |
| `bcode plan reject <plan> <stage> [feedback]` | Send the work of a stage back. |
| `bcode plan answer <plan> <stage> <text>` | Answer the question that a stage waits for. |
| `bcode plan retry <plan> <stage>` | Try a stage again. |
| `bcode plan cancel <plan> [stage]` | Stop a plan or one stage. Its files stay. |
| `bcode plan switch <plan> <stage> [--backend] [--model] [--effort] [--executor]` | Have another agent do a stage. |
| `bcode plan clean <plan>` | Remove the worktrees and the branches of the stages. |
| `bcode plan rm <plan>` | Forget a plan and its files, after cleaning it. |

## Memory

| Command | What it does |
|---|---|
| `bcode memory status` | Whether it is on, and how much there is. |
| `bcode memory enable [--no-extract] [--no-model-search] [--backend b] [--model m]` | Turn it on for all projects. |
| `bcode memory disable` | Turn it off. What is saved stays. |
| `bcode memory search <words> [--text]` | Find memories. `--text` never asks a model. |
| `bcode memory get <id> [--history] [--json]` | Print a memory. |
| `bcode memory ls [--stale] [--unused]` | List memories, pinned first. `--stale`: files that they name changed. `--unused`: nobody was given them in 30 days or more. |
| `bcode memory confirm <id>` | Say that a memory is still true, after its files changed. |
| `bcode memory add --type <kind> --title <t> [--topic k] [--keywords "..."]` | Save a memory. Its content is standard input. |
| `bcode memory edit <id> [--keywords "..."] [< new-content]` | Change a memory. Its new content is standard input, if given. |
| `bcode memory rm <id>` | Forget a memory. |
| `bcode memory pin <id> \| unpin <id>` | Give a memory to everything that starts, or only to the relevant ones. |
| `bcode memory propose --type <kind> --title <t> [--keywords "..."] < content` | Propose a memory for the user to approve. Its content is standard input. |
| `bcode memory pending` | List the proposals, and the saved memories about the same. |
| `bcode memory approve [id...] \| --all` | Save proposals. |
| `bcode memory approve <id> --replace <memory>` | Save a proposal in the place of a memory. |
| `bcode memory reject <id>` | Discard proposals. |
| `bcode memory keywords [--fill] [--yes]` | List the memories without keywords, or have a model write them. |
| `bcode memory scan [--focus text] [--backend b] [--model m] [-d]` | An agent looks for memories in the project. |
| `bcode memory context` | Print what an agent that starts now would get. |
| `bcode memory log` | What happened with the memory, the last first. |

## Settings and projects

| Command | What it does |
|---|---|
| `bcode config [show]` | The settings of the project. `--json` prints them as JSON. |
| `bcode config set <key> <value>` | Change one setting of the project. |
| `bcode config reset <key>` | Put one back to its default. |
| `bcode config checks [ls\|add\|edit\|move\|rm]` | The checks that run after an agent finishes. |
| `bcode config general [show\|set\|reset]` | Settings for all projects. |
| `bcode config prompts [reset <key>]` | The prompts that agents are given. |
| `bcode config export <file>` / `bcode config import <file>` | Settings, backends and prompts in one YAML file. |
| `bcode project ls` | Projects and their folders. |
| `bcode project new <name> <dir>...` | Create a project. The first folder is the primary one. |
| `bcode project rename <project> <name>` | Rename a project. |
| `bcode project add <project> <dir>` | Add a folder. |
| `bcode project remove <project> <folder>` | Remove a folder. The directory is not touched. |
| `bcode project primary <project> <folder>` | Make a folder the primary one. |
| `bcode project rm <project>` | Forget a project and its sessions. Its directories are not touched. |

## Usage and core

| Command | What it does |
|---|---|
| `bcode usage [--by day\|project\|plan\|stage\|task\|session\|agent\|role\|model\|version] [--since 7d] [--plan p] [-p project] [--json]` | What the work cost, as an estimate. |
| `bcode core status` | Show the running core. Fails if there is none. |
| `bcode core stop [--force]` | Stop the core. Refused while sessions or agents run, unless `--force`. |
| `bcode core` | Run the core in this terminal. |
| `bcode --version` | Print the version. |
| `better-code --version`, `better-code --help` | The app itself, from a terminal: print the version or its options and end. Any other option is an error. |
