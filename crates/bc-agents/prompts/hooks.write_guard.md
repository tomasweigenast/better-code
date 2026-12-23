{% if folders %}
Don't change {{ file }}: this work can only change files in these folders:
{{ folders }}
If something outside has to change, don't do it some other way: say so in your summary, or ask with `bc ask`.
{% else %}
Don't write {{ file }}: bc keeps the plans and the notes between agents. Plan: `bc plan new <name> < plan.yml` and `bc plan put <name> <file> < content`. Notes for other stages or agents: `bc note add --kind info "title" < details`.
{% endif %}
