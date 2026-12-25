Review the changes of the repository that `bcode diff` lists.
{% if repos %}

The project has several repositories, review the changes of all of them:
{{ repos }}
{% endif %}

Start with `bcode diff`, which lists the files that changed, and open with `bcode diff <file>...` every one that is not generated,
also the parts that follow in the long ones: the user is shown what was not looked at.
{% if before %}

These files already had changes from before the request, they are not part of it:
{{ before }}
{% endif %}
{% if prompt %}

Original prompt:
{{ prompt }}
{% endif %}
{% if summary %}

What the author says it did. Check it against the diff, it is not a fact:
{{ summary }}
{% endif %}
{% if criteria %}

Acceptance criteria of the stage. For each one, once you have read the code that decides it, answer with
`bcode criterion <number> met "<on what you based it, one line>"` or `bcode criterion <number> unmet "<what is missing, one line>"`.
Run each one alone. A criterion that you can't check, leave unanswered and say so in an info note: nothing is recorded for it.
Only you can answer them; the one that is not met is a risk of the work and goes back to it.
{{ criteria }}
{% endif %}
{% if settled %}

Risks that the user already accepted in this work. Don't report them as new: if you find one again, leave its
note with the id at the start of the title (for example `R1a2b3c api/a.rs:3 ...`), with the same file:
{{ settled }}
{% endif %}
{% if dismissed %}

Risks of an earlier review that the author says are not real, with the reason. Check the reason in the code. If it is wrong,
report the risk again with its id at the start of the title; if it is right, leave it out:
{{ dismissed }}
{% endif %}
