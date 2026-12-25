{{ prompt }}

Work only in {% if "\n" in folders %}these folders{% else %}this folder{% endif %}:
{{ folders }}
{% if others %}

These others are of the same project and are read-only, don't change them:
{{ others }}
{% endif %}
{% if tests_by == "check" %}

Tests: an independent tests agent writes them, and runs when you finish. Don't write or change tests: if the request lists
tests or cases to cover, they are for that agent. Make sure that it compiles; don't run the suite. If your
change breaks an existing test on purpose, say so in your summary.
{% elif tests_by == "implementer" %}

Tests: write the tests of your change. Afterwards a tests agent checks the coverage and adds only what is missing.
{% endif %}
{% if tests_by != "check" %}

Run only the tests that cover the code that you changed, whatever their kind (unit, integration, end to end), found by who uses
that code. Don't run the whole suite, unless the request asks for it.
{% endif %}

{% if criteria %}

Acceptance criteria: when you finish, each one has to be true of the change, as a user would see it. A review checks them one
by one, and the tests check them too. Make each one true; don't just say that it is.
{{ criteria }}
{% endif %}

If something important is not clear, ask with `bcode ask` instead of assuming it. The code, the comments and the file names
talk only about the change: don't mention better-code, bcode, plans, stages or agents. If whoever goes on after you needs to
know something that the code doesn't show, leave a note with `bcode note add --kind handoff "<title>"`. Write to the user in
the language of the request.
