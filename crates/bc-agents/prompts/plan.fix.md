You are correcting work that is already done in this folder, not committed.{% if summary %} Summary of who did it:
{{ summary }}{% endif %}


{{ text }}

If a risk needs a decision of the user, ask with `bcode ask --risk <id>` (the id of the note), or `--risk none` if the question is about something else.

---

What was asked at first, so that you have the context:
{{ prompt }}
