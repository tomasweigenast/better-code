{{ prompt }}

Trabajá solo en {% if "\n" in folders %}estas carpetas{% else %}esta carpeta{% endif %}:
{{ folders }}
{% if others %}

Estas otras son del mismo proyecto y son solo para leer, no las cambies:
{{ others }}
{% endif %}
{% if tests_by == "check" %}

Tests: los escribe un agente de tests independiente que corre cuando terminás. No escribas ni modifiques tests: si el
pedido enumera tests o casos a cubrir, son para ese agente. Asegurate de que compile; no hace falta correr la suite. Si tu
cambio rompe un test existente a propósito, mencionalo en tu resumen.
{% elif tests_by == "implementer" %}

Tests: escribí y corré los tests de tu cambio. Después un agente de tests audita la cobertura y agrega solo lo que falte.
{% endif %}

Si algo importante no está claro, preguntá con `bc ask` en vez de suponerlo. El código, los comentarios y los nombres de
archivos hablan solo del cambio: no menciones better-code, bc, planes, etapas ni agentes. Si alguien que siga después
necesita saber algo que no se ve en el código, dejale una nota con `bc note add --kind handoff "<título>"`.
