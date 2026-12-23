Revisá los cambios del repositorio que lista `bc diff`.
{% if repos %}

El proyecto tiene varios repositorios, revisá los cambios de todos:
{{ repos }}
{% endif %}

Empezá por `bc diff`, que da la lista de archivos que cambiaron, y abrí con `bc diff <archivo>...` todos los que no sean
generados, también las partes que siguen de los largos: al usuario se le muestra lo que quedó sin mirar.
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
{% if settled %}

Riesgos que el usuario ya aceptó en este trabajo. No los reportes como nuevos: si encontrás uno otra vez, dejá su
nota con el id al principio del título (por ejemplo `R1a2b3c api/a.rs:3 ...`), con el mismo archivo:
{{ settled }}
{% endif %}
