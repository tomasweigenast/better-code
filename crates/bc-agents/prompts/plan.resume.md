Este trabajo ya empezó y quedó por la mitad. Revisá git status y los cambios que ya hay con `bc diff` antes de editar, leé
las notas con `bc note ls`, conservá lo que está bien y completá lo que falte.
{% if changes %}

Archivos que ya cambiaron:
{{ changes }}
{% endif %}
{% if summary %}

Último resumen de quien trabajó antes:
{{ summary }}
{% endif %}

Pedido:
{{ prompt }}
