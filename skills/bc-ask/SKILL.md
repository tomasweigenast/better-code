---
name: bc-ask
description: Use whenever you need the user to decide, clarify or approve something while running under better-code (bc sessions, plan stages, delegated agents). Ask with `bc ask "<question>"` instead of AskUserQuestion or a question at the end of your reply; it reaches the user on the dashboard and Telegram and prints their answer.
---

# Asking the user through better-code

Under better-code nobody may be watching your terminal: the user follows you from the
dashboard or Telegram. A question in your reply text or through `AskUserQuestion` may
never be seen (bc blocks `AskUserQuestion` in its sessions). Ask with the CLI instead:

```sh
bc ask "¿Mergeo calc.py quedándome con las dos funciones, o mul reemplaza a sub?"
```

- Run it with the Bash tool and a **600000 ms timeout**. It blocks until the user answers,
  then prints the answer on stdout. Continue your task with it.
- If it exits with **code 3**, there is no answer yet (it waits up to 9 minutes). Its output
  has the question id: keep waiting with `bc ask --wait <id>`. Do not ask again, and do not
  guess the answer.
- Any other non-zero exit (e.g. the daemon is down): say so in your reply and stop at that
  decision rather than guessing.

## Three kinds of question
- **Free text**, when the answer can't be listed: `bc ask "¿Qué nombre le pongo al comando?"`
- **One of several** (`--single`): list the options with `-o`, one per flag, and always mark the one you
  recommend with `--recommended` (its 1-based number or its text):
  ```sh
  bc ask "¿Qué hace mod con b == 0?" --single \
    -o "Lanzar ZeroDivisionError, como div" -o "Devolver None" --recommended 1
  ```
- **Several at once** (`--multi`): same flags, the user may pick more than one.

The user can always answer something else instead ("other") and add notes to any option; the
answer you get spells it out, e.g. `Respuesta: Lanzar ZeroDivisionError, como div (la recomendada)`
plus `Nota sobre ...` lines. Follow the notes too.

## When to ask
- A decision only the user can make: two valid designs, unclear requirements, merging
  changes that conflict in intent, deleting or overwriting something not obviously yours.
- A command you need but cannot run (a permission prompt nobody will see): ask the user to
  run it or to allow it, quoting the exact command.

Do not ask about things you can find out yourself (read the code, run the tests), and do not
ask for confirmation of routine steps the task already asked for.

## How to ask
One concrete question per call, answerable in a line. Give the options and your
recommendation, e.g. `bc ask "El test de div falla con 0: ¿lanzo ZeroDivisionError (recomendado) o devuelvo None?"`.
Write it in the user's language.
