Escribí el mensaje de commit para los cambios sin commitear de cada uno de estos repositorios:
{{ repos }}
Mirá cada uno desde su carpeta y con la ruta completa: `cd <ruta> && git status && git diff`.

Un mensaje por repositorio. Proponé cada uno con `bc propose --repo <nombre> "<mensaje>"`.
{% if before %}

Estos archivos ya tenían cambios de antes y no van en el commit, ignoralos:
{{ before }}
{% endif %}
{% if prompt %}

Lo que se pidió, para entender el motivo (no lo cites):
{{ prompt }}
{% endif %}
{% if summary %}

Lo que se hizo:
{{ summary }}
{% endif %}
