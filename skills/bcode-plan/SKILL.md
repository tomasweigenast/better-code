---
name: bcode-plan
description: How to turn a request into a plan of stages that better-code runs by itself, each in its own worktrees, with checks and a merge at the end in one or several repositories. Use it when the user asks for a plan, wants to split a big piece of work or run parts of it in parallel or with different models, or asks how a plan goes.
---

# Planning work in stages

You write the plan; better-code runs it. Don't implement anything, commit or start agents
for the work itself. The user starts the plan, unless they asked you to.

## 1. Look before you split

Read the code that the request touches (delegate big reads: `bcode delegate analyze`) and find
out what is already there. Decisions that change the split are the user's: ask with `bcode ask`
before writing. `bcode project ls` shows the folders of the project and their aliases.

## 2. Split it

- **A stage is one change** that fits in the context of one agent and in one commit message for
  each repository. If a message needs an "and", split the stage.
- **Contracts first.** Types, schemas, endpoints and shared scaffolding go in a stage of their
  own. What uses them depends on it and can then run at the same time.
- **Stages that run at the same time don't touch the same files.** Say in each prompt which
  files are its own. Lock files, indexes and route tables count too.
- **A checkpoint where parallel work meets.** It has no prompt: it only runs its checks on the
  stages it depends on, together. For small stages, `checks: []` and one checkpoint cost less
  than a review of each.
- **Depend only on what is needed.** Every `depends_on` that is not real makes the plan slower.
- **Several repositories.** Put them in one stage (`folders: [api, web]`) if the change is small
  and makes no sense in halves. Otherwise, one stage for each, with the contract before them.
  A stage also sees the work of its dependencies in the other repositories.
- **Who does it.** A strong model for contracts and delicate parts, a cheaper one for work that
  is well described. `executor: headless` for mechanical work, or for another backend
  (`bcode backends ls`); `session` if the user may want to talk to it.
- `on_done: ask` where the user has to see the result before others build on it. The default is
  `auto` (go on when the checks pass); in the app, *About this plan* turns the plan's default to `ask`.

## 3. Write the prompts

Whoever does a stage knows nothing of this conversation or of the other stages. Each prompt
says:

- the goal and why, and what is already there, with paths;
- the files that it may change, and the ones that it must not;
- the contract with the other stages: names, types, routes, formats, written out;
- when it is done, and the commands that prove it (format, lint, build);
- the tests. A stage that changes behaviour has the `tests` check, and the tests agent writes them: the
  prompt lists the cases that matter, and doesn't ask the implementer for tests or to change them. Leave
  `tests_by` out (`check` is the default: only the tests agent writes them); `tests_by: implementer` is
  only for when the user asks for it. A stage with nothing to test, such as docs or a pure move, has no
  `tests` check. Each stage runs only the tests that cover what it changes, and the whole suite runs
  once, at the end: don't ask for it in a stage. If the project has several kinds of tests (unit, integration, end to end), say the command
  that runs some of them by name, and what they need to have running.

Don't ask it to commit, push, merge or create branches, nor to write reports or notes in files.
What another stage has to know goes in `bcode note add --kind handoff`.

### Acceptance criteria

Each task stage lists 3 to 6 `criteria`: sentences that say what the stage must do, as a user would see
it, and that someone can check. The user reads all of them before the plan starts, in one list, and
corrects them there. Then the implementer is told them, the tests agent writes tests for them, and the
review answers each one: met, with what it looked at, or not met, which sends the work back.

- One sentence each, about behavior, not code: what happens, for whom, with what input.
- Checkable: a test or a reader of the change can say yes or no.
- Only what this stage does. The other stages have their own list.
- Not the same as the prompt: the prompt says how to do it, the criteria say how to know it is done.
- Checkpoints and mechanical changes (a rename, a version bump) need none.

Good:

```yaml
criteria:
  - GET /orders/{customer} returns the orders of that customer, newest first
  - An unknown customer gets 404, not an empty list
  - Each order has the id, the date and the total in cents
```

Bad, and why:

- `Add an OrdersService class` — describes code, not behavior.
- `The code is clean and well tested` — nobody can check it.
- `Fix the bug` — which bug, and what does fixed look like?
- `Orders are sorted, paginated, cached and exported as CSV` — four criteria in one sentence; split it.

To change a plan before it starts, edit its `plan.yml` and save it again with `bcode plan new`.

### Leave no trace

Commit messages, the title and text of the PR, branch names, code and comments must never
mention better-code, `bcode`, the plan, its stages or agents: write them as if a person had done
the work. The names of the plan and of the stages end up in temporary branches, and the title in
the one of the PR, so take them from the change (`orders`, `endpoint`; not `stage-1`). In the
prompts, describe the work and don't talk about "the plan" or "stage 2".

## 4. Save, check and submit it

better-code keeps the files. Never write them in the repositories, and never edit them where
they are: save them again.

```sh
bcode plan put orders contract.md <<'EOF'
...
EOF
bcode plan new orders <<'EOF'
...the plan.yml, last...
EOF
bcode plan validate orders
bcode plan submit orders
```

- `new` saves the plan and checks it. If something is wrong, it says what: correct it and run it
  again. `bcode plan show orders [file]` prints a file, and `-l` lists them.
- `validate` prints the stages, the waves, the merge order and what the user should know. Look
  at it: are the waves what you wanted? Show it to the user in a few lines.
