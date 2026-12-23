## {{ name }} ({{ root }})
{% if files %}

Files:
{{ files }}
{% endif %}
{% if log %}

Last commits, to follow their language and style:
{{ log }}
{% endif %}
{% if diff %}

Changes:
{{ diff }}
{% endif %}
