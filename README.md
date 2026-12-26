<p align="center">
  <img src="crates/socode-gpui/assets/app-icon-dark.png" width="128" alt="SOCode app icon">
</p>

<h1 align="center">SOCode</h1>

<p align="center">
  <strong>An IDE for agents, with a seat for you.</strong>
</p>

<p align="center">
  <a href="https://socode.dev/download"><strong>Download for Mac</strong></a> ·
  <a href="https://socode.dev">socode.dev</a> ·
  <a href="https://github.com/socodehq/socode/releases">Releases</a> ·
  <a href="https://github.com/socodehq/socode/discussions">Discussions</a>
</p>

<p align="center">
  <img src="docs/media/showcase.gif" width="900" alt="A tour of SOCode: agents, Browser mode, the mobile emulator, the database view, project apps, the plugin store and the code editor">
</p>

SOCode is a native Rust + GPUI desktop app for working with coding agents:
Claude Code, Codex, Cursor, Grok Build, OpenCode, Antigravity, Pi, omp, fx,
Hermes Agent and Devin. If they are installed and signed in, SOCode can run
them. Tabs are sessions; the composer is the input. SOCode does not sell tokens.

SOCode is a fork of [MonoCode](https://github.com/hardbeat920/monocode) and is
developed independently from it.

## Features

**Your agents get the whole IDE, not just a terminal.** They work with the same
editor, debugger, databases and browser as you, in one native window.

| Feature | What you get |
| --- | --- |
| **Multiple agents** | 11 agents: Claude Code, Codex, Cursor, Grok Build, OpenCode, Antigravity (Gemini), Pi, omp, fx, Hermes Agent and Devin |
| **Built-in MCP** | Agents set breakpoints, query data and test pages; you approve the risky steps |
| **Database client** | PostgreSQL, MongoDB, SQLite and Redis, with row editing, query plans and tunnels |
| **Chromium browser** | Shared with your agents, with separate users, passwords, passkeys and Chrome extensions |
| **Git worktrees** | A separate branch and folder for each task |
| **Multiple projects** | Splits, tabs and separate windows |
| **Integrations** | GitHub, GitLab, Azure DevOps, Linear, Jira and monday.com in one inbox |
| **Sprint board and kanban** | Turn a monday.com, Linear, GitHub Projects or Jira card into a branch and a chat |
| **Plugins** | Official and community themes, editors, panels and agent tools, or build your own |
| **Debugger** | Python, Go and Node.js |
| **Git** | Commit, review, history and 3-way merge |
| **Native app** | Rust + GPUI, with a native code editor |
| **Mobile Emulator** | iOS and Android beside your code |
| **Orchestrator** | One agent plans the work and starts other agents to do it |
| **Automations** | Start an agent on a schedule, or when a pull request or issue opens |
| **Monos** | Named agents with a memory that work across your projects |
| **Sessions** | Resume from the terminal, fork any reply, undo any turn |
| **API client** | Postman collections in your repo, with environments, scripts and cURL |
| **Search everywhere** | Files, text, symbols, chats and actions, with replace across a project |
| **Terminal** | Your login shell in a tab, a split or the dock |
| **Actions menu** | Run scripts, servers and tests, one at a time or as a group |
| **Accounts and usage** | Several accounts per agent, with their usage limits in the footer |
| **Memory panel** | See what each project uses and free what sits idle |
| **Quick Composer** | Send a task to an agent from any app with `⌘⇧Space` |
| **Notes** | Markdown notes per project that agents can read and write |
| **Page watches** | Check a web page on a schedule and hear about it when it changes |
| **Notifications** | Know when an agent finishes or needs you |
| **Keep awake** | Your Mac stays awake while an agent works |
| **Themes** | Workspace themes, accent colors and a look for each project |

**And much more.** See [all features](https://socode.dev/#features) and the
[documentation](https://socode.dev/docs).

## Install

[Download the latest release](https://socode.dev/download) (Apple Silicon,
macOS 14 or later), open the `.dmg` and drag SOCode into Applications. It
updates itself after that.

SOCode counts its users with a random install ID, the app and macOS versions
and the processor type; nothing about your projects, files or prompts. You can
turn it off in Settings ([what is sent](docs/native/privacy.md)).

## Build

You need a stable Rust toolchain, and Xcode on macOS. Nothing else.

```sh
scripts/dev.sh     # run from this checkout with a separate development database
scripts/build.sh   # build the optimized app (crates/socode-gpui/target/release/SOCode.app)
```

In the development terminal, type `r` then Enter to rebuild and restart.
Run `scripts/signing-cert.sh` once so macOS keeps what you allowed the app
(keychain, camera, Bluetooth) from one build to the next.

See [building](docs/building.md) and the [app guide](docs/native/README.md).

## Guides

- [Provider setup](docs/providers.md)
- [Agent access with /operator](docs/agent-access.md)

## Contributing

Bug reports and fixes are very welcome: read [CONTRIBUTING.md](CONTRIBUTING.md)
first. Security problems go to a private report, see [SECURITY.md](SECURITY.md).

Thanks to everyone who has contributed:

<a href="https://github.com/socodehq/socode/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=socodehq/socode" alt="SOCode contributors">
</a>

## Origin and license

SOCode is licensed under the [Apache License 2.0](LICENSE). Provider names and logos are trademarks of their owners; SOCode is not
affiliated with them. See [NOTICE](NOTICE).
