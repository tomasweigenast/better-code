# Command line

`bc` is the command line of better-code. Run `bc <command> --help` for every option.
Wherever a command takes a session, give its id, the start of its id, or its exact name.
Commands that act on a project use the project of the current folder, or `-p <project>`.

## Sessions

| Command | What it does |
|---|---|
| `bc run [dir] [-n name] [-p project] [--shell] [-d] [-- args]` | Start a session and attach to it. `-d` does not attach. `--shell` runs a shell. |
| `bc ls [-a] [--json]` | List sessions. `-a` includes the ones that ended. |
| `bc attach <session>` | Show a session here. Ctrl-] leaves it running. |
| `bc read <session> [--history n]` | Print what is on the session's screen. |
| `bc send <session> <text> [--no-enter]` | Type text into a session. `-` reads standard input. |
| `bc rename <session> [name]` | Name a session, or remove its name. |
| `bc kill <session>` | End the process. The session can be resumed. |
| `bc resume <session> [-d]` | Run an ended session again. Claude continues its conversation. |
| `bc rm <session>` | Forget a session that ended. |

## Questions and notes

| Command | What it does |
|---|---|
| `bc ask "text" [-o option]... [--single\|--multi] [--recommended n] [--timeout 9m] [--wait q]` | Ask the user and print the answer. Without an answer in time, exit code 3. |
| `bc answer <question> <answer>` | Answer with an option number (`2`, `1,3`) or with text. |
| `bc questions [--json]` | List the open questions. |
| `bc dismiss <question>` | Close a question without an answer. |
| `bc note add \| ls \| get` | Leave and read short notes for the agents of a project. |
| `bc result ok\|fail <summary>` | Leave the verdict of a check as a note. |

## Agents and delegation

| Command | What it does |
|---|---|
| `bc delegate <role> [--brief text \| -f file] [--path file]... [--backend b] [--model m] [--effort e] [--timeout 9m] [-d]` | Run a headless agent and print its answer. Roles: `review`, `tests`, `explore`, `read`, `analyze`, `implement`. |
| `bc agents ls` | List the agents that are working. |
| `bc agents wait <agent>` | Wait for an agent and print its answer. |
| `bc agents log <agent>` | Print what an agent did. |
| `bc agents stop <agent>` | Stop an agent. |
| `bc agents switch <agent> --backend b [--model m] [--effort e]` | Give the work to another backend, under the same id. |
| `bc agents rm <agent>` | Forget an agent whose work is over. |
| `bc backends ls \| presets \| show <name> \| add <name> [--preset p] \| rm <name>` | The programs that run agents, besides Claude. |

## Tasks and the workflow

| Command | What it does |
|---|---|
| `bc queue [ls] \| add [text] [-s session] \| edit \| move <task> <n> \| rm` | The tasks waiting for a session. `add` reads standard input without text. |
| `bc workflow start [task]` | Give a session a task. Without one, the next task of the queue. |
| `bc workflow status` | How the tasks go. |
| `bc workflow diff` | The changes that wait for approval, as a patch. |
| `bc workflow check <session>` | Run the checks for a session that stopped without saying it finished. |
| `bc workflow skip <session>` | Go on without the checks. |
| `bc workflow approve <session>` | Commit and go on with the next task. |
| `bc workflow reject <session> [text]` | Send the work back to the session. |
| `bc workflow stop <session>` | Forget the task. The session and the files stay. |
| `bc ready [summary]` | Say that the task of this session is done. Run by Claude. |
| `bc propose [--repo name] [message]` | Propose the commit message for the user to approve. Run by an agent. |
| `bc diff [files] [--part n]` | See the changes, in parts when they are long. |

## Plans

