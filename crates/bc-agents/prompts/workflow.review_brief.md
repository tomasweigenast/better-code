Revisá los cambios sin commitear del repositorio.
{% if repos %}

El proyecto tiene varios repositorios, revisá los cambios de todos:
{{ repos }}
{% endif %}

`bc diff` te da la lista de archivos que cambiaron, y `bc diff <archivo>...` los cambios de esos archivos. Abrí todos los
que no sean generados, también las partes que siguen de los largos: al usuario se le muestra lo que quedó sin mirar.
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
