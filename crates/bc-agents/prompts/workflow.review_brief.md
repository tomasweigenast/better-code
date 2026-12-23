Revisá los cambios sin commitear del repositorio.
{% if repos %}

El proyecto tiene varios repositorios, revisá los cambios de todos:
{{ repos }}
Mirá cada uno desde su carpeta y con la ruta completa: `cd <ruta> && git status && git diff`.
{% endif %}
{% if before %}

Estos archivos ya tenían cambios de antes del pedido, no son parte de él:
{{ before }}
{% endif %}
{% if prompt %}

Prompt original:
{{ prompt }}
{% endif %}
{% if summary %}

Resumen del agente al terminar:
{{ summary }}
{% endif %}
