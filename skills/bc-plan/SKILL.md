---
name: bc-plan
description: Use when the user asks to plan a milestone/stage and split it into sub-stages (to run in parallel, to save context, or to assign models). Writes a better-code plan (plan.yml + one self-contained prompt per sub-stage, stored through `bc plan new|put`) that `bc plan` executes in per-stage git worktrees, with per-stage model/backend, review/tests and a final merge.
---

# Planning multi-stage work for `bc plan`

When the user asks you to plan a stage and split it into sub-stages, produce a plan
that better-code can run. Do **not** implement anything, commit, or start subagents.

## 1. Audit first
Read the relevant code/docs (bounded reads; see `bc-read`). Classify the scope as
already done / built but not wired / missing. Record open decisions with a provisional
answer so nothing blocks; the final gate confirms them with the user.

## 2. Write the plan sources
bc stores the plan sources (under `~/.better-code`, outside the repo). **Never write them
yourself**: no plan files in `~/.better-code`, in a `.plan/` dir or anywhere in the repo (a hook
denies `plan.yml` and `~/.better-code`). Pass each file to bc on stdin with a heredoc:

```sh
bc plan put <name> README.md <<'EOF'
...
EOF
bc plan put <name> M9.1-api-base.md <<'EOF'
...
EOF
bc plan new <name> <<'EOF'      # plan.yml, last
...
EOF
```
`bc plan show <name> [file]` prints a stored file, `bc plan show -l <name>` lists them.

- `README.md`: the audit, the split, decisions, risks.
- One prompt per sub-stage, e.g. `M9.1-api-base.md`. Each prompt is **self-contained**: the
  executing agent starts with no context. Include goal, files/packages it owns, files it must
  not touch, acceptance criteria, how to test, and the repo rules (format, lint, tests). The
  stage runs in its own worktree and branch; it must not merge, push or tag.
  **Tests**: when the stage runs the `tests` check with `tests_by: check` (the default), the
  check writes the tests, not the implementer: describe the cases to cover under a heading
  "Tests (written by the tests check)" instead of asking the implementer for them, and the repo
  rules say "make it compile" (not "run the tests"). With `tests_by: implementer`, or without a
  `tests` check, ask the implementer for its tests as usual.
- `plan.yml`:

```yaml
name: m9                        # letters, digits, . _ -  (branches: bc/<name>/<stage>)
title: Public API v1            # short human name (shown in the dashboard)
description: Router, health endpoint, landing copy and URL tests.   # one or two lines
base: origin/main               # optional git ref; default HEAD
max_parallel: 3                 # stages running at once
defaults:
  executor: session             # session = interactive claude (attachable) | headless = backend run
  backend: claude               # headless only: claude | opencode | cmd | ... (bc backends ls)
  model: sonnet
  effort: medium
  checks: [review, tests]       # run after each stage, in series; [] = none
  # steps: replaces checks when you need parallel steps or custom agents.
  # Each item is a group run in series; a list inside runs in parallel.
  #   steps:
  #     - [review, tests]                                  # both at once
  #     - {name: docs, prompt: "Check README matches the CLI flags"}   # custom agent (read-only)
  #     - {name: bench, prompt: "Run the benchmarks, FALLA if slower", edits: true, model: haiku}
  on_done: auto                 # auto: continue when checks pass | ask: wait for the user's OK
  max_rounds: 2                 # fix rounds when a check finds RISK / failing tests
  permission_mode: auto         # session stages only (claude --permission-mode); default auto,
                                # so unattended stages don't block on permission prompts
  tests_by: check               # check (default): the tests check writes the tests, the
                                # implementer doesn't | implementer: the implementer writes them, the check audits
conflict_agent: {backend: claude, model: sonnet}   # optional: resolves conflicts merging a stage's deps
check_agents:                   # who runs the checks
  review: {backend: claude, model: sonnet, effort: high}
  tests:  {backend: claude, model: sonnet}
stages:
  - id: M9.1
    title: API base
    prompt_file: M9.1-api-base.md
    model: opus
    commit:                     # bc commits the stage's changes after approval (see below)
      message: "feat(api): base router and health endpoint"
  - id: M9.2
    prompt_file: M9.2-copy.md
    depends_on: [M9.1]
    commit: {message: "feat(copy): landing copy"}
  - id: M9.5
    prompt_file: M9.5-url-tests.md
    depends_on: [M9.1]
    executor: headless          # mechanical work on a cheap backend
    backend: opencode
    checks: [tests]
  - id: wave2-check             # optional: checks once over the merge of a wave
    kind: checkpoint
    depends_on: [M9.2, M9.5]
    checks: [review, tests]
  - id: M9.8
    title: gate
    prompt_file: M9.8-gate.md
    depends_on: [wave2-check]
    model: opus
    effort: high
    on_done: ask
merge:
  order: [M9.1, M9.5, M9.2, wave2-check, M9.8]
  instructions: "Optional extra instructions for the final merge."
  # branch: plan/M9               # with pr: where the stages are merged (default plan/<id>)
  # pr_base: main                 # with pr: the PR's base (default: the branch checked out then)
finish: [commit, merge, tests, clean]   # the default; see "Finish steps"
```

