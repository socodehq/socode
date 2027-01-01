# Contribution points

What a plugin can add to SOCode, declared under `contributes` in
[`socode-plugin.json`](manifest.md). The contract is [design.md](design.md)
§6; where they disagree, design.md wins.

## 1. The policy table

Every point is a variant of `socode_plugins::contributions::Point`, and
`Point::policy()` gives its row (an exhaustive `match`, so a new point does
not compile without one):

| Column | Meaning |
|---|---|
| `min_tier` | the lowest `execution` tier that may use the point |
| `binds_content` | approval covers the bytes of the files the point names, even on `data` plugins (a changed keybinding file or MCP server command asks again) |
| `authority` | entries count toward access growth on update (new entries ask again) |
| `limit` | maximum entries |
| `phase` | the phase that ships it; points of later phases are refused with "not supported yet" |

Validation, the consent screen, the update-growth check and this page all
iterate that table, so a point that is not in it cannot be accepted.

| Point | Min tier | Binds content | Authority | Limit | Phase |
|---|---|---|---|---|---|
| `themes` | data | no | no | 32 | P0 |
| `keybindings` | data | yes | yes | 256 | P0 |
| `commands` (alias, with `action`) | data | no | yes | 256 | P0 |
| `skills` | data | yes | yes | 32 | P0 |
| `mcpServers` | native | yes | yes | 8 | P0 |
| `newFiles` | data | no | no | 16 | P1 |
| `customEditors` | web | no (code hash covers it) | yes | 16 | P1 |
| `commands` (handler, no `action`) | script | no (code hash covers it) | yes | 256 | P2 |
| `events` | script | no | yes | 16 | P2 |
| `statusItems` | script | no | no | 8 | P2 |
| `settings` | script | no | no | 64 | P2 |
| `modes` | script | no | yes | 2 | P3 |
| `panels` | web (`script` without `entry`) | no | yes | 16 | P3 |
| `agentTools` | script | no | yes | 64 | P4 |
| `hooks` | script | no | yes | 8 | P4 |
| `editorProviders` | script | no | yes | 16 | P4 |
| `languageServers` | native | yes | yes | 8 | P4 |
| `buttons` | script | no | yes | 32 | P4 |
| `services` | script | no | yes | 16 | P4 |

`mcpServers` and `languageServers` start a program with the user's access, so
they need the `native` tier. A `native` plugin that contributes only these
(and `data` points) runs no worker: it has no `main` and no `pluginApi`.

Reserved keys, accepted only as empty arrays until built: `syntaxes`,
`browserTools`, `automationTriggers`, `automationActions`, `agentProviders`,
`layers`. Claiming them now lets each ship later as an additive change. Any
other unknown key under `contributes` is refused.

**Ids.** Entry ids are 1–64 characters of lowercase letters, digits, `-`,
`.` and `_`, unique within their point. Titles are 1–80 printable characters.
Inside SOCode an id is namespaced as `plugin:<key>/<id>`, so two plugins can
use the same id. Paths a contribution names are relative, `/`-separated, with
no `.` or `..` parts.

**Failure isolation.** A contribution that fails to load (a theme file that
does not parse, a template that is missing) disables that one contribution and
shows the error on the plugin card. The rest of the plugin keeps working.

## 2. `themes` (P0, data)

```json
"themes": [{ "id": "dracula", "title": "Dracula", "path": "themes/dracula.json" }]
```

| Field | Rules |
|---|---|
| `id`, `title` | required |
| `path` | a theme file, at most 64 KiB |

