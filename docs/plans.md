# Plans

A plan splits big work into stages. Each stage works on a branch of its own,
and several stages can run at the same time. When every stage is done, better-code puts
the work together in every repository, or in none.

## Write a plan

A plan is a `plan.yml` file. Ask Claude for one (the `bcode-plan` skill helps it), or write it:

```yaml
name: orders
title: Order history
stages:
  - id: contract
    prompt: Add the types of the order history to both sides.
    folders: [api, web]
    commit: {message: "feat(orders): add the types of the history"}
  - id: endpoint
    prompt: Serve the orders of a customer with those types.
    folders: [api]
    depends_on: [contract]
    commit: {message: "feat(orders): list the orders of a customer"}
  - id: page
    prompt: Show the orders in the page of the customer.
    folders: [web]
    depends_on: [contract]
    commit: {message: "feat(orders): show the history"}
```

Top-level keys: `name`, `title`, `description`, `base`, `max_parallel`, `defaults`,
`check_agents`, `conflict_agent`, `stages`, `merge`, `finish`.

Stage keys: `id`, `title`, `kind` (`task` or `checkpoint`), `prompt`, `prompt_file`, `criteria`,
`folders`, `depends_on`, `commit` (`message` or `messages` per folder), `executor`
(`session` or `headless`), `backend`, `model`, `effort`, `checks` (or `steps`),
`on_done` (`auto` or `ask`; `auto` by default), `max_rounds`, `permission_mode`, `compact_above`,
`tests_by`.

`tests_by` says who writes the tests of a stage that has the `tests` check. The default, `check`, is
the tests agent alone: the implementer is told not to write or change tests. `implementer` also has
the implementer write them, and the tests agent adds what is missing; use it only when you ask for it.
In the app, *About this plan* sets it for the plan, and the stage form for one stage, until the stage
starts.

Some keys from older versions are refused with a message that says what to do:
`commit.files` (everything a stage changes is committed), `acp_policy`, `compact`,
`role`.

## Run it

```sh
bcode plan validate orders.yml     # what runs, in which wave, who does it, and the merge order
bcode plan new orders < orders.yml # save it
bcode plan submit orders           # hand it over; it does not start yet
bcode plan start orders            # start it
bcode plan status orders           # stage by stage
bcode plan logs orders endpoint -f # what the agents of a stage do, live
```

`validate` prints the waves. For the example above: `contract` runs first, then
`endpoint` and `page` at the same time, and the merge order is contract, endpoint, page.

A shell split beside a session (cmd-D, cmd-shift-D) starts in the directory where that session works, such as the worktree of its stage, not in the project folder.

In the app, a plan is a graph. Each stage card shows its branch, who does it with
its model and effort, and its checks with their state, without opening the stage.
Click a stage to see its prompt, its checks, what the agents did, and the changes
in each repository. You can edit a stage that has
not run, hand it over to another agent, try it again, or cancel it.

## Stages, branches and worktrees

- Each stage works in its own git worktree, in `~/.bc/worktrees/<plan>/<stage>`, on a branch named
  `wip/<plan>-<stage>`. Your branches do not move until the end.
- A stage starts from the plan's base, or from its dependencies.
- `max_parallel` limits how many stages run at once.
- A stage runs as an interactive session (`executor: session`) or as a headless agent
  (`executor: headless`). Both get the same checks.

## Acceptance criteria

A task stage can list its `criteria`: sentences about its behavior that someone can check, three to six
as a guide (see the `bcode-plan` skill for good and bad ones):

```yaml
  - id: endpoint
    prompt: Serve the orders of a customer with those types.
    criteria:
      - GET /orders/{customer} returns the orders of that customer, newest first
      - An unknown customer gets 404, not an empty list
```

- Before the plan starts, `bcode plan validate orders` lists the criteria of every stage, one list. To change
  them, `bcode plan criteria orders` prints them as a sheet (`## <stage>`, then `- <criterion>` lines), and
  `bcode plan criteria orders --set < sheet.md` saves the corrected sheet at once. The app shows them
  when a plan that has not started is opened, one row each: **Start** saves what was changed first.
  Changing the whole `plan.yml` with `bcode plan new` works too. Plans without criteria work as before.
