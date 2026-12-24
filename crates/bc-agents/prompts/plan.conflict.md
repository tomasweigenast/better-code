Changes that were made in parallel are being put together. Bringing in "{{ title }}" gave conflicts in:

{{ files }}

Resolve them by editing those files: remove the <<<<<<< ======= >>>>>>> markers and combine both sides, keeping the intent
of each one. Don't assume anything: if it is not clear how to combine something (for example, both sides change the same
logic in incompatible ways), ask the user with `bcode ask` and go on with their answer.
A file without markers (binary, or deleted on one side) is resolved by keeping one side and adding it:
`git checkout --ours|--theirs <file>` and `git add <file>`, or `git rm <file>`.
Don't commit or abort the merge: when you finish, it is checked that no conflicts are left, and it is committed.
{% if left %}

The previous attempt left these unresolved:
{{ left }}
{% endif %}
{% if instructions %}

Instructions of the user:
{{ instructions }}
{% endif %}
{% if prompt %}

For context, what will be done next in this folder is:
{{ prompt }}
{% endif %}
