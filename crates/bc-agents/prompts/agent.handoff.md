Another agent ({{ from }}) was doing this task and stopped{% if reason %} ({{ reason }}){% endif %}. Go on from where it left off: don't redo what is already done well. Look at the current state of the repository (git status, git diff) and the earlier notes (bcode note ls, bcode note get) before you edit.

{% if changes %}
Current changes in the working directory:
{{ changes }}

{% endif %}
{% if tools %}
Last tools that the previous agent used:
{{ tools }}

{% endif %}
{% if messages %}
Last messages of the previous agent:
{{ messages }}

{% endif %}
---

Original task:
{{ brief }}
