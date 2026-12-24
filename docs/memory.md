# Memory

The memory keeps decisions, conventions, gotchas and facts about each project, so
that the next session or agent starts with them. It is off until you turn it on.

```sh
bcode memory enable                  # for all projects
bcode memory add --type decision --title "Amounts are int64 cents" --topic billing/amounts < why.txt
bcode memory search "how are amounts stored"
bcode memory pending                 # what agents proposed
bcode memory approve --all           # or: bcode memory approve m12 m13; bcode memory reject m14
bcode memory ls
bcode memory get m12 --history       # what it said before
bcode memory disable                 # stop; what is saved stays
```

## Types

`decision` (what was chosen, and why), `convention` (how things are done here),
`gotcha` (what goes wrong if you do not know it), `fact` (true and hard to find).

`--topic` is a stable key such as `db/engine`. Another memory with the same topic
replaces it, and the old text stays in its history.

## Who saves

Only you save memories. Agents propose them. Proposals wait in the Inbox, in the
project's Memory view, and in `bcode memory pending`.

Agents propose in two ways:

- While it works, Claude can propose a memory.
- When a task, a plan stage, a session or an agent ends, a small agent reads what was
  asked, said and done, and proposes what is worth keeping. Turn that off with
  `bcode memory enable --no-extract`, or `bcode config general set memory-extract off`.

`bcode memory scan --focus auth` sends an agent to read the project and propose memories. A scan proposes at most 15 memories. An extraction proposes at most 5.

## Who gets them

New sessions, agents and plan stages start with the pinned memories and with the ones
that look relevant to their work. They arrive as notes, and each note says it can be out of date.

A session gets the ones of each task together with the task, also when it takes the next one of the queue
after `/clear`. It is not told the same memory twice in a conversation.

`bcode memory pin m12` gives a memory to everything that starts. `bcode memory unpin m12`
gives it back to the relevant ones only.

## Search

Search looks for words in Spanish and English, with or without accents.

If the words find fewer than 3 memories, a small model is asked to choose among the
project's memories. With a small project, it reads all of them. With a bigger one, it
reads a list and a set of candidates. The model's answer is limited to 50 candidates.
A model that answers nothing relevant means nothing is returned. If the model fails or
is slow, the words decide.

- `bcode memory search "text" --text` never asks a model.
- `bcode config general set memory-model-search off` turns the model off for all searches.
- Searches with a model cost a fraction of a cent. See [costs](costs.md).

## Secrets

Before anything is saved, searched or sent to a model, better-code removes secrets: tokens, keys,
passwords and passwords inside URLs. The same happens to what better-code keeps of agents, such as
what they were asked, their transcripts and their answers.

The agent itself gets what you wrote. Removal works by the shape of the text, so do not
write secrets into a memory on purpose. The `plan.yml` of a plan is saved as you wrote it.

## Where it lives

In the same database as everything else in `~/.bc`. Nothing else runs, and nothing is
downloaded. A memory belongs to a project and can be about one of its folders.

## When it fails

If the memory is slow or fails, the work goes on without it. `bcode memory log` says what happened.
Timeouts: 30 seconds for `bcode memory search`, 12 seconds when a session or agent starts, and
10 minutes for an extraction.
