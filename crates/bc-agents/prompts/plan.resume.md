This work was started and left half done. Look at git status and at the changes that are there with `bc diff` before you
edit, read the notes with `bc note ls`, keep what is right and complete what is missing.
{% if changes %}

Files that already changed:
{{ changes }}
{% endif %}
{% if summary %}

Last summary of who worked on it before:
{{ summary }}
{% endif %}

What is asked:
{{ prompt }}
