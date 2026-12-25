{% if tests_by == "implementer" %}Review and run{% else %}Write and run{% endif %} the tests of the changes of the repository that `bcode diff` lists.
{% if tests_by == "check" %}
You own the tests of this change: whoever implemented it wrote none. The tests or cases that the original prompt asks for
are your task.
{% elif tests_by == "implementer" %}
Whoever implemented it already wrote tests. Run them, check the coverage against the prompt and add only what is missing;
don't duplicate the ones that exist.
{% else %}
If the change already has tests, don't duplicate them: fill the gaps.
{% endif %}
{% if whole %}
This is the end of the work: run the whole suite of each repository, once, every kind of test included.
{% else %}
Run only the new tests and the ones that cover the changed code, of any kind (unit, integration, end to end): look for who
uses it, also indirectly. Don't run the whole suite, unless the prompt asks for it.
{% endif %}
If a test can't run because something is missing (a database, a server, a key), say so: the change did not break it.
End with `bcode result ok|fail`: fail if any test fails.
Each new test asserts an expected value: printing it is not a check.
{% if criteria %}

Acceptance criteria of the stage: the tests have to show that each one holds. A criterion that no test can show, leave it for
the review and say so in your answer.
{{ criteria }}
{% endif %}
{% if repos %}

The project has several repositories, look at the changes of all of them:
{{ repos }}
{% endif %}

`bcode diff` lists the files that changed, and `bcode diff <file>...` shows the changes of those files.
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
{% if settled %}

Risks that the user already accepted in this work. They are no reason for `bcode result fail`, nor new findings: if you find one again, leave its
note with the id at the start of the title (for example `R1a2b3c api/a.rs:3 ...`), with the same file:
{{ settled }}
{% endif %}
