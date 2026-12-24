<p align="center">
  <img src="docs/images/icon.png" width="128" alt="better-code icon">
</p>

# better-code

A macOS app to run several Claude Code sessions, give them tasks, and approve what they commit.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/plan-dark.png">
  <img src="docs/images/plan-light.png" alt="A plan in two repositories, with demo data">
</picture>

- **Sessions** keep running in the background when you close the app.
- **Tasks** wait in a queue. When Claude finishes one, better-code reviews it, runs the tests and asks you before it commits.
- **Agents** do small jobs for a session, with Claude or with Codex, Gemini or opencode.
- **Plans** split big work into stages that run in parallel, in one or more repositories.
- **Memory** keeps the decisions and conventions of each project for the next session. It is off by default.
- **Telegram** lets you follow your sessions, answer them, and approve their work and plans from your phone. It is off until you connect a bot. [Set it up](docs/telegram.md).

## Install

You need macOS 13 or newer, `git`, and [Claude Code](https://docs.claude.com/en/docs/claude-code) installed and signed in.

1. Download the `.dmg` from [Releases](https://github.com/tomasweigenast/better-code/releases) and drag **better-code** to **Applications**.
2. Open it. macOS blocks it the first time, because it is not notarized yet.
3. Go to **System Settings > Privacy & Security** and click **Open Anyway**.

## Getting started

1. Click **New project…** and choose the folder of a git repository.
2. Click **New Claude session** and use Claude Code as always.
3. Or add a task to the queue of the project and start it. When it is ready, approve the changes in the **Inbox**.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/session-dark.png">
  <img src="docs/images/session-light.png" alt="A Claude Code session in the app, with demo data">
</picture>

## In the terminal

The `bcode` command is optional. Install it from the app, in **Settings > Use bcode in your terminal**.

```sh
bcode project new demo ~/work/api        # create a project
cd ~/work/api
bcode run -n first                       # start a session; Ctrl-] leaves it running
bcode attach first                       # come back to it
bcode queue add "Add a health endpoint"  # add a task
bcode workflow start                     # start the next task
bcode usage                              # estimated cost
```

All the commands are in [docs/cli.md](docs/cli.md).

## Your data

Everything is in `~/.bc`. better-code has no telemetry of its own and never mentions itself in your repositories, commits or pull requests. Claude Code and the other agents send what they read to their own services, as they always do. The app asks GitHub once a day if there is a new version. If you connect a Telegram bot, what your sessions say goes through Telegram's servers, which do not encrypt it end to end. [More about data and network](docs/data-and-network.md).

## Documentation

- [Plans](docs/plans.md)
- [Memory](docs/memory.md)
- [Telegram](docs/telegram.md)
- [Settings and backends](docs/settings.md)
- [Command line](docs/cli.md)
- [Data and network](docs/data-and-network.md)
- [Troubleshooting](docs/troubleshooting.md)
- [Contributing](CONTRIBUTING.md) and [architecture](docs/architecture.md)

## Uninstall

1. If you installed `bcode`, uninstall it in **Settings**.
2. Delete **better-code** from Applications.
3. To delete your sessions, plans and memories too: `rm -rf ~/.bc`.

## License

[MIT](LICENSE)
