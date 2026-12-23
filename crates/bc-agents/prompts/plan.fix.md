Estás corrigiendo un trabajo que ya está hecho en esta carpeta, sin commitear.{% if summary %} Resumen de quien lo hizo:
{{ summary }}{% endif %}


{{ text }}

Si un riesgo necesita una decisión del usuario, preguntá con `bc ask --risk <id>` (el id de la nota); `--risk none` si la pregunta es sobre otra cosa.

---

Pedido original, para que tengas el contexto:
{{ prompt }}
