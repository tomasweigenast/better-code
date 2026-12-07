---
name: bc-plan
description: Use when the user asks to plan a milestone/stage and split it into sub-stages (to run in parallel, to save context, or to assign models). Writes a better-code plan (.plan/<name>/plan.yml + one self-contained prompt per sub-stage) that `bc plan` executes in per-stage git worktrees, with per-stage model/backend, review/tests and a final merge.
---

# Planning multi-stage work for `bc plan`

When the user asks you to plan a stage and split it into sub-stages, produce a plan
that better-code can run. Do **not** implement anything, commit, or start subagents.

## 1. Audit first
Read the relevant code/docs (bounded reads; see `bc-read`). Classify the scope as
already done / built but not wired / missing. Record open decisions with a provisional
answer so nothing blocks; the final gate confirms them with the user.

## 2. Write `.plan/<name>/`
- `README.md`: the audit, the split, decisions, risks.
- One prompt per sub-stage, e.g. `M9.1-api-base.md`. Each prompt is **self-contained**: the
  executing agent starts with no context. Include goal, files/packages it owns, files it must
  not touch, acceptance criteria, how to test, and the repo rules (format, lint, tests). The
  stage runs in its own worktree and branch; it must not merge, push or tag.
- `plan.yml`:

```yaml
name: m9                        # letters, digits, . _ -  (branches: bc/<name>/<stage>)
base: origin/main               # optional git ref; default HEAD
max_parallel: 3                 # stages running at once
defaults:
  executor: session             # session = interactive claude (attachable) | headless = backend run
  backend: claude               # headless only: claude | opencode | cmd | ... (bc backends ls)
  model: sonnet
  effort: medium
  checks: [review, tests]       # run after each stage; [] = none
  on_done: auto                 # auto: continue when checks pass | ask: wait for the user's OK
  max_rounds: 2                 # fix rounds when a check finds RISK / failing tests
  permission_mode: acceptEdits  # session stages only (claude --permission-mode)
conflict_agent: {backend: claude, model: sonnet}   # optional: resolves conflicts merging a stage's deps
check_agents:                   # who runs the checks
  review: {backend: claude, model: sonnet, effort: high}
  tests:  {backend: claude, model: sonnet}
stages:
  - id: M9.1
    title: API base
    prompt_file: M9.1-api-base.md
    model: opus
    commit:                     # bc commits this after approval (see below)
      message: "feat(api): base router and health endpoint"
      files: [internal/api/, cmd/server/main.go]
  - id: M9.2
    prompt_file: M9.2-copy.md
    depends_on: [M9.1]
    commit: {message: "feat(copy): landing copy"}   # no files: bc adds every change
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
```

### Commits
Propose a `commit` for every task stage whenever you can: a Conventional Commits `message`
(no AI attribution) and, when you know them, the `files` the stage creates or edits (paths
relative to the repo; a directory covers everything under it). After the stage is approved,
bc makes that commit itself. If changes remain outside `files`, or a stage has no `commit`,
bc asks the stage's agent to commit them. Checkpoints need no `commit`.

## 3. Choosing the split
- **Waves without shared files**: stages in the same wave must not edit the same files, or
  their branches will conflict when a later stage merges them. Put shared scaffolding in an
  earlier stage. If they still conflict, bc hands the conflict to a resolver agent, which asks
  the user (`bc plan answer <plan> <stage> <text>`) whenever the right merge is unclear.
- **Size**: a stage should fit comfortably in one context window (S/M). Split L stages.
- **Model by risk**: `opus` for foundations, cross-cutting design and the final gate;
  `sonnet` + `medium` for bounded implementation; `headless` + a cheap backend
  (`opencode`, `cmd`) for mechanical work (ports, test tables, renames, docs).
- **Checks placement**: per-stage `checks` for risky stages; `checks: []` plus a
  `checkpoint` after a wave when stages are small and independent (one review of the
  integrated result is cheaper than N reviews).
- **Gate**: end with a stage (or checkpoint) that verifies the whole milestone and confirms
  the provisional decisions with the user (`on_done: ask`).

## 4. Validate and hand off
Run `bc plan validate .plan/<name>/plan.yml` and show the user its table (waves, agents,
checks, merge order). Fix any error it reports.

Only when the user asks to run it:
```sh
bc plan submit .plan/<name>/plan.yml --start
```
The current session (`$BC_SESSION_ID`) receives the merge request when every stage is done.
Follow progress with `bc plan status <plan>`, `bc plan logs <plan> <stage> -f`, and
`bc attach <session>` for session stages. Approve/reject with
`bc plan approve|reject <plan> <stage>`, retry with `bc plan retry <plan> <stage>`.
When asked to merge: merge the listed branches in order with `git merge --no-ff`, resolve
conflicts, run tests and build, never push/tag, then `bc plan clean <plan>`.
