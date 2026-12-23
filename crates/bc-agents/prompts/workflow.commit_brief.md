Write the commit message for the changes of each of these repositories. One for each repository: propose each one with
`bcode propose --repo <name> "<message>"`.

{{ repos }}

Long changes are cut. This is nearly always enough; if you need more to understand what changed, look at it with
`bcode diff <file>`.
{% if prompt %}

What was asked, to understand the reason (don't quote it):
{{ prompt }}
{% endif %}
{% if summary %}

What was done:
{{ summary }}
{% endif %}
