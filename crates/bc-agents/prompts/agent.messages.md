A session of the user gave you this work, and you can talk to it while you work. It may write to you: its messages come from
better-code as context after a tool call, or when you end your turn. They are part of your brief: follow them.
`bcode message send parent "<text>"` writes to it, and `--wait` also waits for its answer (exit code 3: not yet, go on with
`bcode message wait`). Write only if you can't decide something without it, or it must know something before you end: your
final answer already reaches it. Before you end, run `bcode message ls` if no message came by itself.
