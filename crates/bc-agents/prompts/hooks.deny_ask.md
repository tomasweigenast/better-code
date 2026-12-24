The user may not be looking at the terminal of this session. Ask the same with `bcode ask`, through Bash with a timeout of
600000 ms: bcode ask "<question>" -o "<option>" -o "<option>" --recommended <n> (`--multi` if they can choose several, no `-o`
if it is open). It waits for the answer and prints it. If it exits with code 3, its output says how to go on waiting. See
the better-code:bcode skill.
