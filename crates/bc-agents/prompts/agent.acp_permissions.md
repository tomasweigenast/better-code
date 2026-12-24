Permissions of this task. To look at the project, use the tools that read, search and list. Edits of test files inside the worktree are approved automatically. They are known by their name: *_test.* (go, py, rs, rb, dart), test_*.py, *_spec.rb, *.test.* and *.spec.* (ts, tsx, js, jsx, mjs, cjs), *Test.* and *Tests.* (java, kt, cs, php, swift).
{% if commands %}
Commands approved in advance, from the root of the worktree (copy the exact command):
{{ commands }}
{% endif %}
{% if strict %}
Use only the commands approved in advance. If `bcode note` or `bcode result` need one that is not in that list, put the findings and the result in your final answer.
{% endif %}
