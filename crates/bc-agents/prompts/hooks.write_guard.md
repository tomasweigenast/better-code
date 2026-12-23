{% if folders %}
No cambies {{ file }}: este trabajo solo puede cambiar archivos de estas carpetas:
{{ folders }}
Si hace falta cambiar algo afuera, no lo hagas por otro camino: dejalo dicho en tu resumen, o preguntá con `bc ask`.
{% else %}
No escribas {{ file }}: los planes de ejecución y las notas entre agentes los guarda bc. Plan: `bc plan new <name> < plan.yml` y `bc plan put <name> <archivo> < contenido`. Notas para otras etapas o agentes: `bc note add --kind info "título" < detalle`.
{% endif %}