### Finish steps
`finish` lists what happens once every stage is done: `commit` (each stage on its branch,
after approval), `merge`, `tests`, `push`, `pr`, `clean`. Default `[commit, merge, tests, clean]`;
`[]` does nothing. `merge` needs `commit`; `push` and `pr` need `merge` (`pr` implies `push`).
Without `commit` no stage may depend on another. Only add `push`/`pr` when the user asked for
them. The user can change them in the dashboard (plan settings) until the stages are done.

### Commits
Give every task stage a `commit` with a Conventional Commits `message` (no AI attribution).
Do **not** list files: each stage runs in its own worktree, so bc commits everything the
stage changed (including files the executing agent added that you could not foresee) with
that message after the stage is approved. A stage without `commit` is committed by its own
agent. Checkpoints need no `commit`.

If a stage is too big for one commit message to describe, split the stage, not the commit.
When a stage legitimately spans several concerns, use a multi-line message (`message: |`)
with a summary line and a short body.

### Notes between stages
Stages and their checks talk through bc, never through files: `bc note add --kind info|handoff
[--to <stage>] "<one-line title>"` (detail on stdin), `bc note ls`, `bc note get <id>`; checks end
with `bc result ok|fail "<summary>"`. bc already tells every stage this; in a stage prompt just
say what it must hand off (e.g. "leave a handoff note for M9.2 with the router's API").

**Never ask a stage to write findings, reports, handoffs, questions or progress logs to a
file**, in `.plan/` or anywhere else, even if the repo already keeps such files from earlier
work. Ask for notes instead: one `bc note add --kind risk|nit|info` per finding (detail on
stdin), `--kind handoff --to <stage>` for what a later stage needs, `bc ask` for questions. A
stage that must gather the others' results (a checkpoint, a final gate) reads them with
`bc note ls`. Files in the repo are only the project's deliverables: code, tests and the docs
the user asked for. If the user explicitly wants a report file committed, make it the
deliverable of one stage that builds it from the notes.

## 3. Choosing the split
- **Waves without shared files**: stages in the same wave must not edit the same files, or
  their branches will conflict when a later stage merges them. Put shared scaffolding in an
  earlier stage. If they still conflict, bc hands the conflict to a resolver agent, which asks
  the user (`bc plan answer <plan> <stage> <text>`) whenever the right merge is unclear.
- **Size**: a stage should fit comfortably in one context window (S/M). Split L stages.
- **Model by risk**: `opus` for foundations, cross-cutting design and the final gate;
  `sonnet` + `medium` for bounded implementation; `headless` + a cheap backend
  (`opencode`, `cmd`) for mechanical work (ports, test tables, renames, docs).
- **Checks placement**: per-stage `checks` (or `steps`, for parallel/custom ones) for risky stages; `checks: []` plus a
  `checkpoint` after a wave when stages are small and independent (one review of the
  integrated result is cheaper than N reviews).
- **Gate**: end with a stage (or checkpoint) that verifies the whole milestone and confirms
  the provisional decisions with the user (`on_done: ask`).

## 4. Validate, register and hand off
Run `bc plan validate <name>` and fix any error it reports. Then register it
with better-code, **without starting it**, so it shows up in the dashboard and `bc plan ls`:
```sh
bc plan submit <name>
```
Show the user the validate table (waves, agents, checks, merge order). If you revise the plan
before it starts, run `bc plan submit` again: it replaces the registered plan.

Only when the user asks to run it (or they press "Start plan" in the dashboard):
```sh
bc plan start <name>
```
The current session (`$BC_SESSION_ID`) receives the finish steps when every stage is done; if it
is closed by then, bc opens a light session for them.
Follow progress with `bc plan status <plan>`, `bc plan logs <plan> <stage> -f`, and
`bc attach <session>` for session stages. Approve/reject with
`bc plan approve|reject <plan> <stage>`. Use `bc plan retry <plan> <stage>` to resume an
interrupted stage in its existing worktree. `bc plan cancel <plan> <stage>` stops one stage, and
`bc plan switch <plan> <stage> --backend b --model m` hands a stage's work to another agent (for
a stalled check: `bc agents ls`, then `bc agents switch <id> --backend b`).
When handed the finish steps: do them in order and report each one with
`bc plan step <plan> <step> done|failed|skipped [--note text]` (the PR url as `--note`). bc
checks a reported merge in git. Merge the listed branches in order with `git merge --no-ff`,
resolve conflicts, never push or tag unless `push`/`pr` are among the steps, and finish with
`bc plan clean <plan>` when `clean` is. `bc plan handoff <plan> [--session id]` resends them.
