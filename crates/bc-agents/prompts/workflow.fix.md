Independent checks ({{ checks }}) found blocking problems. First check each RISK against the code. If it is real, correct
it. If it misreads the code or the request, change nothing for it and run `bcode note dismiss <id> --body "<why, with
path:line>"`: the user sees it. If a test fails, correct the code, or the test if the test is what is wrong, and say which:

{{ findings }}

If a risk needs a decision of the user, ask with `bcode ask --risk <id>` (the id of the note), or `--risk none` if the question is about something else.
