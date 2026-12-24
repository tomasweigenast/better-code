# Memory

The memory keeps decisions, conventions, gotchas and facts about each project, so
that the next session or agent starts with them. It is off until you turn it on.

```sh
bcode memory enable                  # for all projects
bcode memory add --type decision --title "Amounts are int64 cents" --topic billing/amounts < why.txt
bcode memory search "how are amounts stored"
bcode memory pending                 # what agents proposed
bcode memory approve --all           # or: bcode memory approve p12 p13; bcode memory reject p14
bcode memory approve p12 --replace m7 # it takes the place of m7
bcode memory ls                      # --stale and --unused list the doubtful ones
bcode memory confirm m12             # it is still true, although its files changed
bcode memory get m12 --history       # what it said before
bcode memory disable                 # stop; what is saved stays
```

## Types

`decision` (what was chosen, and why), `convention` (how things are done here),
`gotcha` (what goes wrong if you do not know it), `fact` (true and hard to find).

`--topic` is a stable key such as `db/engine`. Another memory with the same topic
replaces it, and the old text stays in its history.

## Keywords

`--keywords "money price dinero precio"` adds words that somebody would search a memory with and that its
text does not have: synonyms, and the same terms in the other language. Agents propose memories with them.
Only the search reads them: they are not in what an agent is told. You see and change them in the app, or with
`bcode memory edit m12 --keywords "..."`.

`bcode memory keywords` lists the memories that have none. `bcode memory keywords --fill` asks the memory model
to write them. It says how many there are and asks before it spends, then shows the words and asks before it
saves. `--yes` skips both questions.

## Who saves

Only you save memories. Agents propose them. Proposals wait in the Inbox, in the
project's Memory view, and in `bcode memory pending`.

Agents propose in two ways:

- While it works, Claude can propose a memory.
- When a task, a plan stage, a session or an agent ends, a small agent reads what was
  asked, said and done, and proposes what is worth keeping. Turn that off with
  `bcode memory enable --no-extract`, or `bcode config general set memory-extract off`.

`bcode memory scan --focus auth` sends an agent to read the project and propose memories. A scan proposes at most 15 memories. An extraction proposes at most 5.

### Proposals about something that is saved

A proposal is compared with what is saved, by the words of both, and up to 3 memories about the same are shown
with it. No model is asked. In the Inbox it is next to the closest one, with three ways out:

- **Replace**: it takes the place of the saved one, which is not searched or given to anybody any more. What it said
  is in the history of the new one.
- **Save**: both stay.
- **Discard**: only the saved one stays.

If both have the same topic, there is no **Save**: it would change the saved one anyway. **Save the other 4** saves the
proposals that are like nothing saved. `bcode memory pending` names the memories, `bcode memory approve p12 --replace m7`
replaces one, and `bcode memory approve --all` saves everything, also those.

## Can it still be trusted

**Files changed.** When you save a memory or change its text, better-code notes how the files that it names are: up to
10, of 1 MB or less, only inside the folders of the project. If one of them changes or is removed later, the memory is
marked in its view, and whoever gets it is told `(its files changed since: check it)`. It is not hidden, and it does not
lose its place. **Still true**, or `bcode memory confirm m12`, takes the mark away until they change again. Any change
in the file counts, also one that has nothing to do with the memory. The files are compared as they are in the folders
of the project, not in the worktree of a plan.

The files of memories that were saved before this existed are noted when better-code is updated. Nobody checked
that those were true at that moment.

**Never used.** better-code counts when a memory is given to a session or an agent, at the start or in a search of
theirs. One that is 30 days old or more and was given to nobody is listed in **Never used** and by
`bcode memory ls --unused`. The count began with the version that brought it, and keeps one year. What you search or open
yourself does not count.

## Who gets them

New sessions, agents and plan stages start with the pinned memories and with the ones
that look relevant to their work. They arrive as notes, and each note says it can be out of date.

A session gets the ones of each task together with the task, also when it takes the next one of the queue
after `/clear`. It is not told the same memory twice in a conversation.

If the model search is on, the model is asked about a task as soon as a session takes it, while the session gets
free. The task waits at most 5 seconds more for the answer. Without it, the task starts with what the words found.

`bcode memory pin m12` gives a memory to everything that starts. `bcode memory unpin m12`
gives it back to the relevant ones only.

## Search

Search looks for words in Spanish and English, with or without accents.

A request of more than one sentence is also searched sentence by sentence. A memory that clearly matches one
of them goes first, and the search of the whole request completes the list, up to 8 at the start of some work.

If the words find fewer than 3 memories, a small model is asked to choose among the
project's memories. In a request of more than one sentence it is asked unless the clear ones fill the list, and what
it chooses goes after them, in place of the rest. With a small project, it reads all of them. With a bigger one, it
reads a list and a set of candidates. The model's answer is limited to 50 candidates.
A model that answers nothing relevant means that only the clear ones, if any, are returned. If the model fails or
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
Timeouts: 30 seconds for `bcode memory search`, 12 seconds when an agent starts, 5 seconds for a task of a
session, and 10 minutes for an extraction.
