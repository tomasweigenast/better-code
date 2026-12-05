---
name: bc-review
description: Use to get an independent code review of your uncommitted changes before committing or declaring a task done. Runs `bc delegate review`.
---

# Independent code review

Before saying a piece of work is done, get a review from a different agent:

```sh
bc delegate review --brief "Goal: <what the change must do>. Scope: <files/areas>. Constraints: <rules>. Focus on: <risks you worry about>."
```

The reviewer reads `git diff` itself and answers with findings, one per line:
- `RISK` — blocking: bug, data loss, security, broken contract. Fix before continuing.
- `NIT` — minor. Fix if cheap, otherwise mention.
- `INFO` — observation or missing context.
- `SIN HALLAZGOS` — nothing found.

After the review: fix every RISK, rerun the tests, and summarize the findings and
your decisions for the user. Do not review your own work in place of this step.
