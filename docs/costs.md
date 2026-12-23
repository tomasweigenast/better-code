# Costs

`bc usage` and the Usage window show what the work cost, by day, project, plan,
stage, task, session, agent, role or model:

```sh
bc usage                          # by day
bc usage --by plan --since 7d     # by plan, last 7 days
bc usage --by session --json
```

## These are estimates

The dollar amounts are an estimate made by Claude Code. They are not your bill.
Check your account for the real charges.

A session tells bc its numbers through OpenTelemetry. The listener only accepts
connections from `127.0.0.1`. If you already have OpenTelemetry configured, bc leaves it
alone and reads the cost from the status line instead.

Agents report what they used when they end.

## No data is not zero

If a backend does not report its usage, the row says `no data`, and it is left out of the
sums. A missing number never shows as `0`.

## Turn it off

```sh
bc config general set telemetry off
```

With it off, sessions do not report their numbers, and `bc usage` shows `no data`.

## Other costs

- Each memory search with a model costs a fraction of a cent (the `haiku` model by default).
- A memory scan or an extraction runs an agent, and its usage appears in `bc usage` by role.
- Every session, agent and plan stage uses your Claude Code account, at the rates of that account.
