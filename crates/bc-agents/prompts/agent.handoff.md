Otro agente ({{ from }}) estaba haciendo esta tarea y se detuvo{% if reason %} ({{ reason }}){% endif %}. Continuá vos desde donde quedó: no rehagas lo que ya está bien hecho. Revisá el estado actual del repositorio (git status, git diff) y las notas previas (bc note ls, bc note get) antes de editar.

{% if changes %}
Cambios actuales en el directorio de trabajo:
{{ changes }}

{% endif %}
{% if tools %}
Últimas herramientas que usó el agente anterior:
{{ tools }}

{% endif %}
{% if messages %}
Últimos mensajes del agente anterior:
{{ messages }}

{% endif %}
---

Tarea original:
{{ brief }}
