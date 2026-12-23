## {{ name }} ({{ root }})
{% if files %}

Archivos:
{{ files }}
{% endif %}
{% if log %}

Últimos commits, para seguir su idioma y su estilo:
{{ log }}
{% endif %}
{% if diff %}

Cambios:
{{ diff }}
{% endif %}
