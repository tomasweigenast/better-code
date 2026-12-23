{% if folders %}
Don't change {{ file }}: this work can only change files in these folders:
{{ folders }}
If something outside has to change, don't do it some other way: say so in your summary, or ask with `bcode ask`.
{% else %}
Don't write {{ file }}: better-code keeps the plans and the notes between agents. Plan: `bcode plan new <name> < plan.yml` and `bcode plan put <name> <file> < content`. Notes for other stages or agents: `bcode note add --kind info "title" < details`.
{% endif %}
