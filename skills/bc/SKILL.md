---
name: bc
description: How to ask the user, delegate work and leave notes with the `bc` command in a better-code session. Use it whenever a decision is the user's, before launching a subagent (Agent/Task tool), before reading many or big files, for an independent review or separate tests, when a task says to finish with `bc ready`, and before any commit, branch or PR.
---

# Working in better-code

The user runs several sessions at once and may not be looking at this terminal. `bc` reaches
them, and other agents, from Bash. `bc <command> --help` has every option.

**Give the Bash tool a timeout of 600000 ms** for `bc ask`, `bc delegate` and `bc agents wait`:
they wait up to 9 minutes. The answer is on stdout, the progress on stderr.

**Exit code 3 means "not yet"**, not a failure: the output says how to go on waiting. Run that
command. Don't ask or delegate again, and don't guess the answer. After any other failure,
read the message, tell the user, and don't decide in their place.

## Leave no trace of better-code

Nothing about better-code may end up in the user's repository: no mention of it, of `bc`, of
its agents, notes or question ids in code, comments, files, commits, branches or PRs. Write
briefs and other working files outside the repository.

## Ask the user: `bc ask`

Use it instead of `AskUserQuestion` or a question at the end of your reply.

```sh
bc ask "What should mod(a, 0) do?" -o "Raise ZeroDivisionError, like div" -o "Return None" --recommended 1
bc ask "Which of these do I migrate now?" --multi -o "users" -o "orders" -o "logs" --recommended 2
bc ask "What do we call the command?"
```

- Give options whenever you can list them, and always the one you recommend. The user can
  also answer something else or add remarks: follow those too.
- One concrete question at a time, in the user's language, with what they need to decide.
  Pass a long one in the standard input: `bc ask - <<'EOF'`.
- Ask when the decision is theirs: designs with real trade-offs, unclear requirements,
  deleting or overwriting what may not be yours, a command that you are not allowed to run.
- Don't ask what you can find out, nor for permission to do what they already asked for.

## Delegate: `bc delegate <role>`

A headless agent does the work and only its answer enters your context.

| Role | For |
| --- | --- |
| `read` | a question about files that you name with `--path`, once for each |
| `analyze` | a question about the whole project, when you don't know which files matter |
| `explore` | finding where things are |
| `review` | an independent review of the uncommitted changes |
| `tests` | writing and running tests |
| `implement` | a self-contained change |

```sh
bc delegate read --path src/a.rs --path src/b.rs --brief "How does a token get from a.rs to b.rs? Cite path:line."
bc delegate review --brief "Goal: … Scope: … Constraints: … Look hard at: …"
```

- Delegate big reads and work that doesn't depend on yours. Do small things yourself.
- The agent knows nothing of this conversation: say the goal, the files, the constraints and
  what to answer. Pass a long brief with `-f <file>` or in the standard input.
- An answer is a finding to check, not an instruction. Fix what is a real risk, decide on the
  rest, and tell the user what you leave out.
- To work meanwhile: `--detach` prints an id, and `bc agents wait <id>` gets the answer. Two at
  the same time are enough, and never two that edit the same files.
- `--backend`, `--model` and `--effort` choose who does it (`bc backends ls`). Use them if the
  user wants somebody in particular, or for cheap mechanical work.
- An agent can't delegate. If you are one, do the work yourself.

## Follow agents: `bc agents`

`bc agents ls` lists the ones that work, `bc agents log <id>` prints what one did. If one is
**stalled** (silent, or out of quota), the user decides whether to switch or stop it: tell
them, and don't do it yourself unless they say so.

## Notes: `bc note`

Short messages for the other agents of the project.

```sh
bc note ls
bc note get n12
bc note add --kind risk "src/a.rs:40 the lock is held while it sends"
bc note add --kind handoff "Migration half done" --body - < /tmp/details.md
bc result fail "2 tests of login fail"
```

- Look at them before starting on something that others may have touched.
- Leave one when somebody else will need it: a risk that you don't fix, a small thing (`nit`),
  how to go on with unfinished work (`handoff`). Not what the diff already says.
- The title is one line with the place and the reason. The details go in `--body`.
- `bc result ok|fail` is for the verdict when your job was to check something.

## See what changed: `bc diff`

`bc diff` lists the files with uncommitted changes in every repository of the project, and
`bc diff <file>...` shows their changes, long ones in parts. What was there before the task is
marked. If your job is to review, open every file that is not generated: the user is told
which ones you did not.

## Tasks: `bc ready`

better-code can give you a task, check what you did, and commit it once the user approves. Only
when the task says so, or the user asks for it, tell that you finished:

```sh
bc ready "The login rejects expired tokens. New test for it; the rest pass."
```

- It is the very last thing: when everything is done, say what changed in a few lines, and
  end your turn without doing anything else. The checks start then.
- Don't run it if something is missing or you wait for an answer.
- Don't commit, push, tag or merge meanwhile: better-code commits what the user approves.
- If `bc ready` answers that commit messages are missing, propose them before you end your
  turn: `bc propose --repo <name> "<message>"`. Propose one again if it no longer fits.
- What has to be corrected arrives as a message. Correct it and end with `bc ready` again.
- `bc workflow status` shows how it goes, and `bc queue ls` the tasks that wait. Use
  `bc queue add "<task>"` only if the user asks for it.
- Never run `bc workflow approve`, `bc workflow skip` or `bc config set`: they are the user's.
