Escribí el mensaje de commit para los cambios de cada uno de estos repositorios. Uno por repositorio: proponé cada uno con
`bc propose --repo <nombre> "<mensaje>"`.

{{ repos }}

Los cambios largos están recortados. Casi siempre alcanza con esto; si para entender qué cambió te falta algo, miralo con
`bc diff <archivo>`.
{% if prompt %}

Lo que se pidió, para entender el motivo (no lo cites):
{{ prompt }}
{% endif %}
{% if summary %}

Lo que se hizo:
{{ summary }}
{% endif %}
