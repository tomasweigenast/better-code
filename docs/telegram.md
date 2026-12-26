# Telegram

The Telegram bot lets you follow your Claude sessions and answer them from your phone. Each project gets a
topic in the private chat with your bot. Everything happens in Telegram; the app only sets it up.

The bot is off until you connect one. Nothing is sent to Telegram before that.

## What it does and what it does not

The rule: **from Telegram you go on with what is there, and unblock it. You never create, set up or delete anything.**

You can:

- Write to a Claude session that is running. The text becomes its next prompt.
- Allow once, or deny, a permission that a session asks for. There is no "always".
- Answer the questions of a session, with its options or with text.
- See the screen of a session, and stop its turn, also one that began at the Mac.
- Approve the work of a session or of a stage, which commits it, or send it back with a reason.
- Run the checks of a session that stopped or changed something, leave that to the agent, or go on without them.
- Start a plan that is ready, and retry what failed in one.
- Stop an agent that stalled, or hand its work over to another one.
- Send `/compact` and `/clear` to a session.
- Read what the sessions answer, and the state of each project.

You cannot, and the bot never offers it:

- Start or resume a session, create a project, add a task, write a plan, or change a setting.
- Delete anything, in better-code or in your repositories.
- Write to a shell, or use the terminal. Only Claude sessions take messages, and their screen is only to look at.

## Setting it up

