# Settings and backends

Settings live in the app (**Settings**) and in the `bc config` command. Both write the same values.

## Settings for all projects

```sh
bc config general                         # show them
bc config general set telemetry off
bc config general set agent-idle-minutes 15   # 0 keeps a silent agent for ever
bc config general set log-days 90         # 0 keeps it for ever
bc config general set transcript-days 30  # the agents that ended, with what they did
bc config general reset telemetry
```

| Key | Default | Meaning |
|---|---|---|
| `telemetry` | on | Get the cost and tokens of sessions from Claude Code. |
| `agent-idle-minutes` | 10 | How long an agent may be silent before it is stopped as stalled. |
| `log-days` | 90 | How long the activity log is kept. |
| `transcript-days` | 30 | How long the ended agents and what they did are kept. Plans that go on keep theirs. |
| `memory` | off | Remember things of each project. |
| `memory-extract` | on | Look for memories to propose when work ends. |
| `memory-model-search` | on | Ask a model when a search finds little. |
| `memory-backend` | claude | What runs the memory model. |
| `memory-model` | haiku | The model for the memory. |

## Settings for one project

```sh
bc config show                    # the settings of the project of this folder
bc config set max-rounds 3        # how many times checks can send work back
bc config set auto-approve on     # go on without asking when nothing was found
bc config set commit on           # commit after approval
bc config set clear on            # clear the conversation after the commit
bc config set next on             # take the next task of the queue
bc config set read-guard 350      # bigger files are not read whole; `off` turns it off
bc config set guard off           # the guard that refuses commits naming bc or an AI
bc config set compact-above 50    # compact a session above this percentage of context
bc config set messages agent      # who writes commit messages: agent, session or user
bc config set messages-model sonnet
```

Use `-p <project>` when you run the command outside the project's folder.

## Checks

The checks run after an agent says it is finished. Each check is a step; steps in one
group run at the same time, and groups run one after the other.

```sh
bc config checks                          # list them
bc config checks add lint --prompt "Run the linter and report failures"
bc config checks edit review --model sonnet
bc config checks move tests --before review   # put tests in a group before review
bc config checks rm lint
```

The default is a review, then the tests.

## Prompts

Every prompt that bc sends to an agent can be changed. A prompt uses `{{ name }}`
for the values bc fills in. The list is in `bc config prompts`:

```sh
bc config prompts                 # every prompt, what it is for, and whether it changed
bc config prompts reset workflow.fix
```

A prompt that would not work is not saved, and bc says why. Prompts are also in
**Settings > Prompts**.

## Backends

A backend is a program that runs agents, besides Claude Code. Claude is built in.

```sh
bc backends presets               # the ready ones: cmd, cmd-acp, codex, gemini, opencode
bc backends add opencode --preset opencode
bc backends ls
bc backends show opencode         # its spec as JSON
bc backends rm opencode
```

To write one, give its spec as JSON on standard input to `bc backends add <name>`. The keys:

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
  the Agent Client Protocol.

Choose the backend of the checks with `bc config checks`, and of a delegation with `--backend`.

## Stalled agents

An agent that writes nothing for `agent-idle-minutes` is stopped as stalled. The same
happens when it prints a usage or rate limit and goes quiet. What happens next:

- If its backend has `fallback` entries, the next one takes the work over by itself. It gets
  the original task, why the first one stopped, and what that one did.
- If there is no fallback, the run ends with an error that says it stopped responding,
  or that the usage ran out.
- `bc agents switch <agent> --backend <name>` hands the work of an agent to another backend,
  under the same id.

There is no setting that makes bc wait for you before it switches; see
[CHANGELOG.md](../CHANGELOG.md).

## Export and import

```sh
bc config export bc.yml           # settings, backends and prompts, in one file
bc config import bc.yml           # apply them here; `-` reads standard input
```
