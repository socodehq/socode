# Plugins: host API (API 1)

The host API is what a `script` or `native` plugin can ask SOCode to do.
Plugins call methods as protocol requests ([protocol.md](protocol.md)); the
SDKs wrap them (`host.terminal.open(...)` in TypeScript,
`host.Terminal.Open(ctx, ...)` in Go).

This page is written by hand until the spec table exists. After that it is
generated from `socode_plugins::host_api`, the one table that also produces
the gate, the TypeScript typings and the Go SDK. CI fails when the generated
files are out of date. The table below is the content that spec table starts
with.

## 1. How a call is checked

Every request goes through one function, `PluginService::call`, in this
order. The first failing step answers the request.

| Step | Check | Error |
|---|---|---|
| 1 | The method exists in the plugin's `pluginApi` major. | `unknown_method` |
| 2 | The plugin's tier is allowed to call it (e.g. `fs.*` is `script` only). | `not_permitted` |
| 3 | The plugin is approved and its consent fingerprint is current. | `consent_required` |
| 4 | The capability is granted, and the target is inside its scope (path, host, program, terminal the plugin owns). | `capability_denied` |
| 5 | Params match the schema exactly (unknown fields refused). | `invalid_params` |
| 6 | Rate and size budgets for this plugin. | `rate_limited`, `too_large` |
| 7 | Methods marked *gesture* need a user action in the plugin's view within the last second (a press on a host-drawn control, not a render). | `not_permitted` |
| 8 | For mutating methods, an audit entry is written first; if it cannot be written, the call is refused. | `action_failed` |
| 9 | Immediately before the side effect: the plugin is still approved, and the call was not cancelled. | `consent_required`, `cancelled` |
| 10 | The handler runs. Its result is checked against the result schema; a bad result becomes `action_failed`. | handler errors |

The gate is a pure function in `socode-plugins`, tested without the app.
Grants are checked on every call; the `capabilities` list a plugin receives in
`init` is informational.

## 2. Capabilities

A capability is `{ "kind": "...", ...scope }` in the manifest. The consent
screen shows one plain sentence per capability, describing only what the host
enforces.

| Kind | Scope fields | Allows |
|---|---|---|
| `workspace:read` | — | Projects, checkouts, the focused file, open tabs. |
| `workspace:write` | — | Open files and tabs, switch projects, reveal things. |
| `workspace:worktrees` | — | Create, merge and delete the projects' Git worktrees. |
| `fs:read` | `paths: [..]` | Read files inside the paths. `script` only. |
| `fs:write` | `paths: [..]` | Create, write, rename and delete inside the paths. `script` only. |
| `net` | `hosts: [..]`, `hostSettings: [..]` | `net.fetch` and `net.connect` to these hosts (`*.example.com` allowed, no bare `*`). `script` only. |
| `process:run` | `programs: [..]` | Run these programs (names looked up on `PATH`, or absolute paths) without a terminal. `script` only. |
| `terminal:open` | — | Open dock terminals, optionally running a command; send to, focus and close the terminals it opened. |
| `terminal:send` | — | Type into terminals it did not open (the user's, agents'); the `terminal.send` hook. |
| `terminal:read` | — | List terminals and read the screen and scrollback of any of them. |
| `run:read` | — | List runs and read their output. |
| `run:control` | — | Start and stop run configurations. |
| `code:read` | — | Diagnostics, symbols, definitions, references, hover from the language servers. |
| `editor:read` | — | Read open documents, selection and cursor. |
| `editor:write` | — | Edit open documents (as an undoable edit), decorate them. |
| `agent:read` | — | Agent sessions: list, status, metadata. Not conversation contents (`agent:transcripts`). |
| `agent:launch` | — | Start a session with a prompt, send a prompt to one, or ask a model a one-off question (`agents.ask`). |
| `agent:tools` | — | Serve the manifest's `agentTools` to agents. |
| `agent:hooks` | — | Run the manifest's agent `hooks`. |
| `browser:read` | — | List the project's browser tabs, read a tab's URL, title, text and accessibility snapshot. |
| `browser:open` | — | Open a URL in a project browser tab. |
| `browser:control` | — | Drive the project's browser tabs: navigate, open background tabs, click, fill, press keys and run JavaScript in pages. |
| `db:read` | — | List the user's database sources and run read-only queries on them. |
| `db:write` | — | Run writing statements on sources the user set to "Read & write"; the user approves each one. |
| `app:settings` | — | Change the app's theme, and read and change the appearance settings listed under `app.settings`. |
| `agent:transcripts` | — | Read the messages of agent conversations (`agents.transcript`). |
| `agent:control` | — | Stop, archive and open (focus) agent sessions. |
| `agent:open` | — | Only open (focus) agent sessions (0.1.30). |
| `plugins:call` | `plugins: [..]` | Call the services of the plugins listed (plugin keys). Both worker tiers. |
| `notifications:show` | — | Show notices and desktop notifications. |
| `clipboard:read` | — | Read the clipboard (gesture). |
| `clipboard:write` | — | Write the clipboard (gesture). |
| `storage:own` | — | The plugin's own key-value store. |
| `secrets:own` | — | The plugin's own keychain items. |
| `settings:own` | — | Read the plugin's declared settings (the user edits them). |