1. In Telegram, open [@BotFather](https://t.me/BotFather), send `/newbot`, and choose a name and a username for
   the bot. BotFather gives you a token: a long text with a colon in it.
2. In better-code, open **Settings > Telegram**. Paste the token in **Token from BotFather** and click **Connect**.
   The app checks the token with Telegram. A wrong token is refused.
3. Turn on topics, if the app asks you to. The bot needs them to have one topic for each project. The app tries to
   turn them on by itself. If Telegram does not accept it, the app shows **Turn on topics for the bot**: in
   @BotFather, open your bot, go to **Bot Settings**, and turn on **Threaded Mode**. Once Telegram accepts it, the
   app goes on by itself.
4. Link your account. Click **Link your account**. The app shows a code. Either click **Open Telegram** (the chat
   with the bot opens with the code), or click **Copy code** and send the code to the bot yourself. The code works
   for 10 minutes.

Only the Telegram account that sent the code is obeyed, and only in the private chat with the bot. Other people who
write to the bot get no answer. To change the account, click **Link another account** and send a new code from the
other one.

## Topics, the board and replies

- **A topic for each project.** A project gets its topic when a Claude session runs in it, or when something waits there. The topic has the
  name of the project, and its icon shows whether a session of the project is working. better-code does not close
  or delete topics. If you delete one, better-code creates it again. After two deletes in a row it waits a minute
  before it tries again.
- **The board.** Each topic has a board: a pinned message with the sessions of the project, its plans and its
  agents, and what waits. It is kept up to date. When more than one session
  runs, the board has a button for each one, and the chosen one takes your plain messages. **Screen** shows the screen
  of that session, and **Stop** stops its turn while it works.
- **The screen.** **Screen** sends the last 25 lines of the terminal, as text and without its frames. **Refresh**
  updates the same message. Nothing is typed.
- **Where a message goes.** A reply to a message of a session goes to that session. A plain message goes to the
  chosen session of the topic, or else to the session that was used or changed last. If no Claude session runs in
  the project, the bot says so and does nothing.
- **When a turn ends.** The answer of the session is sent to its topic. A long answer is split into several
  messages. If the prompt was written at the Mac, the topic quotes it, cut short. A turn that you started from
  Telegram rings your phone once, when its answer is complete. In a session with a task, a turn that
  ends while background work still runs is not complete: its answer waits for the turn that ends after that work.

## Permissions, questions and the Inbox

- **Permission cards** appear silently in the topic of the project. Each one shows the tool and what it would run,
  with **Allow once** and **Deny** buttons. Pressing one answers that one request only. When the request is answered,
  by any route (the buttons, the app, or the terminal), the card is edited with how it ended, and its buttons go.
  A button of an old request says that it is no longer needed.
- **Questions.** A question with options gets a button for each option. In a question that allows several options,
  you press each one you want and then **Send answer**. A question with no options is answered by replying to its
  card. If the only thing open in the session is a question without options, a plain message answers it.
- **The Inbox topic.** Everything that waits for you is also announced in the Inbox topic. Each item rings after 30
  seconds, if nobody has solved it by then, and the message has an **Open** button that goes to the topic of the
  project. The message is removed when the item is solved. A session that only ended its turn is solved when you look
  at it in the app, so it does not ring if you were already there. An answer to something you asked from Telegram
  rings at once, and is not repeated in the Inbox.
- **The app plays a short sound** each time something new waits for you. To turn it off, use
  **Play a sound** in **Settings > General**.

## Work, plans and agents

Each one has a card in the topic of its project. A button only decides on what its card shows. If that changed
since, also while you confirm it, the button does nothing and there is a new card. The same happens if it was solved
at the Mac.

- **Work to approve.** The card has the summary, the checks and the files that changed in each repository, with their
  added and removed lines.
  - **See the changes** sends the beginning of the diff, and a `.diff` file for each repository with all of it. A very
    long diff is cut, and says so.
  - **Approve** shows the commit message of each repository first. Reply to one of those messages to change it. The
    last one has the button that commits. Files that had already changed before the task are left out, as in the
    app; to choose others, approve it in the app. So must a commit message that is too long for one message.
  - **Send back** asks what should be different. Your reply goes to whoever did the work.
  - If the files changed since the card was sent, nothing is committed: you get a card with what there is now.
- **A session that stopped** without saying that it finished: **Run checks**, or **Skip checks**, which goes to your
  approval.
- **Work that changed after it had finished**, because you wrote to its session: **Run checks**, **Let agent decide**, or
  **Don't run**, which goes to your approval.
- **A plan that is ready.** The card shows its stages, and **Start** starts it. When a stage fails, or the end of the
  plan does, **Try again** retries it. If several stages failed, there is a button for each one.
- **An agent that stalled.** The card says why, and the last thing it did. **Stop** asks you to confirm.
  **Hand over** lets you choose another agent that is set up, which goes on with its default model.

## Commands of Claude Code

Only two can be sent, to a session that is not working:

- `/compact`, with what to keep after it if you want. The bot says when it ended, and shows the screen.
- `/clear`, which asks you to confirm. It is refused while the session has work that is not finished.

Any other message that starts with `/`, and all those that start with `!`, are refused, and the bot says why. A reply
to a question is only its answer, whatever it starts with.

### Messages that the bot refuses

- A command that is not `/compact` or `/clear`, or one for a session that is working.
- A message to a session that is asking for a permission is refused: answer on its card.
- A message to a session that has ended is refused.
- A message to a session that has not started yet is refused. Answer what Claude Code asks in the app first.
- A message with several lines is refused when the session cannot take it. Send it in one line.
- Photos, stickers and other things that are not text get the answer "Only text works here."

The bot tells you why in the chat. Nothing is done.

### Messages older than 5 minutes

Telegram can hold a message for a while, for example when your phone was offline. A message older than 5 minutes is
not sent at once. The bot shows it with what it would do, and asks you to press **Send** or **Discard**.

## Security

- **Messages go through Telegram's servers.** Telegram does not encrypt them end to end. Your prompts, the answers of
  the sessions, code excerpts, permission cards and commands all pass through them. Do not connect a bot if that
  is not acceptable for the project.
- **Whoever controls your Telegram account can write to the sessions that run.** They can allow permissions and
  answer questions, commit work, start plans, and see diffs and screens too. A card for a file change shows the path, not the change: look at it in the app if in doubt. Turn on two-step verification in Telegram. Only run, in the sessions, what you would let
  that account run. Treat that account as the owner of the sessions.
- **The token** is in a file in the data folder, `~/.bc/telegram.token`, which only your user can read (mode `0600`).
  It is never shown again in the app, it is not in `bcode config export`, and it is not written to the log. Anyone
  with the token can take over the bot.
- **Claude sessions and agents cannot set up the bot** with `bcode`. This stops mistakes, not a hostile program: what
  runs with your macOS user can read your files, the token too.

## Unlinking and a lost phone

- **Disconnect.** In **Settings > Telegram**, click **Disconnect**. It forgets the token, the linked account and
  the topics that the bot knows about. What is in Telegram stays: the topics and their messages remain in the chat,
  and you can delete them there.
- **A lost phone.** Your Telegram account is what can control the sessions. If you are at the Mac, click
  **Disconnect** in better-code: nothing is obeyed from then on. If you are not, open Telegram on another device and
  send `/revoke` to @BotFather for your bot: the old token stops working. In both cases, end the session of the lost
  phone in Telegram, in **Settings > Devices**.

## Limits

- **The Mac has to be awake, and the core running.** The core is the background process of better-code. It runs
  while the bot is connected. If the Mac sleeps, the bot does not answer until it wakes. To keep it awake while work
  runs, turn on **Keep the Mac awake** in **Settings > General** (see [Settings](settings.md#settings-for-all-projects)).
  Closing the lid still puts a Mac to sleep.
- **After a restart of the Mac**, open the app, or run any `bcode` command. The core starts again and the bot
  connects.
- **One program per bot.** Telegram gives a bot to one program at a time. If another program uses the same token,
  better-code keeps retrying, and **Settings > Telegram** stays in "Connecting to Telegram". See [Troubleshooting](troubleshooting.md#telegram-says-another-program-uses-the-bot).
- **One user.** Only the linked account gets answers, in the private chat with the bot.
- **Only what is running.** Telegram does not start or resume sessions. For a session that ended, use the app, or
  `bcode resume`.
