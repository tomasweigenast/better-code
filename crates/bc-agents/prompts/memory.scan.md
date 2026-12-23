Analizá este proyecto y proponé los recuerdos que más le sirvan a un agente que va a trabajar en él.

{% if focus %}
Enfocate en: {{ focus }}

{% endif %}
{% if folders %}
El proyecto tiene varias carpetas: {{ folders }}. Miralas todas, y si un recuerdo es de una sola, agregá --folder con su
nombre.

{% endif %}
Cómo recorrerlo: empezá por README, CLAUDE.md o AGENTS.md, la documentación, los manifiestos y la configuración de build
y CI. Seguí con la estructura de carpetas, los módulos centrales y algunos tests. Mirá `git log` para ver decisiones y
arreglos repetidos.

Qué proponer:
- decision: qué se eligió y por qué, solo si el motivo está escrito en el repo o en un commit.
- convention: cómo se hacen las cosas acá, si se repite en varios lugares.
- gotcha: trampas que no se ven a simple vista (orden de pasos, código generado, límites, efectos ocultos).
- fact: hechos verificados que cuesta encontrar (dónde se resuelve algo, cómo se conectan dos módulos).

Qué no proponer: lo que ya dice CLAUDE.md o AGENTS.md (los agentes ya lo leen), lo que se ve con un `ls`, descripciones
genéricas, suposiciones, ni secretos.

Como máximo {{ max }}; pocos y buenos es mejor. Verificá cada uno en el código antes de proponerlo y nombrá en el
contenido los archivos que lo prueban. Proponé cada uno en cuanto lo tengas, con:
bc memory propose --type decision|convention|gotcha|fact --title "<una línea>" --topic <area/tema> <<'EOF'
<1 a 8 líneas, con el porqué y los archivos>
EOF
Escribilos en el idioma de la documentación del proyecto. El usuario los aprueba después. Terminá con un resumen de como
máximo 5 líneas.

Ya guardados o pendientes (no los repitas, ni con otras palabras):
{{ existing }}