### Path scopes

`paths` entries are one of:

| Form | Means |
|---|---|
| `${project}` | Every checkout of the project the call is about (the focused one unless `project` is passed). |
| `${project}/sub/dir` | That folder (or file) in each checkout. |
| `${pluginData}` | The plugin's data folder. It is always readable and writable without a capability; listing it is allowed but not needed. |
| `${home}/.kube` | A folder or file under the home directory. Bare `${home}` is refused. |

An entry covers everything under it. Paths are resolved with symlinks
followed and must stay inside a scope after resolving. Globs, absolute paths
and `.`/`..` parts are not accepted.

### Native plugins

A `native` plugin runs with the user's privileges and can read files, open
sockets and start programs on its own. For it, capabilities gate only the
methods below, and `fs:*`, `net` and `process:run` cannot be declared. The
consent screen says "Full access" for every `native` plugin.

## 3. Methods

Columns: **Tiers** — `S` script, `N` native. **Mut** — mutates something
outside the plugin. **G** — needs a user gesture.

### workspace, project

| Method | Tiers | Capability | Mut | G | Params → Result |
|---|---|---|---|---|---|
| `workspace.readContext` | S N | `workspace:read` | | | `{}` → `{ project? }` (today; `checkout`, `file`, `selection` and `mode` come later) |
| `project.list` | S N | `workspace:read` | | | `{}` → `{ projects: [{ id, name, root, checkouts: [{ path, branch }] }] }` |
| `workspace.openFile` | S N | `workspace:write` | ✓ | | `{ path, line?, column?, preview? }` → `{}` |
| `workspace.openUrl` | S N | `browser:open` | ✓ | | `{ url, background? }` → `{ tab }` (project browser tab) |
| `workspace.openExternal` | S N | — | ✓ | ✓ | `{ url }` → `{}`; asks once per host, with "Always allow" |
| `workspace.reveal` | S N | `workspace:write` | ✓ | | `{ path }` → `{}` (file tree) |
| `workspace.showMode` | S N | — | ✓ | | `{ mode }` → `{}`; only the plugin's own modes |
| `workspace.worktrees` | S N | `workspace:read` | | | `{ project? }` → `{ worktrees: [{ path, branch?, main }] }` |
| `workspace.createWorktree` | S N | `workspace:worktrees` | ✓ | | `{ project?, branch, base? }` → `{ path, branch, main: false }` |
| `workspace.mergeWorktree` | S N | `workspace:worktrees` | ✓ | | `{ project?, path? \| branch?, delete? }` → `{ merged, message, deleted }` |
| `workspace.removeWorktree` | S N | `workspace:worktrees` | ✓ | | `{ project?, path? \| branch?, force? }` → `{}` |