- The implementer, the tests agent and the review are all told the criteria. Only the review answers them, with
  `bcode criterion <n> met|unmet "<basis>"`. A criterion that is not met is a risk of the stage: it goes back
  to the agent, and then to the Inbox like any other risk.
- Each criterion ends as one of: **reviewed**
  (the review said it is met, and on what it based that), **not met**, or **not checked**. Nothing else
  counts as a proof: what an agent says about its own work is not a proof. Each new round of checks
  starts again from **not checked**: a proof of an earlier round does not count for the code that it
  checks now.
- `bcode plan status` shows the criteria of each stage, and at the end of the plan the ones that were not
  checked come first. A criterion that is not checked does not stop a stage: the user sees it in the
  status and in the **Criteria** tab of the stage before the end.

## Checks and approval

Every stage runs its checks after the agent says it is finished. The default checks
are a review and the tests. A check can use another backend (`check_agents`). A
risk that remains after the rounds, or that the agent dismissed because it says that it
is not real, always waits for you in the Inbox. `on_done: auto`, the default,
moves on when the checks pass; `on_done: ask` waits for your approval.

A turn that ends while the session still runs background work (a shell started with `run_in_background`)
is not the end of the work: the stage stays on its task, no check starts and no round is used, and the session
shows **Waiting for background work** with what it waits for. When that work ends, Claude Code starts a new turn,
and the end of that turn is judged as usual. If the agent said that it is done with `bcode ready`, the checks
start despite the background work, which may be a dev server that never ends. Otherwise, to go on by hand, write to
the session: the agent can then say that it is done. This needs Claude Code to send the list of background tasks
with its Stop hook; without it, a turn that ends is judged as before.

An agent that the session delegated with `bcode delegate --detach` is background work too: the stage waits for it, and better-code
starts a new turn of the session when it ends. It shows below the session, and it can only change the folders of the stage.

If you write to the session of a stage while its checks run, they go on. If it changes something after it had finished,
the stage waits until you say whether they run again: see [When you write to a session](settings.md#when-you-write-to-a-session).

The agents of the checks don't give their ok while a command of theirs still runs in the background: `bcode result ok`
is refused until it ends or is stopped. Such an agent shows **Waiting for a background command** once its turn is over, and
its panel lists each command, for how long it runs, and **Stop command**. This is only for Claude agents.

A check that could not run (its agent failed, or ended without a result) also waits for you. **Run checks again**, in the
stage, its review and the Inbox, or `bcode workflow check <plan>/<stage>`, runs only the checks that could not run:
the round, the work and the other verdicts stay. If the files changed since they were shown to you, all the checks run.

In `defaults`, `on_done` is the plan's default for the stages that do not set their own.
In the app, *About this plan* has the switch "Wait for my OK after every stage", which sets it
to `ask`. The default is read again when a stage's checks end, so turning it on also stops the
stages that are already running, and a stage with its own `on_done` keeps its own. Turning it off
does not approve a stage that is already waiting for you. The last stage waits as well: the end
of the plan starts once every stage is approved.

## The end of the plan

When all stages are done, `finish` decides what happens. The steps, in order:

- `commit`: each stage is committed once it is approved: by you with `on_done: ask`, or when its
  checks pass with `on_done: auto`.
- `merge`: the stages are put together, away from your branches.
- `tests`: the whole suite of tests runs on the merged result, once. Each stage runs only the tests that
  cover what it changed.
- `integrate`: your branches get the work, in every repository, or in none. Automatic.
- `push` and `pr`: only if the plan asks for them.
- `clean`: removes the worktrees and the `wip/` branches. A branch with work that exists nowhere else, or a
  pull request, stays, and better-code says where.

The default is `commit`, `merge`, `tests`, `integrate`, `clean`. A plan never pushes,
tags or merges a pull request unless its `finish` says so.

If a step fails, the plan stops and tells you why. `bcode plan retry orders <stage>` tries
again. Conflicts go to a merge agent (`conflict_agent`), which asks you when it is not
sure what the right merge is.

## Cancel, switch and clean up

```sh
bcode plan cancel orders [stage]         # stop the plan, or one stage; its files stay
bcode plan switch orders endpoint --backend opencode
bcode plan clean orders                  # remove worktrees and branches of its stages
bcode plan rm orders                     # forget the plan after cleaning it
```

`bcode plan clean` keeps the work that exists nowhere else, and says where it is. The branches that got the work of the plan, or its PR, always stay.
