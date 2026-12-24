Analyze this project and propose the memories that help most an agent that is going to work on it.

{% if focus %}
Focus on: {{ focus }}

{% endif %}
{% if folders %}
The project has several folders: {{ folders }}. Look at all of them, and if a memory is about only one, add --folder with
its name.

{% endif %}
How to go through it: start with README, CLAUDE.md or AGENTS.md, the documentation, the manifests, and the build and CI
configuration. Go on with the folder structure, the central modules and some tests. Look at `git log` to see decisions and
repeated fixes. If the repo keeps decision records (docs/adr, docs/decisions or similar), read the accepted ones, and
leave out those that were proposed, rejected or superseded.

What to propose:
- decision: what was chosen and why, only if the reason is written in the repo or in a commit.
- convention: how things are done here, if it is repeated in several places.
- gotcha: traps that are not seen at first sight (order of steps, generated code, limits, hidden effects).
- fact: verified facts that are hard to find (where something is solved, how two modules connect).

What not to propose: what CLAUDE.md or AGENTS.md already say (agents read them), what an `ls` shows, generic descriptions,
guesses, or secrets.

At most {{ max }}; few and good is better. Check each one in the code before you propose it, and name in its content the
files that prove it. Propose each one as soon as you have it, with:
bcode memory propose --type decision|convention|gotcha|fact --title "<one line>" --topic <area/topic> \
  --keywords "<6 to 10 words>" <<'EOF'
<1 to 8 lines, with the reason and the files>
EOF
In --keywords, put the words that somebody would search it with and that the text doesn't have: synonyms, and the same
terms in Spanish and in English.
Write them in the language of the project's documentation. The user approves them later. End with a summary of at most 5
lines.

Already kept or pending (don't repeat them, not even in other words):
{{ existing }}
