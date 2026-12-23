{% if tests_by == "implementer" %}Revisá y ejecutá{% else %}Escribí y ejecutá{% endif %} los tests de los cambios del repositorio que lista `bc diff`.
{% if tests_by == "check" %}
Sos el dueño de los tests de este cambio: el implementador no escribió tests. Los tests o casos que pida el prompt
original son tu tarea.
{% elif tests_by == "implementer" %}
El implementador ya escribió tests. Corrélos, auditá la cobertura contra el prompt y agregá solo lo que falte; no
dupliques los que existen.
{% else %}
Si ya hay tests del cambio, no los dupliques: completá los huecos.
{% endif %}
Terminá con `bc result ok|fail`: fail si algún test falla.
{% if repos %}

El proyecto tiene varios repositorios, mirá los cambios de todos:
{{ repos }}
{% endif %}

`bc diff` te da la lista de archivos que cambiaron, y `bc diff <archivo>...` los cambios de esos archivos.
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

Riesgos que el usuario ya aceptó en este trabajo. No son motivo para `bc result fail` ni para reportarlos como nuevos:
si encontrás uno otra vez, dejá su nota con el id al principio del título (por ejemplo `R1a2b3c api/a.rs:3 ...`), con el
mismo archivo:
{{ settled }}
{% endif %}