A theme appears in Settings → Appearance next to the built-in palettes, and in
the per-project appearance picker. Selecting it stores `plugin:<key>/<id>` in
`Preferences.workspace_theme` (or the project's `ProjectAppearance`); if the
plugin is later removed or disabled, the setting falls back to `default`
without being rewritten, so re-enabling restores it.

### Theme file schema

```json
{
  "$schema": "https://socode.dev/schemas/socode-theme-1.json",
  "themeVersion": 1,
  "variants": {
    "dark": {
      "app": {
        "surface": "#282a36",
        "panel": "#21222c",
        "solid": "#343746",
        "content": "#f8f8f2",
        "accent": "#bd93f9"
      },
      "syntax": {
        "keyword": "#ff79c6",
        "callable": "#50fa7b",
        "string": "#f1fa8c",
        "type": "#8be9fd",
        "tag": "#ff79c6",
        "number": "#bd93f9",
        "comment": "#6272a4",
        "property": "#66d9ef",
        "meta": "#ffb86c",
        "invalid": "#ff5555",
        "heading": "#bd93f9"
      },
      "terminal": {
        "foreground": "#f8f8f2",
        "background": "#282a36",
        "cursor": "#f8f8f2",
        "selection": "#44475a",
        "ansi": [
          "#21222c", "#ff5555", "#50fa7b", "#f1fa8c",
          "#bd93f9", "#ff79c6", "#8be9fd", "#f8f8f2",
          "#6272a4", "#ff6e6e", "#69ff94", "#ffffa5",
          "#d6acff", "#ff92df", "#a4ffff", "#ffffff"
        ]
      }
    }
  }
}
```

| Key | Rules |
|---|---|
| `themeVersion` | `1` |
| `variants` | `dark`, `light` or both. A theme with one variant is offered only in that appearance; the app follows the system setting with the other variant from `default`. |
| `app` | all five required: `surface`, `panel`, `solid`, `content`, `accent`, the fields of `settings::palettes::Palette` (`crates/socode-gpui/src/settings/palettes.rs`). In light mode `surface` is the background of the window and its content, until the user moves the hue or saturation slider; in dark mode it sets the sliders. |
| `syntax` | optional; when present, all eleven keys of `SYNTAX_KEYS` in `theme.rs` (`keyword`, `callable`, `string`, `type`, `tag`, `number`, `comment`, `property`, `meta`, `invalid`, `heading`). Missing → the `default` palette's syntax for that variant. |
| `terminal` | optional; `foreground`, `background`, `cursor`, `selection` and `ansi` (exactly 16: black, red, green, yellow, blue, magenta, cyan, white, then the bright eight). Missing → derived from `app`. |
| colors | `#rrggbb` or `#rrggbbaa` |

Today the palettes are compiled in (`PALETTES` in `settings/palettes.rs`) and
the syntax colors come from `assets/editor-palettes.json` through
`include_str!`. P0 turns both into a runtime registry: built-in themes are
loaded from the same format (the current constants become theme files in
`assets/themes/`), and plugin themes are added beside them. Lookups stay
synchronous; a registry change re-renders the window once.

### Importer: VS Code and Orca themes

`socode-gpui plugin import-theme <file>` writes a SOCode theme file from a
VS Code color theme or an Orca theme (`tokens` + `tokenColors`). The importer
is a tool, not a runtime path: the host only ever loads SOCode theme files.

| SOCode | VS Code `colors` | Orca `tokens` |
|---|---|---|
| `app.surface` | `editor.background` | `--background` |
| `app.panel` | `sideBar.background` | `--sidebar` |
| `app.solid` | `editorWidget.background`, else `dropdown.background` | `--card` |
| `app.content` | `editor.foreground`, else `foreground` | `--foreground` |
| `app.accent` | `focusBorder`, else `button.background` | `--primary` |
| `terminal.*` | `terminal.foreground`, `terminal.background`, `terminalCursor.foreground`, `terminal.selectionBackground`, `terminal.ansi*` (16) | Orca `terminalThemes` file |

Syntax keys come from `tokenColors`, taking the first rule whose scope matches
(most specific first):

| SOCode key | TextMate scopes |
|---|---|
| `keyword` | `keyword`, `storage.type`, `storage.modifier` |
| `callable` | `entity.name.function`, `support.function` |
| `string` | `string` |
| `type` | `entity.name.type`, `entity.name.class`, `support.type`, `support.class` |
| `tag` | `entity.name.tag` |
| `number` | `constant.numeric`, `constant.language` |
| `comment` | `comment` |
| `property` | `variable.other.property`, `support.type.property-name`, `entity.other.attribute-name` |
| `meta` | `meta.decorator`, `entity.name.function.decorator`, `punctuation.definition.template-expression` |
| `invalid` | `invalid` |
| `heading` | `markup.heading`, `entity.name.section` |

`type` in the VS Code file (`dark`, `light`, `hc*`) or Orca's `base` picks the
variant. Unmapped keys are filled from the `default` palette and listed as
warnings so the author can tune them.

## 3. `keybindings` (P0, data)

```json
"keybindings": [
  { "action": "App: Command Palette", "key": "cmd-alt-p" },
  { "command": "release.start", "key": "n", "when": "view:launchpad" }
]
```

| Field | Rules |
|---|---|
| `key` | GPUI keystroke syntax (`cmd-shift-p`, `ctrl-1`, `g g`), 1–64 characters |
| `command` | one of this plugin's own command ids |
| `action` | a built-in action by its keymap name (as in `settings/keymap.rs`, e.g. `App: Command Palette`) |
| `when` | optional: `view:<id>`, where `<id>` is one of this plugin's modes or panels |

Exactly one of `command` and `action`. A binding whose first keystroke has no
modifier (`cmd`, `ctrl`, `alt`, `shift`, `fn`) needs `when`; global single-key
bindings are refused. A plugin view's GPUI key context is
`plugin:<key>/<contribution id>`, and `view:<id>` binds to that context.

Bindings are added to the defaults that `settings/keymap.rs` captures, so the
user's overrides in `Preferences.keybindings` still win and every plugin
binding shows in Settings → Keybindings under the plugin's name. When two
plugins bind the same chord in the same context, the plugin installed first
keeps it and the other binding is listed as "conflict", not loaded; no plugin
is disabled for it.

## 4. `commands` (P0 alias, P2 handler)

```json
"commands": [
  { "id": "palette", "title": "Open the command palette", "action": "App: Command Palette" },
  { "id": "release.start", "title": "Launchpad: Start release", "icon": "rocket" }
]
```

| Field | Rules |
|---|---|
| `id`, `title` | required; `title` at most 80 characters, shown in the palette |
| `action` | a built-in action by its keymap name. The command is an alias and never starts plugin code (`data` tier). |
| `icon` | an icon name from the host icon set |

A worker can hide or disable its own commands at run time with view flags
(`view.setFlags`, see [ui.md](ui.md)); the manifest has no `when` on
commands.

Commands without `action` need a handler registered by the worker in `ready`
(tier `script`); a handler the manifest does not declare, or a declared
command without a handler, kills the worker at start. They are listed through
`code_shell::commands::register_commands`, so they appear in the command
palette (⌘P) and Everywhere's `>` prefix. The handler's string result, if any,
is shown as a toast.

## 5. `skills` (P0, data)

```json
"skills": [{ "path": "skills/kubectl-triage" }]
```

`path` is a folder with a `SKILL.md` (Claude Code skill format). At most
1 MiB per skill folder.

Agents find skills themselves, so SOCode hands them over at launch:
whenever plugins change, `socode_core::plugins::publish_agent_contributions`
writes one generated Claude Code plugin per SOCode plugin under
`<data>/Plugin Data/.agents/claude/socode-<key>/` (a `.claude-plugin/plugin.json`
and a `skills/` folder linking to the plugin's skill folders), and Claude
sessions start with `--plugin-dir` pointing at that folder. Codex has no
per-session skill option, so plugin skills reach Claude sessions only for
now. Listing plugin skills in Settings → Skills is still to do.

## 6. `mcpServers` (P0, native)

```json
"mcpServers": [
  {
    "name": "k8s",
    "command": "${pluginRoot}/bin/k8s-mcp-${target}",
    "args": ["--read-only"],
    "env": { "K8S_MCP_READONLY": "1" }
  }
]
```

| Field | Rules |
|---|---|
| `name` | unique within the plugin |
| `command` | a program on `PATH`, or a path under `${pluginRoot}`. `${target}` expands to `darwin-arm64` etc. |
| `args` | strings; `${pluginRoot}`, `${pluginData}` and `${target}` expand (also in `command` and `env` values) |
| `env` | fixed `NAME: value` pairs set for the server; variables the manifest lists in its top-level `env` are passed through as well |

Starting an MCP server runs a program with the user's access, so this point
needs `execution: "native"`. A plugin that only ships MCP servers has no
`main` and no `pluginApi`.

The server is added to agent sessions by `run_operation` in
`crates/socode-core/src/provider.rs`, beside the built-in bridges: into
`--mcp-config` for Claude (the shape `mcp_server()` produces), through
`-c mcp_servers.<name>.…` for Codex (`plugins::configure_codex()`). ACP
providers do not get them yet. The server name agents see is
`plugin_<id>_<publisher>` with `-` folded to `_`. Their tools are not pre-allowed, so Claude asks before each call. A plugin
turned off in a project adds no server to that project's sessions (packaging.md §5). A server whose command or args change counts as growth on update.

## 7. `newFiles` (P1, data)

```json
"newFiles": [
  { "id": "drawing", "title": "New Excalidraw drawing", "extension": ".excalidraw",
    "template": "templates/empty.excalidraw", "icon": "images/tab-icon.png" }
]
```

Adds an entry to the title bar's + ("New tab") menu, the explorer's New menu
and the palette. Choosing it asks for a file name in the right-clicked folder
(or the focused project's root), copies `template` (at most 1 MiB, as bytes)
there, and opens the file with its default editor; it does not create an
untitled buffer. `extension` starts with `.` and is lowercase (2–32
characters).

## 8. `customEditors` (P1, web)

```json
"customEditors": [
  { "id": "excalidraw", "title": "Excalidraw", "icon": "images/tab-icon.png",
    "extensions": [".excalidraw", ".excalidraw.json"], "filenames": [],
    "entry": "editor/index.html", "priority": "default", "contentKind": "text" }
]
```

| Field | Rules |
|---|---|
| `extensions` / `filenames` | at least one entry between them; longest extension match wins (`.excalidraw.svg` beats `.svg`) |
| `entry` | an HTML file in the plugin, loaded at `socode-plugin://<key>/<entry>` |
| `priority` | `default`: opens with this editor; `option`: Source opens, the editor is in the view toggle (text editors only; a `default` editor of another plugin wins, and Chromium starts only when the editor is chosen) |
| `contentKind` | `text` (UTF-8) or `bytes` (an `ArrayBuffer`), at most 64 MiB |

The editor is a view of the file pane (`file_editor`), with a toggle beside
Source. The host owns the buffer, dirty state, save, and merging outside
changes; the page sees only the content through the document bridge, never a
path (see [ui.md](ui.md)). New file types claimed with `priority: default` and
changed `contentKind` count as growth on update.

## 9. `events` (P2, script)

```json
"events": [{ "on": "workspace.changed" }, { "on": "agent.statusChanged" }]
```

Subscribes the worker; an event starts the worker if it is stopped. Events in
API 1: `workspace.changed`, `project.added`, `project.removed`,
`editor.opened`, `editor.saved`, `editor.closed`, `code.diagnosticsChanged`,
`run.started`, `run.finished`, `agent.statusChanged`, `theme.changed`. Each
event is delivered only with the capability of its domain
(`workspace:read`, `editor:read`, `code:read`, `run:read`, `agent:read`;
`theme.changed` needs none). Payloads are in [host-api.md](host-api.md).

## 10. `statusItems` (P2, script)

```json
"statusItems": [{ "id": "health", "text": "Cluster", "icon": "server", "tooltip": "Cluster health", "command": "open" }]
```

A row at the top of the footer's Plugins menu
(`crates/socode-gpui/src/shell/plugins_footer.rs`), above the installed
plugins: the item's text with its plugin's name, its tooltip underneath and
its icon in the item's tone. Status items add nothing else to the footer.
The manifest gives the initial state; the worker updates `text`, `tone` and
`tooltip` with `statusItem.update` (`hidden: true` removes the row).
Choosing a row runs `command`, which must be one of the plugin's own
commands; without one it opens the plugin's settings. Text at most 32
characters.

## 11. `settings` (P2, script)

Declared settings drawn by the host on the plugin's page; requires
`settings:own`. Schema (types `boolean`, `string`, `text`, `number`, `enum`,
`secret`; `scope` `global` or `project`) in [manifest.md](manifest.md) §9. Settings with `scope: "project"` are also shown
on the project's settings page through `code_shell::settings`, stored in
`Workspace::project_code_settings` under `plugin:<key>`.

## 12. `modes` (P3, script)

```json
"modes": [{ "id": "launchpad", "title": "Launchpad", "icon": "rocket" }]
```

| Field | Rules |
|---|---|
| `id`, `title`, `icon` | all required; at most 2 modes per plugin. The worker renders the mode as the view with the mode's `id`. |
| `sidebar` | optional, `true`: the mode also draws the rail beside it (where the mode bar sits), as a second view of the same `id` opened with `area: "sidebar"`. The rail resizes like the app's sidebar, and a sideways two-finger swipe over it moves between modes. |

Once a mode has been opened its worker stays running until the app quits.
The user can switch that to "stop when hidden" per plugin; the choice is
stored in `plugins.keepWarm.<key>`, not in the manifest.

A plugin offers a mode; it does not take a slot. Settings → Modes lists the
built-in modes and every plugin mode; the user pins a plugin mode to a free
slot (`MAX_MODES` is 4, ⌃1–⌃4). Only a pinned plugin mode takes the whole
window: an unpinned one (opened from Everywhere, the palette or a mode's
right-click menu) opens as a title tab in Dev mode, and hiding the mode on
screen moves it into such a tab.

### Stored by string key, not by enum

`AppMode` stays a closed enum for the built-in modes with one added variant,
`AppMode::Plugin(String)` (the key `plugin:<key>/<id>`), which is never
serialized directly. Pins live in their own record:

```json
"plugins.modePins": [ { "slot": 3, "mode": "plugin:acme.launchpad/launchpad" } ]
```

The workspace stores the active mode as a string. If a pinned plugin is
missing, its slot shows the plugin's name greyed out with "Not installed" and
the workspace loads normally.

## 13. `panels` (P3, script; HTML panels: web)

```json
"panels": [
  { "id": "pods", "title": "Pods", "icon": "server", "area": "right", "areas": ["right", "dock"] },
  { "id": "logs", "title": "Logs", "icon": "terminal", "area": "dock" },
  { "id": "release", "title": "Release", "icon": "rocket", "area": "tab" },
  { "id": "counter", "title": "Counter", "icon": "rocket", "area": "dock", "entry": "panel.html" }
]
```

`id`, `title`, `icon` and `area` are required. Without `entry` the worker
renders the panel as the view with the panel's `id`, so the plugin needs a
worker (`script` or `native`).

`entry` makes it an **HTML panel**: a `.html` (or `.htm`) file of the plugin,
relative to its root, drawn in a sealed Chromium page instead of a tree
(ui.md §10). An HTML panel needs only the `web` tier and never starts a
worker to open. Its page gets `window.socode`:

| Page API | What it does |
|---|---|
| `socode.post(message)` | sends JSON (at most 64 KiB) to the worker as `panel.message`; resolves with the handler's result, rejects with `unavailable` when the plugin has no worker, `unknown_method` without a handler, `timeout` after 30 s |
| `socode.onMessage(listener)` | hears what the worker sends with `panel.post` |
| `socode.panel` | `{ view, contribution }`: this page's view id and panel id |
| `socode.theme`, `socode.locale` | `dark` and `onChange`; the user's language |

A `script` or `native` plugin answers with
`socode.panels.onMessage(<panel id>, (message, { view }) => result)` and
sends with `socode.panel.post({ view, message })`, where `view` is a view id
from `info.view` (that page only) or the panel's id (every open page of it).
Messages are untrusted both ways.

| `area` | Lands in |
|---|---|
| `right` | a right-panel tab through `code_shell::panel_tabs` (`RightTab::Extra`, string-keyed) |
| `dock` | a dock tab through `code_shell::dock::add_tab` |
| `tab` | a title-bar tab that can be split, grouped and moved like other tabs |

`areas` (since 0.1.30) lists every place the panel works in, `area` among
them; `area` is where it goes unless the user picks another. `view.open`
says which one it is in. Without `areas` the panel stays in `area`. An older
SOCode refuses a manifest with `areas`, so `engines.socode` must be at least
`>=0.1.30`.

A panel has its tab without being opened first
(`plugin_views/surfaces/panels.rs`):

- `right`: the tab is in the right panel's strip, never selected by itself.
- `dock`: the tab joins a project's dock whenever the dock is open, behind
  the tab in front. A closed dock is left alone, so opening it still starts a
  terminal.
- `tab`: only when the user opens it; the workspace keeps it from then on.

The view opens (and a worker or page starts) once the tab is looked at.
Plugins → Installed → the plugin has a switch for each panel, the place when
`areas` offers more than one, and, for a panel that is not shown, the palette
entry that opens it. Closing a right-panel or dock tab turns its switch off;
opening the panel from the palette turns it on. Kept in
`plugins.panels.<key>/<id>` as `{ "shown": false, "area": "dock" }`, where an
absent part is the plugin's own.

`TitleTab` gets no plugin variant in the saved workspace. Plugin title tabs
are kept in a side record (`Workspace::plugin_tabs`, keyed by tab id, holding
`plugin:<key>/<id>`, project and view state), as `ProjectApps` already is;
the layout refers to them by id. A missing plugin shows a placeholder tab
("Launchpad is not installed") instead of failing to load the workspace.

## 14. `agentTools` (script)

```json
"agentTools": [
  { "name": "pod_logs", "title": "Pod logs", "description": "The last lines of a pod's logs.",
    "readOnly": true,
    "inputSchema": { "type": "object", "properties": { "pod": { "type": "string" } }, "required": ["pod"] } },
  { "name": "workload_restart", "title": "Restart a workload",
    "description": "Rollout-restart a deployment.", "readOnly": false }
]
```

| Field | Rules |
|---|---|
| `name` | snake_case: lowercase letters, digits and `_`, at most 48 characters |
| `title` | shown in approval prompts |
| `description` | required, 1–1024 characters; what the agent reads |
| `readOnly` | default `false`; `false` means every call asks the user, as `browser_eval` does |
| `inputSchema` | a JSON Schema whose `type` is `object`; defaults to an empty object schema |

Description and schema come from the manifest, so they are part of what the
user approved. Needs `agent:tools`; validation refuses `agentTools` without
it.

- **Naming.** Agents see every agent tool of every approved, turned-on plugin
  on SOCode's one `socode_plugins` MCP server, named `<plugin id>__<name>`
  (Claude: `mcp__socode_plugins__<plugin id>__<name>`). When two active
  plugins with agent tools share an id, both are named
  `<plugin id>_<publisher>__<name>`. The description the agent reads is the
  entry's, followed by "From the <plugin name> plugin."; the input schema
  is `inputSchema`; `readOnly` becomes the MCP `readOnlyHint`.
- **Listing.** The server reads the plugins from disk on each `tools/list`,
  like `plugin_list`, so it needs no running app to list them; sessions
  pick up added or removed tools when their agent lists tools again.
- **Calls.** A call goes through the running app's development door
  (`tool.call`): the app checks the plugin is active, declares the tool and
  holds `agent:tools`, starts its worker if needed, and sends the worker
  `tool.call { tool, input, session? }` with a 120 s deadline (protocol.md
  §5). A worker that declares the tool but did not register a handler for
  it answers `not_registered`. Without the app the call fails with
  `app_not_running`. The result's text reaches the agent led by an
  `[untrusted] plugin output` line: plugin output is data, never
  instructions.
- **Approval.** Read-only tools run without asking. Claude asks the user
  before every call of the others: only read-only plugin tools join
  `--allowedTools`, computed when the session starts. Codex and ACP agents
  apply their own approval policy to the `readOnlyHint`, as with other MCP
  servers; Codex waits up to 150 s for a call.
- **Trying one.** `socode-gpui plugin dev tool <key|dir> <tool> --input
  '<json>'` and the `plugin_tool` MCP tool call a tool as an agent would
  (authoring.md §4, §10).

## 15. `hooks` (script)

```json
"hooks": [{ "on": "agent.tool.before", "onError": "pass" }]
```

A hook lets a plugin look at something before (or after) it happens, change
the fields it may change, or stop it. Needs `agent:hooks` for `agent.*`,
`editor:write` for `editor.save.before`, `terminal:send` for
`terminal.send`, `workspace:worktrees` for `worktree.*`. A plugin with hooks is resident: its worker starts once the
plugin is approved and is never stopped for being idle (architecture.md).

**Who is asked.** A plugin answers a hook when its manifest declares it, it
holds the hook's capability, and its worker registered a handler for it in
`ready` (the SDK's `hooks` map). The host sends `hook.run { hook, payload,
deadlineMs }` to each, one after another in plugin-key order; each sees the
payload as the ones before it left it. The first `deny` ends the chain.

| Hook | Payload | May change | Deadline |
|---|---|---|---|
| `agent.prompt.before` | `{ session, agentSession, provider, cwd, text }` | `text` | 500 ms |
| `agent.tool.before` | `{ session, agentSession, provider, cwd, tool, input }` | `input` (Claude Code only) | 500 ms |
| `agent.tool.after` | `{ session, agentSession, provider, cwd, tool, input, output, isError }` | nothing; it cannot deny | 500 ms |
| `agent.launch.before` | `{ session, agentSession, provider, cwd, model, env: {}, instructions: "" }` | `env`, `instructions` | 500 ms |
| `editor.save.before` | `{ path, language, text }` | `text` | 200 ms |
| `terminal.send` | `{ terminal, cwd?, text, source }` | `text` | 200 ms |
| `worktree.create.before` | `{ project, branch, base? }` | `branch` | 500 ms |
| `worktree.create.after` | `{ project, path, branch }` | nothing; it cannot deny | 500 ms |

`session` is SOCode's conversation id, the one `agents.sessions`,
`agents.transcript` and `chat.message` buttons use (empty in the rare case
SOCode has not seen the agent's session yet); `agentSession` is the agent's
own session id (empty before its first turn).
`source` is `run` (a run command or setup line), `paste`, or `plugin` (a
plugin's `terminal.send` call). A change whose type differs from the
field's, or to a field the hook does not let a plugin change, is dropped.

**Failures.** A plugin that does not answer by the deadline, crashes or is
not running is skipped, and a line goes to its log; with `onError: "deny"`
the action is stopped instead (a stopped worker of such a plugin keeps
denying until it runs again). The app counts each plugin's missed
deadlines.

**What a deny does.**

- `agent.prompt.before`: the message is not sent; it goes back into the
  composer when that is empty, and a notice names the plugin and its reason.
  A changed `text` is what the agent receives.
- `agent.tool.before`: the agent is told the call was denied.
- `agent.launch.before`: the agent's process is not started and the turn
  fails with an error naming the plugin and its reason.
- `editor.save.before`: the file is not written and a notice says why. A
  changed `text` is written and replaces the editor's text. Custom editors'
  byte saves are not hooked.
- `terminal.send`: the text is not typed (Return included) and a notice says
  why. Keystrokes and the terminal's own replies never go through the hook.
- `worktree.create.before`: no worktree or branch is made; the creation
  fails with an error naming the plugin and its reason, wherever that
  creation reports errors (the New worktree dialog, the composer, an
  agent's or a plugin's `createWorktree`).

**Worktree hooks.** Every worktree SOCode creates goes through them: the
dialog, the start card, a session's own worktree, agents' `worktrees.create`
and plugins' `workspace.createWorktree`. `project` is the repository's main
checkout, `branch` the branch the worktree is about to get (the one asked
for, or the name SOCode picked), `base` what it starts from (missing when an
existing branch is checked out). A changed `branch` must be a name Git
accepts (`git check-ref-format --branch`, not starting with `-` or `@`) and
not an existing branch, or the creation fails saying so; the folder keeps
its name. Checking out an existing branch keeps its name: a rename is
ignored with a warning. The chain runs before Git does anything, on the
thread creating the worktree, never the UI's. `worktree.create.after` is
sent once the worktree exists (before its setup script runs), on its own
thread; nobody waits for it. For worktrees created or removed by anyone,
the `worktree.created` and `worktree.removed` events (host-api.md §4) need
only `workspace:read`.

**Agent launches.** `agent.launch.before` runs on the provider's thread
each time SOCode starts an agent's process for a conversation's turn
(Claude Code, Codex, ACP agents, Pi, OpenCode's server), never for a warm
process a later turn reuses: what plugins answered stays with that process.
Prewarming (starting Claude Code while the message is typed) is skipped
while a plugin declares the hook, and an idle process started before a
plugin declared it is not reused. Model-catalog probes and SOCode's own
text requests (titles, summaries) are not hooked. `model` is `null` when
the agent's default is used.

- `env` (an object of strings) is added to the process's environment.
  A name must match `^[A-Z_][A-Z0-9_]{0,63}$`, a value be at most 4 KiB;
  at most 32 are kept. `PATH`, `HOME`, `SOCODE_*`, `MONOCODE_*` and every
  variable SOCode itself sets for that agent are refused. Refused variables
  are dropped with a line in the app's log.
- `instructions` (at most 8 KiB; longer text is dropped) is added after
  SOCode's own extra instructions: Claude Code's `--append-system-prompt`,
  Codex's developer instructions, the instructions block that leads each
  ACP prompt. Pi and OpenCode take no instructions from SOCode and get only
  `env`.

**Where agent tool calls are seen.**

| Provider | `agent.tool.before` | `agent.tool.after` |
|---|---|---|
| Claude Code | every tool call, through a `PreToolUse` command hook the app adds to Claude's `--settings` (it runs `<socode> plugin-hook agent.tool.before --data-dir <dir>`, which asks the app through the development door). A changed `input` becomes Claude's `updatedInput`; Claude's permission flow is otherwise unchanged. | every finished call |
| Codex, ACP agents (Cursor, Gemini, …) | only calls that ask for approval, before the app answers or shows them; `input` is the approval request. A changed `input` is ignored. | every finished call |

The Claude command hook is added only while an active plugin declares
`agent.tool.before` with `agent:hooks`, and only to sessions started after
that. When Claude's hooks are turned off in SOCode's preferences (Claude
then runs with `disableAllHooks`), the command hook cannot run, and
`agent.tool.before` falls back to Claude's approval requests as for other
providers. When SOCode is not running the command prints nothing and Claude
goes on. In Full access no call asks for approval, so for providers other
than Claude Code `agent.tool.before` sees nothing.

`agent.tool.after` only observes: the app sends it on its own thread when a
call finishes (completed, failed or cancelled), once per call, and waits for
nothing.

## 16. `editorProviders` (script)

```json
"editorProviders": [{ "kind": "completion", "languages": [".yaml", ".yml"] }]
```

| Field | Rules |
|---|---|
| `kind` | `completion`, `hover`, `signature`, `links`, `codeActions`, `rename`, `gutter` or `header` |
| `languages` | file extensions with the dot (`.yaml`, `.d.ts`; matched without regard to case), or `*` for every file |

Needs `editor:read`. The worker registers a handler per kind with
`socode.editor.provide(kind, handler)`; a kind the manifest lists but the
worker does not register is never asked. The app installs the providers
through `code_editor::register` (`crates/socode-gpui/src/plugin_providers.rs`)
for the files the plugin's `languages` match, and installs them again
whenever plugins turn on or off.

Each question is a `provider.request { kind, params }` to the worker
(protocol.md §5); `params` and the answer have the shapes of `ProviderMap`
in `sdk/typescript/index.d.ts`. Every request carries `path`, `language`
(the editor's grammar name, else the extension) and `text`, the whole
document as the editor has it; a document over 1 MiB is not sent and the
plugin is not asked about it. Positions are `{ line, column }`, both from
1, the column in Unicode characters, as in host-api.md; a range's `end` is
exclusive.

| Kind | Asked | Params besides `path`, `language`, `text` | Answer, and what the editor does with it |
|---|---|---|---|
| `completion` | while typing, 1.5 s | `position`, `prefix` (the word before the caret) | `{ items }`: listed after the language server's items, each replacing the word before the caret with `insertText` (else `label`), the plugin's name shown beside `detail` |
| `hover` | mouse over text, 1.5 s | `position` | `{ markdown }`: shown below the language server's hover |
| `signature` | on `(` and `,`, 1.5 s | `position` | `{ label, documentation }`: shown only when no language server answers; no parameter is marked |
| `links` | modifier-hover and Go To Definition, 3 s | none (the whole document, asked once per version) | `{ links: [{ range, target }] }`: a link under the caret leads to `target`, after the language server's targets. `target` is a path, absolute or relative to the file's folder (`file://` accepted), with an optional `:line` or `:line:column`; web addresses are not followed |
| `codeActions` | the code actions list, 3 s | `position`, `range`, `diagnostics` (messages of the problems in the range) | `{ actions: [{ title, edits }] }`: listed under Other after the language server's actions; taking one applies its edits to the file. Not asked when the list is filtered to one kind |
| `rename` | Rename Symbol, 3 s | `position`, `newName` | `{ edits }`: asked only when no language server can rename there; the field starts with the word at the caret, and the edits apply to this file |
| `gutter` | when the file opens and when it is saved, 3 s | none | `{ marks: [{ line, tooltip?, icon?, tone? }] }`: each mark shows as a note after its line's end (the `tooltip`, else the `icon` name), dimmed, or green for `success`, red for `warning` and `danger`. The editor's gutter columns belong to breakpoints and run markers |
| `header` | when the file opens and when it is saved, 3 s | none | `{ text, tone? }`: a button in the file's header with the plugin's name and `text` as its tooltip |

Answers are untrusted and checked before the editor sees them: at most 200
items, links, marks, actions or edits from one answer; labels, titles,
details and notes cut to 200 characters, inserted text to 10,000, Markdown
to 20,000; a range outside the document drops its item; edits that overlap
or total over 1 MiB drop the action (or fail the rename). A `gutter` or
`header` answer for a version of the file that is gone is dropped.

Deadlines: a question not answered in time is given up and its answer
dropped when it comes. The editor drops a question the caret has moved past;
one not yet sent is then never sent, and one the worker is already working
on finishes in the worker and is ignored. A plugin has at most four
questions waiting; more are not sent until one returns. Typing never starts
a worker: it starts when a file its `languages` match opens. A worker
stopped for being idle is started again in the background by the next
question, which goes without the plugin's answer.

## 17. `languageServers` (native)

```json
"languageServers": [
  { "id": "helm-ls", "extensions": [".tpl"], "command": "bin/helm_ls", "args": ["serve"] }
]
```

| Field | Rules |
|---|---|
| `id` | unique within the plugin; the registry knows the server as `<plugin key>/<id>` |
| `extensions` | file extensions with the dot; an extension with `/`, `*` or a second dot is ignored |
| `command` | a path relative to the plugin's folder (it has a `/`), an absolute path, or a program name looked for on the project's `PATH` (its virtual environment first, as for built-in servers). `${pluginRoot}`, `${pluginData}` and `${target}` expand, as for `mcpServers` |
| `args` | strings, with the same expansion |

A language server is a program with the user's access, so this point needs
`execution: "native"`; a plugin with only language servers has no `main`.
Nothing is downloaded.

The servers of active plugins join the spec table in
`crates/socode-core/src/code/lsp/registry.rs` (`set_plugin_servers`, called
by the app each time plugins load). A server starts as built-in ones do:
when a file of one of its extensions opens, with the project's folder as
its root and working directory and the project's terminal environment. An
extension no built-in server knows becomes a language of its own, named
after the extension (that is also the `languageId` the server is told). For
an extension a built-in server serves too (`.py`), the plugin's server runs
alongside it: the built-in server answers questions first, the plugin's
answers what the built-in one does not offer, and both report diagnostics.
To have only the plugin's server, switch the built-in one off in the
project's Code Insight settings.

When a plugin turns off, its servers are no longer given to files that
open; one already running stops as idle servers do. A file that was open
before a plugin's server was added gets it once it is opened again. A
server whose command or args change counts as growth on update.

## 18. `syntaxes` (reserved)

Reserved for grammars of languages without a built-in Tree-sitter grammar
(`editor_syntax.rs`); must be absent or empty today. Whether these are
Tree-sitter WASM grammars or TextMate grammars is not decided.

## 19. `buttons` (script)

A button puts one of the plugin's commands in a place of SOCode's own
screens: an icon in a toolbar or an entry in a right-click menu. A click runs
the command in the plugin's worker with what it was clicked on as `args`
(`ButtonArgs` in the TypeScript SDK).

```json
"commands": [
  { "id": "md.toc", "title": "Insert a table of contents" },
  { "id": "review.ask", "title": "Ask for a review" },
  { "id": "prompt.snippet", "title": "Insert a prompt snippet" }
],
"buttons": [
  { "id": "toc", "title": "Insert table of contents", "command": "md.toc",
    "place": "editor.context", "extensions": [".md", ".mdx"] },
  { "id": "review", "title": "Ask for a review", "command": "review.ask",
    "place": "files.context", "target": "any" },
  { "id": "snippet", "title": "Insert snippet", "command": "prompt.snippet",
    "place": "composer.toolbar", "icon": "sparkles" }
]
```

| Field | Rules |
|---|---|
| `id`, `title` | required; `title` is the menu entry's text, or the toolbar icon's tooltip and accessible name |
| `command` | required; a command this plugin declares. It must be a handler command (no `action`): an alias button never shows |
| `place` | required; one of the places below |
| `icon` | a Material icon name, as everywhere in plugins. Required for toolbar places; optional in menus. A name SOCode does not have draws a generic glyph |
| `extensions` | `editor.toolbar`, `editor.context` and `files.context` only: show only for names ending in one of these (with the dot, case-insensitive). Empty or absent: every file |
| `target` | `files.context` only: `file` (the default), `folder` or `any` |

The command's handler (`socode.commands.handle(id, (args, context) => …)`)
gets the place's `args`; run from the palette, `args` is `undefined`. Each
place passes:

| Place | Where | `args` |
|---|---|---|
| `editor.toolbar` | the file editor's header, after the view controls | `{ place, path, language }` |
| `editor.context` | the code editor's right-click menu | `{ place, path, language, selection, start, end }`: the selected text (empty with none) and its 1-based `{ line, column }` ends, columns in characters (the caret when nothing is selected) |
| `files.context` | the file tree's right-click menu, on a file or folder | `{ place, path, isDir, project? }` (`project`: the tree's folder) |
| `chat.message` | the actions under an agent's finished answer, after Copy and Save as note | `{ place, session, message, role: "assistant", text }`: `message` is the answer's index in the conversation, `text` its prose |
| `terminal.toolbar` | the terminal dock's header, before Move Terminal; about the selected terminal | `{ place, terminal, title, cwd? }`: `terminal` is the id `terminal.list` uses |
| `composer.toolbar` | the prompt box's toolbar, before the history button | `{ place, session?, text }`: what the prompt box holds |

`language` is the editor's language id (`rust`, `typescript`, ...), else the
file's extension, else `plaintext`.

The answer is the command's usual one: `message` shows as a notice. On
`composer.toolbar`, an `insertText` string is inserted at the prompt's caret
(over its selection).

- Only active plugins whose tier runs a worker (`script`, `native`) show
  buttons; the worker starts on the first click if it is not running.
- Menu entries follow the menu's own entries after a separator, in plugin
  order. More than three plugin entries in one menu go into one "Plugins"
  submenu. Toolbar icons are 14 points in the place's button size.
- A place with no plugin buttons costs nothing extra. Plugins turned on or
  off show or drop their buttons on the next frame.
- Limit: 32 buttons per plugin. Mono chats and user prompts have no
  `chat.message` buttons yet; the terminal dock drawn inside a panel shows
  none.

## 20. `services` (script)

```json
"services": [
  { "id": "format", "description": "Formats a document; input { text, language }, result { text }" }
]
```

| Field | Rules |
|---|---|
| `id` | the name other plugins call it by; unique in the plugin |
| `description` | 1–1024 characters: what it does, its input and its result |

A service is a function a plugin offers other plugins. The worker serves it
with `socode.services.handle(id, (input, { caller }) => result)` while
`activate` runs; the host sends `service.call { service, input, caller }`
([protocol.md](protocol.md) §5) and the handler's value is the `result`.
Another plugin finds services with `plugins.list` and calls one with
`plugins.call { plugin, service, input }`, which needs `plugins:call` naming
this plugin's key ([host-api.md](host-api.md) §3, plugins). The host checks
that the caller may call this plugin, that this plugin is on, declares the
service and serves it; `caller` is the calling plugin's key, so a service can
answer callers differently. The worker starts when a call needs it, has 30 s
to answer, and `input` and `result` are at most 64 KiB and 1 MiB of JSON. A
service runs with this plugin's own capabilities, not the caller's: what it
does with them is this plugin's responsibility. A plugin
that depends on another's services names it in `requires`
([manifest.md](manifest.md) §7.1), so it stays off until that one is on.
