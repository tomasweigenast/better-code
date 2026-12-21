---
name: bc-memory
description: Use when you learn something that later work in this project needs (a decision and its reason, a convention, a gotcha, a verified fact), or when a task may have been decided before. Under better-code, search the project's memory with `bc memory search` and suggest durable findings with `bc memory propose`. Not for notes between stages of one plan (that is `bc note`).
---

# Project memory (bc memory)

The project keeps memories across agents and sessions: decisions and their reasons,
conventions, gotchas and verified facts. You read them with the CLI and suggest new
ones for approval. Nothing you propose is saved until someone approves it.

## Look before you decide

```sh
bc memory search "<what you are about to decide or touch>"
```

- It prints `id, type, title, author · stage · date`. Read one in full with `bc memory get <id>`.
- Memories are notes from earlier runs. They may be outdated or wrong: check them against
  the code. If one conflicts with the brief, the brief wins, and say so.
- Search in the language of the question; the search also matches paraphrases.

## Suggest what is worth keeping

Pipe the content on stdin:

```sh
bc memory propose --type decision --title "Montos en centavos int64" --topic billing/montos
```

then the body, for example: `Los montos se guardan en centavos (int64): los floats acumulan error al sumar ítems.`

- `--type`: `decision` (what was chosen and why), `convention` (how this repo does it),
  `gotcha` (a trap that cost time), `fact` (verified behavior of the code or a tool).
- `--title`: one line, specific enough to find later. Put the reason in the content.
- `--topic`: a stable key (`area/subject`). Proposing again with the same topic updates the
  saved memory instead of duplicating it.
- Content: 1 to 8 lines. Never secrets, tokens or passwords (bc removes obvious ones, but do
  not rely on that). Never temporary state ("the test passed", paths in /tmp).
- Skip what is obvious from the code, and what only matters for this one run.

Proposals show up for the user in the project's Memory section. If bc answers "ya existe",
the memory is already known: do not propose it again with other words.

## Other commands

- `bc memory ls`: the most recent memories; pinned ones are marked.
- `bc memory context "<text>"`: what would be injected into an agent for that text.
- `bc memory pending`: proposals waiting for approval. Approve or reject only when asked.

If bc does not answer (the daemon is down, or your sandbox blocks its socket),
`bc memory search` reads a read-only copy of the project's memories. Proposals cannot be
saved then: put the finding in your answer instead.
