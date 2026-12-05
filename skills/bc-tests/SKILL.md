---
name: bc-tests
description: Use to have a separate agent write and run tests for code you just wrote. Runs `bc delegate tests`.
---

# Tests by a separate agent

```sh
bc delegate tests --brief "Goal: tests for <feature>. Files: <paths>. Behavior to cover: <cases, edge cases>. Run with: <test command>. Do not change production code."
```

The agent adds tests following the repo's conventions, runs them, and reports:
tests added, the command it ran with a summary of the result, and any bugs it
found (`RISK`/`NIT`/`INFO`).

Afterwards: if tests fail because of a real bug, fix the code (not the test) and
rerun. Report the final test result to the user faithfully, including failures.
