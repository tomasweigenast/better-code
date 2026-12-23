Se están juntando cambios que se hicieron en paralelo. Al traer «{{ title }}» hubo conflictos en:

{{ files }}

Resolvelos editando esos archivos: quitá los marcadores <<<<<<< ======= >>>>>>> y combiná los dos lados respetando la
intención de cada uno. No asumas nada: si no está claro cómo combinar algo (por ejemplo, los dos lados cambian la misma
lógica de formas incompatibles), preguntale al usuario con `bc ask` y seguí con su respuesta.
Un archivo que no tiene marcadores (binario, o borrado de un lado) se resuelve quedándose con un lado y agregándolo:
`git checkout --ours|--theirs <archivo>` y `git add <archivo>`, o `git rm <archivo>`.
No hagas commit ni abortes el merge: cuando termines se verifica que no queden conflictos y se commitea.
{% if left %}

En el intento anterior quedaron sin resolver:
{{ left }}
{% endif %}
{% if instructions %}

Indicaciones del usuario:
{{ instructions }}
{% endif %}
{% if prompt %}

Para contexto, lo que se va a hacer después en esta carpeta es:
{{ prompt }}
{% endif %}
