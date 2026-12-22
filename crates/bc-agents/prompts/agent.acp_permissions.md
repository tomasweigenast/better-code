Permisos de esta tarea. Para inspeccionar el proyecto usá las herramientas de lectura, búsqueda y listado. Las ediciones de archivos *_test.go dentro del worktree tienen aprobación automática.
{% if commands %}
Comandos preaprobados desde la raíz del worktree (copiá el comando exacto):
{{ commands }}
{% endif %}
{% if strict %}
Usá exclusivamente los comandos preaprobados. Si bc note o bc result requieren un comando fuera de esa lista, entregá los hallazgos y el RESULTADO en tu respuesta final.
{% endif %}
