# Costs

`bcode usage` and the Usage window show what the work cost, by day, project, plan,
stage, task, session, agent, role, model or version of better-code:

```sh
bcode usage                          # by day
bcode usage --by plan --since 7d     # by plan, last 7 days
bcode usage --by session --json
bcode usage --by version             # compare versions of better-code
```

## How the checks went

By role and by version, `bcode usage` and the Usage window also show the checks of the workflow: how many
ran, how many failed, how many rounds of corrections each task needed, how many changed files a review did not
open, and how many commands were denied. They come from the activity log, so they go back as far as `log-days`.

Work from before better-code recorded its version has none, and it shows in a row of its own.

## These are estimates

The dollar amounts are an estimate made by Claude Code. They are not your bill.
Check your account for the real charges.

A session tells better-code its numbers through OpenTelemetry. The listener only accepts
connections from `127.0.0.1`. If you already have OpenTelemetry configured, better-code leaves it
alone and reads the cost from the status line instead.

Agents report what they used when they end.

## No data is not zero

If a backend does not report its usage, the row says `no data`, and it is left out of the
sums. A missing number never shows as `0`.

## What agents start with

Agents that only read, such as a review, start without your MCP servers, your skills and the tools that they don't
use. That is less than half of the text that they would read in every turn. They also write to the prompt cache for
5 minutes instead of an hour, which costs less. Agents that edit keep your MCP servers and skills.
See [Architecture](architecture.md#where-things-are).

`bcode usage --by version` compares the checks before and after an update.

## Turn it off

```sh
bcode config general set telemetry off
```

With it off, sessions do not report their numbers, and `bcode usage` shows `no data`.

## Other costs

- Each memory search with a model costs a fraction of a cent (the `haiku` model by default). There is one when an
  agent starts and when a session takes a task, if the request has several sentences or its words find little.
- `bcode memory keywords --fill` asks the same model once for every 25 memories, after you say yes.
- A memory scan or an extraction runs an agent, and its usage appears in `bcode usage` by role.
- Every session, agent and plan stage uses your Claude Code account, at the rates of that account.