`project` is an open project's folder (the focused project when left out;
another folder fails with `not_found`), and a worktree is named by its
`path` or its `branch` (never the project's own checkout). These run the
app's own worktree actions, as its Worktrees tab and agents' `worktrees.*`
do: `createWorktree` starts the branch from `base` (the project's current
branch when left out) and the rail shows it; `mergeWorktree` merges the
worktree's branch into the branch it came from, refusing uncommitted
changes and sessions still working there. A merge that does not go through
(a conflict included) leaves both branches as they were and answers
`merged: false` with the reason in `message`, not an error. With `delete`,
a clean merge then deletes the worktree and its conversations move to the
checkout of the base branch; when deleting would lose local files it stays
(`merged: true, deleted: false`). `removeWorktree` refuses a worktree with
uncommitted changes or ignored local files unless `force` is set, and a
forced delete that would lose them first asks the user in a prompt naming
the plugin ("*Plugin* wants to delete the worktree *branch* with
uncommitted changes"); their no fails with `not_permitted`. A worktree with
an open terminal, a running session, or a merge or delete under way fails
(`conflict` or `action_failed` with the reason).

### git

| Method | Tiers | Capability | Mut | Params → Result |
|---|---|---|---|---|
| `git.diff` | S N | `workspace:read` | | `{ checkout, base? }` → `{ files: [{ path, status, added, removed }], patch, truncated }` |

`checkout` is an open project's folder or one of its worktrees
(`workspace.worktrees`); any other folder fails with `capability_denied`.
Without `base` the diff is the working tree against `HEAD`: staged and
unstaged changes, and untracked files (not ignored ones) as `added`. With
`base` (a branch or commit) it is the working tree against the merge base of
`base` and `HEAD`, so the branch's commits and its uncommitted changes show
together. `path` is relative to the repository's top folder, a rename is
named by its new path, and `status` is `added`, `modified`, `deleted`,
`renamed`, `copied` or `typeChanged`; a binary file counts 0 lines. `patch`
is a unified diff (`DiffView`'s `patch`) cut at the end of a line within
1 MiB, and `truncated` says it was cut (or left out untracked files past
the first 200). Git runs off the app's main thread.

### fs (script only)

| Method | Capability | Mut | Params → Result |
|---|---|---|---|
| `fs.stat` | `fs:read` | | `{ path }` → `{ kind, size, mtime }` |
| `fs.readDir` | `fs:read` | | `{ path }` → `{ entries: [{ name, kind }] }` |
| `fs.readText` | `fs:read` | | `{ path, maxBytes? }` → `{ text }` (UTF-8, 8 MiB max) |
| `fs.readBytes` | `fs:read` | | `{ path, offset?, length? }` → `{ data }` (base64, 1 MiB per call) |
| `fs.writeText` | `fs:write` | ✓ | `{ path, text, create? }` → `{}` |
| `fs.writeBytes` | `fs:write` | ✓ | `{ path, data, create? }` → `{}` |
| `fs.rename` | `fs:write` | ✓ | `{ from, to }` → `{}` (both in scope) |
| `fs.delete` | `fs:write` | ✓ | `{ path, recursive? }` → `{}` (moves to the Trash; a folder with files needs `recursive`) |
| `fs.watch` | `fs:read` | | `{ path, recursive? }` → `{ stream }`; changes arrive as `stream.data` |

Paths are absolute, or start with `${project}`, `${home}` or
`${pluginData}` like scopes do; `.` and `..` are refused, and the path is
checked against the scope after resolving symlinks (through its folder, for
a file about to be created). `fs.writeText` and `fs.writeBytes` create
missing folders and write atomically; `create: false` fails with
`not_found` on a missing file. `fs.rename` refuses an existing target
(`conflict`). `fs.stat` answers `kind` (`file`, `directory`, `other`), size
and `mtime` in ms; `fs.readDir` lists at most 10 000 entries. `fs.watch`
comes with streams (P3).

### net, process (script only)

| Method | Capability | Mut | Params → Result |
|---|---|---|---|
| `net.fetch` | `net` (host) | ✓ | `{ url, method?, headers?, body?, timeoutMs? }` → `{ status, headers, body }` (body up to 8 MiB; `https` only, redirects re-checked against the scope) |
| `net.connect` | `net` (host) | ✓ | `{ url, protocols?, headers?, timeoutMs? }` → `{ socket, protocol }` |
| `net.send` | `net` | ✓ | `{ socket, text }` or `{ socket, base64 }` → `{}` |
| `net.receive` | `net` | | `{ socket }` → `{ messages: [{ text } \| { base64 }], closed?: { code, reason, clean } }` |
| `net.close` | `net` | ✓ | `{ socket, code?, reason? }` → `{}` (`code` 1000 or 3000–4999, `reason` at most 123 bytes) |
| `process.run` | `process:run` (program) | ✓ | `{ program, args, cwd?, env?, stdin?, timeoutMs? }` → `{ code, stdout, stderr }` (output capped at 8 MiB; started with `socode_core::process`, `posix_spawn`, own process group) |
| `process.spawn` | `process:run` (program) | ✓ | same params → `{ process, stream }`; output arrives as a `bytes` stream, `process.kill { process }` stops it (P3, with streams) |

`net.connect` opens a WebSocket (since 0.1.29): `wss` only, or `ws` to a
listed `localhost:<port>`, with no redirects. SOCode sets `Host`,
`Connection`, `Upgrade` and `Sec-WebSocket-*`. The SDK's
`socode.net.connect({ url, onMessage, onClose })` wraps the four methods and
returns `{ send, close, open, protocol }`. On the wire the worker pulls:
`net.receive` stays unanswered until messages arrive or the socket closes,
then gives up to about 256 KiB of them in order, and the worker calls it
again once they are handled. What a slow worker has not asked for waits with
the sender, not in memory. One `net.receive` per socket may wait at a time
(`conflict`).

- A received message is at most 1 MiB; a longer one closes the socket with
  1009. A sent one must fit the 64 KiB request limit.
- At most 8 sockets per plugin (`conflict`).
- After 30 s without traffic SOCode pings; 30 s more without an answer
  closes the socket with code 1006. There is no automatic reconnect.
- A worker with an open socket is not stopped for being idle. Its sockets
  close when it stops, for any reason.

`net.fetch` answers `encoding: "utf8"` with the body as text, or `"base64"`
for bytes that are not UTF-8. It sets `Host`, `Content-Length`,
`Transfer-Encoding` and `Connection` itself, follows at most 5 redirects
(a 303, or a 301/302 after a POST, becomes a GET), and times out after
`timeoutMs` (default 30 s, at most 120 s). `process.run` starts the program
in its own process group with a small environment (`PATH`, `HOME`, `USER`,
`LANG`, `TZ`, `TMPDIR`, `LC_*`) plus `env` (no `DYLD_*`/`LD_*`), in `cwd`
or the plugin's data folder; `timeoutMs` defaults to 30 s (at most
10 minutes), after which the group is killed and the call fails with
`timeout`.

### terminal, run

| Method | Tiers | Capability | Mut | Params → Result |
|---|---|---|---|---|
| `terminal.open` | S N | `terminal:open` | ✓ | `{ title?, cwd?, command?, env?, focus? }` → `{ terminal }` (a dock terminal with the project's terminal setup) |
| `terminal.list` | S N | `terminal:open` or `terminal:read` | | `{}` → `{ terminals: [{ terminal, title, running, own }] }` (only the plugin's own with `terminal:open` alone; all with `terminal:read`) |
| `terminal.send` | S N | `terminal:open` (own) / `terminal:send` (others) | ✓ | `{ terminal, text, enter? }` → `{}` |
| `terminal.read` | S N | `terminal:read` | | `{ terminal, lines? }` → `{ lines, cursor }` (at most 2 000 lines) |
| `terminal.focus` | S N | `terminal:open` | ✓ | `{ terminal }` → `{}` |
| `terminal.close` | S N | `terminal:open` | ✓ | `{ terminal }` → `{}` |
| `run.list` | S N | `run:read` | | `{ project? }` → `{ configs, runs }` |
| `run.start` | S N | `run:control` | ✓ | `{ config?, command?, cwd?, reveal? }` → `{ run }` |
| `run.output` | S N | `run:read` | | `{ run, stream? }` → `{ text }`, or `{ stream }` when `stream: true` |
| `run.stop` | S N | `run:control` | ✓ | `{ run }` → `{}` |

With `terminal:open` alone a plugin sees, sends to, focuses and closes only
the terminals it opened. Reading other terminals needs `terminal:read`;
typing into them needs `terminal:send`. Focusing and closing stay limited to
its own terminals.

**Positions** in `code.*` and `editor.*`: `{ line, character }`, both
counting from 1, `character` in Unicode characters (`column` is accepted
in params); a range's `end` is exclusive. Terminals and runs:
`terminal.open` answers a terminal id (a string) and remembers the plugin
as its owner; `terminal.read` answers `cursor` as `{ line, column }` from
0 (`line` null when above the lines returned). Run ids are numbers;
`run.list` also answers `project`, `run.output` also `truncated` and
`state`. A run a plugin starts opens in a dock tab like the user's own,
titled "<plugin name>: <command>"; `run.start` takes `reveal` (default
true; `false` adds the tab without opening the dock), and it is not the
project's last run.

### code, editor

| Method | Tiers | Capability | Mut | Params → Result |
|---|---|---|---|---|
| `code.diagnostics` | S N | `code:read` | | `{ path? }` → `{ items: [{ path, range, severity, message, source }] }` |
| `code.symbols` | S N | `code:read` | | `{ path }` → `{ symbols }` |
| `code.definition` | S N | `code:read` | | `{ path, line, column }` → `{ locations }` |
| `code.references` | S N | `code:read` | | `{ path, line, column }` → `{ locations }` |
| `code.hover` | S N | `code:read` | | `{ path, line, column }` → `{ markdown? }` |
| `editor.documents` | S N | `editor:read` | | `{}` → `{ documents: [{ path, version, dirty, language }] }` |
| `editor.read` | S N | `editor:read` | | `{ path }` → `{ text, version, selections }` |
| `editor.edit` | S N | `editor:write` | ✓ | `{ path, version, edits: [{ range, text }] }` → `{ version }`; a stale `version` fails with `conflict` |
| `editor.decorate` | S N | `editor:write` | | `{ path, set, items: [{ range, kind, message? }] }` → `{}`; replaces the plugin's decorations in that set (gutter marks, inline notes, through `code_editor::Hub`) |

### agents

| Method | Tiers | Capability | Mut | Params → Result |
|---|---|---|---|---|
| `agents.providers` | S N | `agent:read` | | `{}` → `{ providers: [{ kind, name, available }] }` |
| `agents.sessions` | S N | `agent:read` | | `{ project? }` or `{ all: true }` → `{ sessions: [{ id, title, provider, status, project, checkout, updatedAt }] }` |
| `agents.launch` | S N | `agent:launch` | ✓ | `{ prompt, provider?, project?, checkout?, newWorktree?: { base? }, background?, model?, access?, plan?, title? }` → `{ session }` |
| `agents.send` | S N | `agent:launch` | ✓ | `{ session, prompt }` → `{}` |
| `agents.transcript` | S N | `agent:transcripts` | | `{ session, limit? }` → `{ session, messages: [{ index, role, text, tool? }] }` |
| `agents.stop` | S N | `agent:control` | ✓ | `{ session }` → `{}`; stops a running turn and pauses its queued follow-ups |
| `agents.archive` | S N | `agent:control` | ✓ | `{ session }` → `{}`; stops it, archives it and closes its pane (an archived one answers `{}`) |
| `agents.focus` | S N | `agent:open` or `agent:control` | ✓ | `{ session }` → `{}`; opens it in the main view, as a click in the sidebar does |
| `agents.ask` | S N | `agent:launch` | | `{ prompt, system?, provider?, model? }` → `{ text, provider, model? }` |
| `agents.usage` | S N | `agent:read` | | `{ session }` → `{ session, provider, model?, messages, turns, inputTokens, outputTokens, cacheReadTokens, cacheWriteTokens, costUsd?, contextUsed?, contextWindow? }` |
| `agents.limits` | S N | `agent:read` | | `{ provider? }` → `{ providers: [{ provider, windows: [{ label, usedPercent, resetsAt? }], credits?, error? }] }` |

Session ids are strings (`"42"`); params take a string or a number.
`agents.send`, `agents.stop`, `agents.archive` and `agents.focus` act only
on the user's sessions `agents.sessions` lists; any other id fails with
`not_found`.

`agents.sessions` with `all: true` (0.1.30) lists the sessions of every
project, except archived ones. `project` is the path of a session's project
(0.1.30). Sessions of a project the plugin is turned off in are never listed,
and every call on one fails with `not_found`.

`agents.launch` starts with the user's defaults for the project and
provider. `model` must be one the provider offers (`invalid_params`
otherwise). `access` is `readOnly` or `default` (the user's own default):
a plugin can lower an agent's access, never raise it. `plan: true` starts in
plan mode. `title` (at most 160 characters) replaces the prompt's start as
the title. `newWorktree` makes a worktree for the session, from `base` or
the project's current branch; it needs `workspace:worktrees` as well
(`capability_denied` otherwise) and excludes `checkout`.

`agents.ask` asks a model one question with no conversation, no tools and
nothing saved, through the text-only runs SOCode makes titles with. The
user's default provider, model and account for the focused project answer
unless `provider` or `model` names others; `system` comes before the prompt.
`prompt` is at most 32 KiB and `system` 8 KiB; the answer is cut at 256 KiB
and ends in `[cut: N more bytes]`. It fails with `timeout` after 120 s, and
with `not_permitted` (naming the providers that can) for a provider without
text-only runs.

`agents.transcript` gives the newest `limit` messages (default 50, at most
500) of a session `agents.sessions` lists, as the app has saved them (a
reply still streaming may lag a little). `role` is `user`, `assistant` or
`tool`; thinking and the app's own rows (cards, notices, task lists) are left
out. A `tool` message's `text` is the tool's name and `tool` is `{ name,
input, output }`, `input` the tool's arguments as JSON. Each text, input and
output is cut at 32 KiB and then ends in `[cut: N more bytes]`. `index`
counts the messages from the start of the conversation. An unknown or hidden
session (a Mono's own chat, an orchestration worker) fails with `not_found`.

`agents.usage` adds up the tokens each turn of a session `agents.sessions`
lists reported, as saved (a running turn counts once it has finished).
`messages` counts the user's and the agent's messages, `turns` the agent's
runs (in conversations from before SOCode saved turn receipts, the user's
prompts). Numbers no turn reported are 0; `model` is the last turn's;
`contextUsed` and `contextWindow` are the context window's use at the last
turn, when the provider said; `contextWindow` is the model's window, not the
size the chat auto-compacts at. SOCode keeps no cost yet, so `costUsd` is left
out. An unknown or hidden session fails with `not_found`.

`agents.limits` gives the plan limits SOCode's usage view shows (Claude,
Codex, OpenCode, Pi, Antigravity, Devin), for the account selected in the
focused project. Without `provider` it lists those the user is signed in to;
an unknown `provider` fails with `invalid_params`, and one SOCode reads no
limits for, or the user is not signed in to, answers an entry with `error`.
`label` is the window's length (`5 hours`, `Weekly`, `Weekly (Opus)` for a
one-model limit), `resetsAt` Unix seconds. The answer comes from the app's
own cache; a provider not read lately is read first (plugins cause at most
one read per provider a minute, and the answer waits up to 30 s for it).

`agentTools` and `hooks` are served, not called: the host sends `tool.call`
and `hook.run` to the plugin ([protocol.md](protocol.md) §5).

### browser, db

| Method | Tiers | Capability | Mut | Params → Result |
|---|---|---|---|---|
| `browser.tabs` | S N | `browser:read` | | `{}` → `{ tabs: [{ page, url, title, active }] }` (the focused project's tabs; `active`: the one the user sees) |
| `browser.read` | S N | `browser:read` | | `{ page? }` → `{ page, url, title, markdown }` (the page's text as Markdown, as `browser_page_read` gives it) |
| `browser.snapshot` | S N | `browser:read` | | `{ page? }` → `{ page, url, title, snapshot }` (the accessibility outline of `browser_snapshot`, with refs like `@e3`) |
| `browser.goto` | S N | `browser:control` | ✓ | `{ page?, url, newTab? }` → `{ page, url, text }`; `newTab` opens a background tab instead |
| `browser.click` | S N | `browser:control` | ✓ | `{ page?, ref?, selector? }` → `{ page, url, text }` |
| `browser.fill` | S N | `browser:control` | ✓ | `{ page?, ref?, selector?, value }` → `{ page, url, text }` (replaces a field's text, or picks a `<select>` option) |
| `browser.press` | S N | `browser:control` | ✓ | `{ page?, key }` → `{ page, url, text }` (`Enter`, `Tab`, `Meta+A`, …) |
| `browser.eval` | S N | `browser:control` | ✓ | `{ page?, script }` → `{ page, value }` |
| `db.sources` | S N | `db:read` | | `{}` → `{ sources: [{ name, kind, access }] }` (`kind`: `postgres` or `mongodb`; `access`: `read` or `write`) |
| `db.query` | S N | `db:read` | | `{ source, statement, database? }` → `{ columns, rows, truncated }` (always read-only, one statement) |
| `db.execute` | S N | `db:write` | ✓ | `{ source, statement, database? }` → `{ affected?, message }` (one writing statement; the user approves it) |

The browser methods run the agents' `socode_browser` tools, so they behave
as those do. A plugin acts as a scope of its own on the focused project: it
sees that project's browser tabs and the tabs it opened itself; the tabs it
opens stay in the background and do not take the user's focus. `page` is a
page id from `browser.tabs`; without it a method acts on the tab the user
sees (`not_found` when none of the project's tabs is in view). An action
targets one of `ref` (from the latest `browser.snapshot` of the page; a
navigation makes refs stale) or `selector` (CSS: the first control at or
under its first match). `text` says what the action did: a navigation, new
tabs, downloads, console errors, a dialog, and the snapshot lines that
changed. `browser.eval` runs `script` as an expression, or as the body of
an async function when it has a `return` statement, and awaits a promise;
`value` is its JSON value (`null` for `undefined`, a description for a DOM
node or function). It asks nothing at each call: `browser:control` is the
consent. Limits are the tools': a command waits its turn on the page and
gives up after 30 s (`timeout`), answers are cut at 30 KB, saved passwords
read as `••••`, and while the user is driving a page, input fails with
`conflict` until they leave it alone. A failure's message starts with the
tools' stable code (`browser_no_page`, `browser_stale_ref`,
`browser_user_control`, …), which is also in `data.browserCode`. Plugins
cannot answer JavaScript dialogs, grant site permissions or pass passkey
prompts and certificate errors: the user does. Everything a page returns is
untrusted web content.

The database methods use the agents' `socode_db` bridge and its rules. A
plugin sees the sources shared with agents in the focused project (the
footer's Database menu: Read or Read & write). `db.query` runs one statement
in a read-only session (PostgreSQL or SQLite SQL, or a MongoDB shell call such as
`db.users.find({})`), at most 100 rows; `truncated` means more rows exist or
the answer was too large (about 100 KB, cells cut at 2,000 characters).
Cells are the server's text, `null` for NULL; a MongoDB result has the
documents' top-level fields as columns and nested documents and arrays as
relaxed Extended JSON text. `db.execute` runs only on sources set to "Read &
write" (`not_permitted` otherwise) and commits at once; SOCode asks the user
about each call in a dialog that names the plugin, the source and the
statement ("The plugin “Name” wants to change data"), unless the user set
the source to never ask. A declined call fails with `not_permitted`, an
unanswered one after 5 minutes with `timeout`. A source nothing is connected
to is connected to only once the user allows it (the same dialog, once per
run). Statements time out after 30 s. Calls are written to the bridge's
audit log like agents' calls.

### app

| Method | Tiers | Capability | Mut | Params → Result |
|---|---|---|---|---|
| `app.themes` | S N | — | | `{}` → `{ themes: [{ id, title, plugin? }] }` (built-in themes, then plugins' with their key in `plugin`) |
| `app.theme.get` | S N | — | | `{}` → `{ id, scheme }` (`scheme`: `light` or `dark`, as the app shows now) |
| `app.theme.set` | S N | `app:settings` | ✓ | `{ id }` → `{}`; an id `app.themes` does not list fails with `invalid_params` |
| `app.settings.get` | S N | `app:settings` | | `{ keys? }` → `{ values }` (every key below when `keys` is left out) |
| `app.settings.set` | S N | `app:settings` | ✓ | `{ values }` → `{ applied }` |

A change goes through Settings as the user's own would: the Settings page
shows it and it is saved. `app.settings.set` checks every value first and
changes all of them or none; a key not listed here, or a value of the wrong
type or range, fails with `invalid_params` naming the allowed keys or
values. Only these keys exist; accounts, tokens, paths, agent permissions
and plugin approvals are never readable or writable:

| Key | Value |
|---|---|
| `appearance.colorScheme` | `"system"`, `"dark"` or `"light"` |
| `appearance.uiScale` | percent: 50, 60, 70, 80, 85, 90, 100, 110, … 200 (Settings' steps) |
| `appearance.accentColor` | `"#rrggbb"`, or `null` for the theme's own accent |
| `appearance.sidebarOpacity` | 15 to 100 |
| `appearance.paneGlass` | `true` or `false` (glass behind the main pane) |
| `terminal.fontSize` | 9 to 20 (points) |
| `editor.wordWrap` | `true` or `false` |
| `chat.transcriptLayout` | `"full"` or `"chat"` |

### plugins

| Method | Tiers | Capability | Mut | Params → Result |
|---|---|---|---|---|
| `plugins.list` | S N | — | | `{}` → `{ plugins: [{ key, name, services: [{ id, description }] }] }` (plugins that are on and declare `services`) |
| `plugins.call` | S N | `plugins:call` | ✓ | `{ plugin, service, input? }` → `{ result }` |

`plugins.call` needs `plugins:call` listing `plugin` in its `plugins` scope
(`capability_denied` otherwise). The target must be on and declare the
service in `contributes.services` ([contribution-points.md](contribution-points.md)
§20) and its worker must serve it (`not_found` otherwise); its worker starts
when needed. The host sends it `service.call { service, input, caller }`
([protocol.md](protocol.md) §5) and gives its `result` back; it has 30 s
(`timeout`), and its own errors come back as they are. `input` is at most
64 KiB and `result` at most 1 MiB of JSON (`too_large`). A plugin cannot
call itself (`not_permitted`). Calls a plugin makes while it serves a call
form a chain: one that would call back a plugin already in the chain, or go
more than 4 calls deep, fails with `conflict`. A plugin serving several
calls at once counts as in each of their chains.

### notifications, clipboard

| Method | Tiers | Capability | Mut | G | Params → Result |
|---|---|---|---|---|---|
| `notifications.show` | S N | `notifications:show` | | | `{ title, body?, tone?, desktop?, action? }` → `{ clicked? }` (a notice in the app; a desktop notification only when `desktop` and the app is in the background) |
| `clipboard.readText` | S N | `clipboard:read` | | ✓ | `{}` → `{ text }` |
| `clipboard.write` | S N | `clipboard:write` | ✓ | ✓ | `{ text }` → `{}` (the gesture is not checked yet) |

### storage, secrets, settings

| Method | Tiers | Capability | Mut | Params → Result |
|---|---|---|---|---|
| `storage.get` | S N | `storage:own` | | `{ key, scope? }` → `{ value? }` |
| `storage.set` | S N | `storage:own` | | `{ key, value, scope? }` → `{}` |
| `storage.delete` | S N | `storage:own` | | `{ key, scope? }` → `{}` |
| `storage.keys` | S N | `storage:own` | | `{ prefix?, scope? }` → `{ keys }` |
| `secrets.get` | S N | `secrets:own` | | `{ name }` → `{ value? }` |
| `secrets.set` | S N | `secrets:own` | | `{ name, value }` → `{}` |
| `secrets.delete` | S N | `secrets:own` | | `{ name }` → `{}` |
| `settings.get` | S N | `settings:own` | | `{ keys?, project? }` → `{ values }`: the project's own values over the global ones (`project` defaults to the focused one); `secret` settings are left out (read them with `secrets.get({ name: "settings.<key>" })`) |

- **Storage** is SQLite in the app database, keyed by plugin. `scope` is
  `global` (default) or `project` (the focused project). Limits: 256 KiB per
  value, 10 MiB and 4 096 keys per plugin. Plugins that need more use their
  data folder (`native`) or `fs` on `${pluginData}` (`script`).
- **Secrets** are keychain items in the service `dev.socode.desktop.plugins`,
  account `<key>/<name>`, through `socode_core::credentials`. 16 KiB per
  value, 64 per plugin. Uninstalling a plugin deletes them.
- **Settings** are the values of `contributes.settings`, edited by the user on
  the plugin's settings page (or the project's, for `scope: "project"`). The
  plugin only reads them. A change is announced with `data.changed`.

### ui, stream, statusItem

| Method | Tiers | Capability | Mut | Params → Result |
|---|---|---|---|---|
| `ui.has` | S N | — | | `{ component, prop? }` → `{ supported }` (also answered locally by the SDKs from `init`) |
| `ui.openView` | S N | — | | `{ contribution, props? }` → `{ view }`; opens one of the plugin's own panels or its mode |
| `ui.closeView` | S N | — | | `{ view }` → `{}` |
| `ui.confirm` | S N | — | | `{ title, body?, confirm, cancel?, tone? }` → `{ confirmed }`; a host-drawn dialog, one at a time per plugin |
| `ui.pick` | S N | — | | `{ title, items: [{ id, label, detail? }], multiple? }` → `{ ids }`; quick-pick list |
| `stream.open` | S N | — | | `{ kind, title?, capacity? }` → `{ stream }` ([protocol.md](protocol.md) §8) |
| `stream.close` | S N | — | | `{ stream }` → `{}` |
| `statusItem.update` | S N | — | | `{ id, text?, icon?, tone?, tooltip?, hidden? }` → `{}`; only items declared in `statusItems` |
| `panel.post` | S N | — | | `{ view, message }` → `{}`; sends JSON (at most 64 KiB, else `too_large`) to the plugin's own HTML panels (ui.md §10): `view` is a view id from `panel.message` (`info.view`), which reaches that page only, or a panel id, which reaches every open page of that panel. No such page open: `not_found`. The page hears it with `socode.onMessage`. |

Tree rendering itself (`ui.render`, `ui.patch`) is a protocol event, not a
method; see [ui.md](ui.md).

## 4. Events

Plugins subscribe to events in `contributes.events`. Each needs the
capability of its domain.

| Event | Capability | Payload |
|---|---|---|
| `workspace.changed` | `workspace:read` | `{ project?, checkout?, file? }`; also sent once right after subscribing |
| `project.added` / `project.removed` | `workspace:read` | `{ project }` |
| `editor.opened` / `editor.saved` / `editor.closed` | `editor:read` | `{ path, language }` (from `code_editor::Hub`) |
| `code.diagnosticsChanged` | `code:read` | `{ path, count }` |
| `run.started` / `run.finished` | `run:read` | `{ run, config?, code? }` |
| `agent.statusChanged` | `agent:read` | `{ session, status }` |
| `agent.turnFinished` | `agent:read` | `{ session, outcome, text, error? }` |
| `worktree.created` / `worktree.removed` | `workspace:read` | `{ project, path, branch? }` |
| `theme.changed` | — | `{ scheme }` |

`project.added` / `project.removed` follow the open projects (those open at
start are not announced); `agent.statusChanged` carries `waiting`,
`running`, `idle` or `archived` and fires only on a change;
`agent.turnFinished` fires once per finished turn of a session
`agents.sessions` lists, with `outcome` `done`, `failed` (with `error`) or
`stopped` (the user or a plugin stopped it) and `text` the turn's last reply,
cut at 32 KiB (empty for a plugin without `agent:transcripts`); `session`
is a string in both; `run.finished`
carries `code` when the process exited by itself.
`worktree.created` / `worktree.removed` fire once for each worktree SOCode
creates or deletes, whoever asked (the user, an agent, a plugin); `project`
is the repository's main checkout and `branch` is missing only for a
removed worktree that had none. Worktrees made or deleted with Git outside
SOCode are not announced.

`editor.decorate` kinds: `error`, `warning`, `info`, `hint` (underlines
with the message on hover) and `note`, `noteSuccess`, `noteError` (a
message after the line). They live under the source `plugin:<key>/<set>`.

Events are delivered to running workers and start idle ones. A plugin with no
running view should not subscribe to high-frequency events it does not need;
the cost of starting it is the plugin's.

## 5. Not in API 1

- Reading another plugin's storage, secrets or views.
- Focusing or closing terminals the plugin did not open.
- Changing keybindings at run time (keybindings are `data` contributions),
  and app settings other than those `app.settings` lists.
- Any method on the `web` tier: web editors talk only to the document bridge.
