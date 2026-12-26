# Memory

The memory keeps decisions, conventions, gotchas and facts about each project, so that the next session or agent
starts with them. It is off until you turn it on.

```sh
bcode memory enable                  # for all projects
bcode memory add --type decision --title "Amounts are int64 cents" --topic billing/amounts < why.txt
bcode memory search "how are amounts stored"
bcode memory pending                 # what agents proposed
bcode memory approve --all           # or: bcode memory approve p12 p13; bcode memory reject p14
bcode memory disable                 # stop; what is saved stays
```

To see the memories of a project in the app, click **Memory** under it in the sidebar. It is there while the memory is on
or has something saved. Cmd+Shift+M opens the one of the current project.

All the commands are in [Command line](cli.md#memory).

## What a memory has

- **Type**: `decision` (what was chosen, and why), `convention` (how things are done here), `gotcha` (what goes wrong
  if you do not know it) or `fact` (true and hard to find).
- **Topic**, optional: a stable key such as `db/engine`. Another memory with the same topic replaces it, and the old
  text stays in its history (`bcode memory get m12 --history`).
- **Keywords**, optional: words that somebody would search it with and that its text does not have, such as synonyms
  or the same terms in another language. `bcode memory keywords --fill` asks a model to write the missing ones.

## Who saves

Only you save memories. Agents propose them, while they work or when some work ends, and the proposals wait in the
**Inbox**. To propose only while they work, use `bcode config general set memory-extract off`.

When a session, a stage or an agent ends, a small model reads what was done and proposes 3 memories at most. It is told
what is saved, what you rejected and what the `CLAUDE.md` and `AGENTS.md` of the project say, so that it does not repeat
them. The work of the review and tests agents is not read on its own: what they find is about the change at hand.

`bcode memory scan --focus auth` sends an agent to read the project and propose up to 15 memories.

If a proposal is like something saved, both are shown together:

- **Replace**: it takes the place of the saved one, which stays in its history. If their topics differ, a warning says
  so: they may only share words.
- **Save**: both stay. It is not offered if they have the same topic.
- **Discard**: only the saved one stays.

`bcode memory approve --all` saves every proposal, also the ones that are like something saved.

## Who gets them

Sessions, agents and plan stages start with the pinned memories and the ones that look relevant to their work. A
session also gets the relevant ones with each task. `bcode memory pin m12` gives a memory to everything that starts.

The search looks for words, in Spanish and English. If it finds little, it asks a small model, `haiku` by default,
which costs a fraction of a cent. Use `--text` to search without it once, or turn it off with
`bcode config general set memory-model-search off`.

If the memory is slow or fails, the work goes on without it. `bcode memory log` says what happened.

## Old memories

- **Files changed**: a file that the memory names changed since it was saved. The memory is still given, with a
  warning. If it is still true, click **Still true** or run `bcode memory confirm m12`. `bcode memory ls --stale` lists
  them.
- **Never used**: it is 30 days old or more, and no session or agent was given it. `bcode memory ls --unused` lists
  them.

## Secrets

Before anything is saved, searched or sent to a model, better-code removes what looks like a secret: tokens, keys and
passwords. It works by the shape of the text, so do not write secrets into a memory.
