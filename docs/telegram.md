# Telegram

The Telegram bot lets you follow your Claude sessions and answer them from your phone. Each project gets a
topic in the private chat with your bot. Everything happens in Telegram; the app only sets it up.

The bot is off until you connect one. Nothing is sent to Telegram before that.

## What it does and what it does not

The rule: **from Telegram you go on with what is running, and unblock it. You never start, set up or delete anything.**

You can:

- Write to a Claude session that is running. The text becomes its next prompt.
- Allow once, or deny, a permission that a session asks for. There is no "always".
- Answer the questions of a session, with its options or with text.
- Stop the turn of a session, also one that began at the Mac.
- Read what the sessions answer, and the state of each project.

You cannot, and the bot never offers it:

- Start a session, create a project, add a task, start a plan, or change a setting.
- Delete anything, in better-code or in your repositories.
- Approve work, approve a plan, or deal with a stalled agent. The bot tells you that these wait, and that they
  are solved in the app.
- Write to a shell. Only Claude sessions take messages.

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
  agents, and what waits. It is kept up to date. You can only read it, with two exceptions: when more
  than one session runs, the board has a button for each one, and the chosen one takes your plain messages; and a
  **Stop** button, while the session that takes your messages works.
- **Where a message goes.** A reply to a message of a session goes to that session. A plain message goes to the
  chosen session of the topic, or else to the session that was used or changed last. If no Claude session runs in
  the project, the bot says so and does nothing.
- **When a turn ends.** The answer of the session is sent to its topic. A long answer is split into several
  messages. If the prompt was written at the Mac, the topic quotes it, cut short. A turn that you started from
  Telegram rings your phone once, when its answer is complete.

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
  project. The message is removed when the item is solved. An answer to something you asked from Telegram rings at
  once, and is not repeated in the Inbox.
- **The app plays a short sound** each time something new waits for you. There is no switch for it.

### Messages that the bot refuses

- A message that starts with `!` or `/` is refused. It would run a command directly, or end the session. Write it
  in the app.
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
  answer questions too. A card for a file change shows the path, not the change: look at it in the app if in doubt. Turn on two-step verification in Telegram. Only run, in the sessions, what you would let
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
