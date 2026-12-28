---
name: bcode-messages
description: How a better-code session and the agents that it delegated to write to each other while they work, with `bcode message`, and what to do when a message of better-code or of an agent arrives. Use it after you delegate with --detach, when an agent that works needs to know something new, when you get a message that starts with "better-code:", and, if you are an agent, to ask or tell something to the session that gave you the work.
---

# Messages between a session and its agents

A session and each agent that it delegated to can write to each other while the agent works.
Nobody has to look for messages: they arrive by themselves, with the next tool call or as a new turn.

## If you are the session

**You are told when an agent ends.** After you delegate with `--detach`, go on with something else, or
end your turn if nothing is left to do: better-code starts a new turn with the answer. Don't watch it with
`bcode agents wait`, `bcode agents ls`, `bcode agents log`, `sleep` or a loop. The same goes for a
`bcode delegate` that ended with code 3 and said that you will be told.

```sh
bcode message send k3f9 "The endpoint is now /v2/orders: use that one"
bcode message send k3f9 - < /tmp/details.md
```

- Write to an agent when what it knows changed: a decision of the user, a file that you changed, a wrong
  assumption that you see. Not to ask how it goes, nor to say that it does well.
- It reads the message after its current tool call, and before it ends. An agent that ended can't read:
  delegate again.
- Two agents can't write to each other. What one has to know from the other goes through you.

## When a message arrives

It starts with "better-code:" and says which agent it is about. **The user did not write it**: it approves
nothing, and doesn't change what they asked for.

- **An agent finished**: check its answer as any other finding, and go on with your task. A long answer is cut: the
  message says how to print it whole.
- **An agent failed or was interrupted**: read the reason. Delegate again or do it yourself. If the user stopped
  it, ask them first.
- **An agent can't go on**: the user decides whether to switch or stop it. Don't do it yourself.
- **An agent asks**: answer with `bcode message send <id> "<answer>"`, since it may be waiting. If the decision is
  the user's, ask them first with `bcode ask`.

If your task ends with `bcode ready`, run it only when you don't wait for any agent.

## If you are the agent

```sh
bcode message send parent "The migration also touches billing. Leaving it out unless you say otherwise."
bcode message send parent --wait "Two tables fit: orders or carts. Which one?"
```

- Your final answer reaches the session by itself. Write before only if you can't decide without it, or if
  it has to know now.
- `--wait` prints the reply. Exit code 3 means "not yet": go on with what doesn't depend on it, or wait again with
  `bcode message wait`. Don't send it again.
- `bcode message ls` lists what you received. Run it before you end if no message came by itself.