- `submit` hands it over **without starting it**, and prints its id. Submitting it again
  replaces it while it has not started.
- Only if the user asked you to run it: `bcode plan submit orders --start`, or `bcode plan start <id>`.

## The format

```yaml
name: orders                    # letters, digits, . _ -
title: Order history            # the branch of a PR comes from it: feat/order-history
description: The endpoint with the orders of a customer, and its page.
base: main                      # where the stages start; by default, what is checked out
max_parallel: 3                 # stages at the same time
defaults:                       # for all the stages; each one can say something else
  executor: session             # session: Claude in a terminal | headless: any backend
  model: sonnet
  effort: medium
  checks: [review, tests]
  on_done: auto                 # auto (the default): go on if the checks find nothing | ask: the user approves
check_agents:                   # who runs the checks
  review: {model: opus, effort: high}
conflict_agent: {model: opus}   # who solves the conflicts between stages
stages:
  - id: contract
    title: The types of an order
    prompt_file: contract.md    # saved with `bcode plan put`; or `prompt: |` for a short one
    criteria:                   # what must be true when it is done (see below)
      - Each order has its id, its date and its total in cents
    folders: [api, web]         # aliases of folders of the project
    model: opus
    on_done: ask
    commit:
      messages:                 # one for each repository
        api: "feat(orders): add the schema of the history"
        web: "feat(orders): add the types of the history"
  - id: endpoint
    prompt_file: endpoint.md    # without folders, the primary one
    depends_on: [contract]
    commit: {message: "feat(orders): list the orders of a customer"}
  - id: page
    prompt_file: page.md
    folders: [web]
    depends_on: [contract]
    executor: headless
    backend: codex              # one of `bcode backends ls`, with a model of its own
    commit: {message: "feat(orders): show the history"}
  - id: together
    kind: checkpoint
    depends_on: [endpoint, page]
    checks:
      - [review, tests]         # at the same time
      - name: types             # and then one of your own
        prompt: Compare the types of web with the responses of api.
merge:
  order: [contract, endpoint]   # the first ones to merge; the others go after them
  instructions: Keep the routes in alphabetical order.   # for whoever solves conflicts
finish: [commit, merge, tests, clean]
```

**Options**, in `defaults` and in each stage: `executor`, `backend`, `model`, `effort`, `checks`,
`on_done` (`auto` by default), `max_rounds` (times that the checks can send the work back), `permission_mode` (of
Claude in a session; `auto` by default, so that it doesn't wait for permissions that nobody
sees), `compact_above` (percentage of its context) and `tests_by` (`check`, the default, or `implementer` when the user asks).
Without `checks` or `max_rounds`, the settings of the project count.

**`checks`** is a list of groups that run one after the other. Each item is `review`, `tests`, a
list of checks that run at the same time, or one of your own: `{name, prompt, edits, backend,
model, effort}`. With `edits: true` it can change files. `[]` is none.

**`folders`** are the ones that the stage changes. Each repository gets its own worktree, and two
folders of the same repository share it. Folders without git can only be read.

**`commit`**: `message` is used in every repository with changes, and `messages`, by the alias of
a folder, makes them different. Follow the style of the last commits of each repository. Without
one, the project decides who writes it: an agent, the session or the user.

**`merge`** also has, for a PR: `branch` (by default, `<type>/<slug of the title>`), `pr_base`,
`pr_title` and `pr_body`.

**`finish`** is what happens once every stage is done, always in this order: `commit`, `merge`,
`tests`, `integrate`, `push`, `pr`, `clean`. By default, `commit`, `merge`, `tests`, `integrate`, `clean`.
`integrate` gives the merged work to the user's branches. It always comes with `merge`, so don't write it: a plan
that names it is refused. `pr` implies `push`.
Only add `push` or `pr` if the user asked for them.

## What happens then

Each stage works on a branch `wip/<plan>-<stage>`, in worktrees away from the user's files, with
the work of the stages it depends on. Its checks run, what they find goes back to it, and it is
committed.

At the end better-code itself merges the stages, apart, in every repository, and runs the whole suite of tests.
Only if all the repositories are fine it moves the user's branches (or the one of the PR): all of
them or none. An agent solves the conflicts, and asks the user when the right answer is not
clear. If the user has changes in the way, it stops and says so.

`clean` removes the worktrees and the branches of the stages, except the ones with work that is
nowhere else. The branch of the PR stays.

## Follow it

```sh
bcode plan ls
bcode plan status orders            # every stage, what it waits for and what to do
bcode plan logs orders endpoint     # what its agents did; `end` for the merge
```

- Starting, approving, rejecting, cancelling, retrying and cleaning are the user's decisions:
  `bcode plan start|approve|reject|cancel|retry|clean`. Tell them what waits for them, and run one
  only if they say so. Never use `--force` by yourself: it removes work.
- `bcode plan answer <plan> <stage> <text>` gives a stage the answer of the user, not yours.
- When the end stopped, `bcode plan status` says why. Once it is corrected, `bcode plan retry <plan>`
  goes on from there. `bcode plan retry <plan> <stage>` tries a stage again.
- `bcode plan switch <plan> <stage> --backend <name> --model <name>` has another agent go on with a
  stage, for example if one ran out of quota. The user decides that too.
- After a crash or a restart, it goes on by itself.
