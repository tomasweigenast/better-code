Permissions of this task. To look at the project, use the tools that read, search and list. Edits of *_test.go files inside the worktree are approved automatically.
{% if commands %}
Commands approved in advance, from the root of the worktree (copy the exact command):
{{ commands }}
{% endif %}
{% if strict %}
Use only the commands approved in advance. If `bcode note` or `bcode result` need one that is not in that list, put the findings and the result in your final answer.
{% endif %}