| Command | What it does |
|---|---|
| `bc plan validate <name\|file>` | Check a plan and show how it would run. |
| `bc plan new <name> < plan.yml` | Save a plan from standard input, and check it. |
| `bc plan put <plan> <file>` | Save a file that the plan mentions (for `prompt_file`). |
| `bc plan show <plan> [file]` | Print a saved file of a plan. |
| `bc plan path <plan>` | Print the folder with the saved files of a plan. |
| `bc plan submit <plan>` | Hand the plan over. It does not start yet. |
| `bc plan start <plan>` | Start it, or continue a cancelled one. |
| `bc plan ls` | List the plans of the project. |
| `bc plan status <plan>` | How the plan goes, stage by stage. |
| `bc plan logs <plan> <stage> [-f]` | What the agents of a stage did. `end` is the final step. |
| `bc plan approve <plan> <stage>` | Commit the work of a stage and go on. |
| `bc plan reject <plan> <stage> [feedback]` | Send the work of a stage back. |
| `bc plan answer <plan> <stage> <text>` | Answer the question that a stage waits for. |
| `bc plan retry <plan> <stage>` | Try a stage again. |
| `bc plan cancel <plan> [stage]` | Stop a plan or one stage. Its files stay. |
| `bc plan switch <plan> <stage> [--backend] [--model] [--effort] [--executor]` | Have another agent do a stage. |
| `bc plan clean <plan>` | Remove the worktrees and the branches of the stages. |
| `bc plan rm <plan>` | Forget a plan and its files, after cleaning it. |

## Memory

| Command | What it does |
|---|---|
| `bc memory status` | Whether it is on, and how much there is. |
| `bc memory enable [--no-extract] [--no-model-search] [--backend b] [--model m]` | Turn it on for all projects. |
| `bc memory disable` | Turn it off. What is saved stays. |
| `bc memory search <words> [--text]` | Find memories. `--text` never asks a model. |
| `bc memory get <id> [--history] [--json]` | Print a memory. |
| `bc memory ls` | List memories, pinned first. |
| `bc memory add --type <kind> --title <t> [--topic k]` | Save a memory. Its content is standard input. |
| `bc memory edit <id> [< new-content]` | Change a memory. Its new content is standard input, if given. |
| `bc memory rm <id>` | Forget a memory. |
| `bc memory pin <id> \| unpin <id>` | Give a memory to everything that starts, or only to the relevant ones. |
| `bc memory propose --type <kind> --title <t> < content` | Propose a memory for the user to approve. Its content is standard input. |
| `bc memory pending` | List the proposals. |
| `bc memory approve [id...] \| --all` | Save proposals. |
| `bc memory reject <id>` | Discard proposals. |
| `bc memory scan [--focus text] [--backend b] [--model m] [-d]` | An agent looks for memories in the project. |
| `bc memory context` | Print what an agent that starts now would get. |
| `bc memory log` | What happened with the memory, the last first. |

## Settings and projects

| Command | What it does |
|---|---|
| `bc config [show]` | The settings of the project. `--json` prints them as JSON. |
| `bc config set <key> <value>` | Change one setting of the project. |
| `bc config reset <key>` | Put one back to its default. |
| `bc config checks [ls\|add\|edit\|move\|rm]` | The checks that run after an agent finishes. |
| `bc config general [show\|set\|reset]` | Settings for all projects. |
| `bc config prompts [reset <key>]` | The prompts that agents are given. |
| `bc config export <file>` / `bc config import <file>` | Settings, backends and prompts in one YAML file. |
| `bc project ls` | Projects and their folders. |
| `bc project new <name> <dir>...` | Create a project. The first folder is the primary one. |
| `bc project rename <project> <name>` | Rename a project. |
| `bc project add <project> <dir>` | Add a folder. |
| `bc project remove <project> <folder>` | Remove a folder. The directory is not touched. |
| `bc project primary <project> <folder>` | Make a folder the primary one. |
| `bc project rm <project>` | Forget a project and its sessions. Its directories are not touched. |

## Usage and core

| Command | What it does |
|---|---|
| `bc usage [--by day\|project\|plan\|stage\|task\|session\|agent\|role\|model] [--since 7d] [--plan p] [-p project] [--json]` | What the work cost, as an estimate. |
| `bc core status` | Show the running core. Fails if there is none. |
| `bc core stop [--force]` | Stop the core. Refused while sessions or agents run, unless `--force`. |
| `bc core` | Run the core in this terminal. |
| `bc --version` | Print the version. |
