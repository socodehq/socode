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

### 11 agents, one window

Claude Code, Codex, Cursor, Grok Build, OpenCode, Antigravity (Gemini), Pi, omp,
fx, Hermes Agent and Devin.

### Agents use the IDE too

Built-in MCP for code, debugger, databases and browser.

- They set breakpoints, query data and test pages.
- You approve the risky steps and can take over the debugger.

### Databases

PostgreSQL, MongoDB, SQLite and Redis.

- Edit rows, preview the changes, undo the last submit.
- Query plans and tunnels.
- Read-only by default.

### Full Chromium browser

Shared with your agents.

- Send any element on a page to an agent.
- Separate work and personal users.
- Passwords, passkeys and Chrome extensions.

### Integrations

GitHub, GitLab, Azure DevOps, Linear, Jira and monday.com in one inbox.

- Read, comment on and review pull requests, issues and tickets.
- Hand any of them to an agent, or let it fix failing checks.

### Sprints and kanban

Your team's sprint and your own tasks, beside the code.

- Sprint board for monday.com, Linear, GitHub Projects and Jira.
- Start a card to get a branch, a worktree and a chat.
- Agents read the sprint and update cards with your approval.
- A personal kanban with time estimates.

### Plugin network

Official and community plugins, installed from the app.

- Themes, editors, panels and agent tools.
- See what a plugin can access before you install it.
- Build your own, or ask an agent to.

### API client

Postman collections, stored in your repo.

- Environments, and scripts before and after a request.
- Paste a cURL, or copy one out.

### And more

| | |
| --- | --- |
| **Debugger** | Python, Go and Node.js |
| **Truly native** | Rust + GPUI, with a native code editor |
| **Many projects at once** | Splits, tabs and separate windows |
| **Parallel work** | A Git worktree for each task |
| **Sessions** | Resume from the terminal, fork any reply, undo any turn |
| **Remote Control** | Continue a Claude Code conversation from your phone with `/rc` |
| **Git** | Commit, review, history and 3-way merge |
| **Mobile Emulator** | iOS and Android beside your code |
| **Monos** | Agents that work across projects, keep a memory and run on a schedule |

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
