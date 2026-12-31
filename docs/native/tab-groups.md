# Tab groups

The native workspace has one tab layer. A project's checkout (its *scope*:
project + worktree) shows one split layout; every split region is a **tab
group** with its own strip. There is no title-bar tab strip, no pinned deck
and no second strip inside a pane: a file, diff or commit is a tab like a
chat, a terminal or a browser page.

```
scope (project + worktree)
└── one title tab: a split tree (PaneNode)
    └── leaf = the visible tab of one group
        group = ordered tabs: chat · file · diff · commit · terminal · browser · Mono · view
```

## Model (`workspace.rs`)

The split tree stays the source of truth for what is on screen: **every leaf
of a `PaneNode` is the visible tab of a group**; the group adds the hidden
tabs stacked under it.

- `Workspace::groups: Vec<TabGroup>`, `TabGroup { tabs, pinned, preview, mru }`
  (`mru` is not saved). Tabs are pane ids: sessions are positive; file,
  terminal, browser, Mono and view panes are negative (`next_pane_id`).
- A group has no id. It is found through any member (`group_of`,
  `group_tabs`, `visible_of`); a leaf without a group is a group of one
  (`normalize_groups`).
- Switching a tab replaces the leaf (`show` → `PaneNode::replace_leaf`), so
  surfaces, drop hints, pane motion and focus keep reading "leaf = pane on
  screen".
- `take_out` understands groups: a hidden tab leaves its group; a visible one
  is replaced by the group's most recently used tab; only a group's last tab
  removes the leaf (the split collapses with pane motion). `close_pane`,
  `close_in_group`, `place`, `split` and `add_to_group` build on it.
- `tab_of` resolves hidden tabs through their group, and `open_sessions`
  includes them, so "is it open" checks keep their meaning.
- **One title tab per scope.** `tabs`/`layouts` stay the per-scope container,
  but whatever opens in a scope that already has one joins a group there.
  `merge_scope_tabs` folds extra title tabs of a scope into its focused group
  (migration and safety net).
- **Files are panes.** Every open file, diff or commit is its own file pane
  (`review_owners: pane → owner session`, a `ReviewState` with one
  `ReviewTab`). Terminal and browser panes record an owner too. The owner is
  only the chat that opened it: it gives the pane its project.
- **Views are panes.** Inbox, Notes, Automations, Database, API and Search are
  `view_panes` (scoped by `view_scopes`); Monos are `mono_panes`. Each is a
  singleton per scope (`shell/view_panes.rs`).

## Opening (`shell/tab_router.rs`)

`open_in_workspace` (sessions, panes) and `open_review_tab` (files, diffs,
commits) decide dedup and placement:

1. **Dedup per scope.** Something already a tab of the scope (a session, a
   file pane whose tab is `ReviewTab::same_tab`, a Mono, a view) is shown and
   flashed. A file pane closed with its tab but holding unsaved edits counts
   and comes back.
2. **Target group** (`spot`). An explicit group (a strip's `+`, a drop,
   Reopen) wins. Otherwise the focused group, except that files never cover a
   chat or terminal: they go to the group showing an editor, else one holding
   one, else a new group split to the right of the focused one. In Dev mode a
   new browser page splits to the right while the title tab has a single pane,
   and once it has more joins the group right of the focused one (the focused
   one when nothing is right of it), from a strip's `+` too; a page's popups stay in their
   opener's group. A page an agent opens waits hidden in its chat's group and
   follows the same rule once the agent shows it. The scope's first tab starts its title tab.
3. **Preview.** A single click in the explorer, Changes, search results or
   history opens a *preview* (`OpenIn::PREVIEW`, italic title). The group's
   next preview replaces it in place unless it has unsaved edits. Opening it
   for real, double-clicking its tab, editing it or its menu's Keep Open makes
   it permanent (`keep_preview`).
4. A new tab is inserted right after the group's visible tab; pinned tabs
   stay first.

## Strip (`shell/group_strip.rs`)

Each group draws one strip at its top in the title-tab plate style (`mark_tile`
session marks with their working animation, `tab_label`).

- Tabs: icon + title + close; a dirty dot for unsaved files; italic for a
  preview. Pinned tabs are icon-only plates at the start.
- Trailing `+` (New Session, New Terminal, New Browser, Open File…) opens in
  this group (a browser page: right of it, see Target group); `⋯` (Split Right, Split Down, Equalize Sizes, Close Group).
  Empty strip space drags the window; a double click there starts a session
  in this group.
- A session that began outside the app is opened by its id (a UUID) from the
  field above the composer's recent prompts, the clock beside Send
  (`conversation/resume_form.rs`, `shell/resume_session.rs`). The id is
  looked for among the sessions the project's Claude Code and Codex accounts
  and Antigravity keep on this computer, the chat's own provider first
  (`store/provider_session.rs`), and a chat of that provider starts whose
  first message continues the session. The transcript starts with the
  session's earlier messages, answers and tool calls, read from the
  provider's file, under the name the provider gave the session. A session
  of another checkout of the project starts its chat in that checkout; one of
  any other folder starts none and the field names the folder, as it does for
  an id that is not found and a thread Codex has archived. A session whose
  file does not say clearly which folder it is of is not refused: it starts
  where it was asked for. Closing the menu during the search gives it up. An
  id a session in the app already continues opens that session. The chat takes the place of a
  blank one it was asked for from.
- A Claude Code session can go on outside the app (Claude's desktop app, a
  terminal) while a chat continues it. What was said there is added at the
  chat's end when the chat is opened, within seconds while it is on screen,
  when the window comes back to the front and before each message of the chat
  is sent (`conversation/catch_up.rs`,
  `runtime.rs`), and the agent process kept warm for the chat is stopped, so
  the next answer knows of it ([warm agents](warm-agents.md)). A mark per chat
  says how much of the session's file it has
  (`store/claude_catch_up.rs`): the app's own turns are in that file too.
  A tool call that still runs elsewhere shows once it has its result.
  Nothing tells turns apart that are made elsewhere while the chat itself
  answers: those are not shown. A chat from before there were marks gets what
  is newer than its last change. Chats under Remote Control, and sessions of
  Codex and Antigravity, are not followed this way.
- A Claude Code session is also picked from a list: a project's All
  conversations… window (`archive_view.rs`) has, beside the shelves Active
  and Archived, a third one for one project, Claude Code. It lists the
  sessions the Claude Code of the project's account keeps for the project's
  checkouts that no session of the app continues yet, last written first, by
  the name Claude Code gave each (else the first line of its first prompt,
  else the start of its id); opening a row resumes that session as above. The
  list is read when the shelf is first shown, off the UI thread, and given up
  when the window closes: file names and times first, then the first and last
  64 KiB of each of the 200 most recent files
  (`store/claude_session/list.rs`). Files without a conversation of their own
  (empty, or a subagent's only) are left out, and so is a session whose lines
  say it ran in another folder that Claude Code keeps under the same name
  (`my_app` and `my-app`); resuming by id refuses that one too.
- The terminal key (⌘J) opens a terminal tab too. With Settings → Terminal →
  **New terminals open in** set to Terminal dock it toggles the dock instead
  (`Shell::terminal_in_title`) and the footer shows its Terminal button; the
  `+` row still adds a tab, without a key beside it, and terminals already
  open stay where they are.
- Tab menu: Close, Close Others, Close to the Right, Close All (all scoped to
  the group, pins kept), Pin/Unpin, Keep Open (previews), Split Right/Down,
  Send to Database (files), and for chats Rename, Copy Session ID, Archive,
  Delete.
- Strips along the window's top edge are the title bar (`strip_insets`): the
  navigation (traffic lights, sidebar toggle, visit arrows) and the corner
  controls float over the room the top-left and top-right strips leave. The
  separate title row comes back only where no strip can stand in for it
  (`strips_are_titlebar`): Settings, sleeping or empty projects, and a
  terminal dock beside or above the panes. App views, Search and Mono tabs
  are tabs like any other and keep the strips as the title bar: a focused
  Mono's overview controls (Overview, Sub-agents, Documents, Habits,
  Changes, Activity) take the corner in place of the project's panel tabs,
  over the header of the details panel they switch, and the corner's panel
  toggle shows and hides those details.
- The focused group's visible tab is highlighted; other groups' bodies are
  slightly dimmed.

## Drag and drop

- Within its strip a tab reorders with the tab shift motion (`tab_motion`).
- Over another strip: it joins there at the pointer.
- Over a pane body: the edge drop hints split; the centre moves the tab into
  that group. A group's only tab dropped on its own group does nothing.
- Sidebar sessions and dock terminals use the same targets. Explorer files
  join a strip, or the edges and middle of a non-chat pane; over a chat they
  stay attachments.
- A group left empty disappears and its neighbour grows.

## Windows (`shell/detached_window.rs`)

A chat, terminal, file, diff, commit, browser, Database or API tab can live in
a window of its own: drop it outside the window, or pick "Move to New Window"
from its menu. The window has a tab strip and the content, nothing else. The
other app views, Monos, plugin tabs and the emulator stay in the main window.

- The tab keeps its view, so a running agent, shell, unsaved text and a page's
  state go with it. It leaves the main window's groups: `Workspace::tab_of`
  answers only for the main window, `window_of` for detached ones and
  `is_open` for both.
- Tabs drag between the windows both ways and within a strip. The pointer is
  compared in one space for every display (`screens.rs`), because GPUI's
  window bounds are relative to the window's own display. Wayland does not
  let an application place its windows, so the compositor picks the spot.
- A tab dragged off its strip shows a faint page by the pointer, inside the
  window and past its edge, with what letting go would do ("Release to open in
  a new window"; "This tab stays in its window" for one that cannot leave). On
  macOS it is a window that ignores the mouse (`shell/drag_ghost.rs`); it is
  drawn when its words change and only moved in between. Elsewhere it is drawn
  in the window the drag started in.
- Closing the window, or "Move Back to Main Window", returns the tabs to
  their project. A tab's × and ⌘W close the tab, as in the main window; the
  window closes with its last tab. A detached chat closes without the archive
  question and follows the saved answer, if there is one.
- Opening something that is already detached brings its window forward. What a
  detached tab opens (a file from a chat, a popup from a page) opens in the
  main window. Switching projects leaves detached windows alone.
- The app has one Database view and one API view, which every project's tab of
  them shares, and two windows must never draw one view. While it is detached
  it is the app's only tab of its kind: the other projects' tabs of it close,
  and opening it from a project brings its window forward turned to that
  project.
- `windows` is saved with the workspace: tabs, the visible one and the bounds.
  A window whose display is gone opens on the primary one. Detached windows
  do not keep the app open; they close with the main window and come back at
  the next start.

The shell stays the owner of every tab. `sync_detached` hands each window a
`DetachedSnapshot` (the strip's faces and the visible tab's view) and only
when it differs. `DetachedRoot` must never read `Shell` while drawing: GPUI
would then redraw every window whenever the shell changes. Only the visible tab
is drawn, and only on change (`scripts/perf/README.md`, `SOCODE_PERF_DETACH`).

## Session panel (`shell/session_panel.rs`)

With **Settings → Chat → Open in a side panel** on (`session_side_panel`, off
by default) a chat's pane splits in two: the chat on the left and, on the
right, one place for two things, its side panel with tabs of its own or its
activity panel. Without the setting nothing here applies.

- **Two buttons, one place** (`shell/side_panel.rs`). At the right end of the
  chat's strip **Activity Panel** and **Side Panel** open and close the two; the
  open one is lit. Only one shows at a time:
  - Opening the activity panel closes the side panel, whose tabs stay. Opening
    the side panel, or anything that opens in it (a row, a diff, a page, a
    device), takes the activity panel's place.
  - Closing the side panel brings the activity panel back if it was open
    before. Closing the activity panel only closes it.
  - `SessionPanel::menu` stays set while the side panel covers the activity
    panel, and `Shell::session_menu_open` says whether it shows. A workspace
    saved with both open comes back with the side panel.
- **The project's tools are there too.** Explorer, History, Worktrees, Changes
  and the extra tabs open as tabs of the side panel, never in the app's right
  panel beside it, and stay until closed. They are the window's one
  `RightPanel`, drawn in the pane that `Workspace::tools_host` names: the one
  they were opened in while it is on screen, else the focused one. The open
  ones are saved (`Workspace::side_tools`). Every command and shortcut that
  opens a tool or toggles the right panel does it here.
- **The tool window bar is away** while the setting is on, whatever
  **Appearance → Tool windows** says; that choice is kept and counts again once
  the setting is off. The tools hidden from the bar and the Scratches choice
  count for the side panel; a right click on its strip or start view changes
  them.
- **A pane without a chat** (a file, a terminal, a page, a database) has only
  the Side Panel button, for the tools. Its width is the right panel's.
- Where no pane is on screen (nothing open yet, a sleeping project, a Mono in
  front) the app's right panel and its button work as they do without the
  setting, so the Explorer can always be reached.

- **What opens there.** A file, diff, commit, browser page or mobile emulator
  opened while a chat is the focused pane (a link in an answer, a tool row, the
  Changes card's Review, the Explorer, a new browser page) becomes a tab of that
  chat's panel instead of a tab of a group (`Shell::panel_host`, asked by
  `place_new_tab`, `place_emulator_pane` and `open_review_tab`). An open that
  names a group (a drop, Reopen Closed Tab) and anything opened while a file,
  terminal or page is the focused pane go where they always did. Terminals,
  Monos and the app views stay tabs of groups. Opening something that is
  already a tab of a group shows that tab; a file open in another chat's panel
  comes over to this one. A worktree has one emulator: while it is open
  anywhere, in another chat's panel too, it is shown there. With the emulator
  set to open in a separate window it never joins a panel.
- **One panel per chat.** `Workspace::session_panels` keeps, by chat, the
  panel's tabs, the one shown, its share of the pane's width, whether it is
  hidden or expanded, its preview tab and whether the activity panel is open. A
  panel is a third place a tab can be, after the main layout and a detached
  window: `tab_of` answers for neither, `panel_of` names the chat, and
  `is_open` and `open_sessions` count all three. Showing another chat in the
  group shows that chat's panel; closing a chat's tab keeps its panel for the
  next time it opens. The panels are saved with the workspace and restored
  (`restore_panels` drops tabs that are gone or open elsewhere).
- **The strip.** `+`, then the tabs with icon, title (`Shell::tab_face`) and
  close: the chat's own, then the tools; the preview tab in italics, kept by a
  double click. At the right: Move to Tab (the shown tab becomes a tab of the
  chat's group; not for a tool) and Expand Panel / Restore Panel (the panel
  takes the whole pane). Closing the last tab closes the panel.
- **The start view.** Opened with no tabs, the panel lists what it can open:
  Changes with its totals, Browser, Explorer, Terminal (the terminal dock),
  History, Worktrees, Artifacts (the newest artifact the chat published, with
  several a menu of them, newest first; without one the chat's newest output,
  and no row when it has none), Emulator (the open device's name) and the extra tabs. `+` offers the
  same rows (`Shell::side_rows`). A shortcut shows only when the keymap has
  one. In a narrow panel the detail is shortened first, then the shortcut goes;
  the name is never cut. The arrow keys, Return and Space work in it.
- **Artifacts** (`artifact.rs`, `shell/artifacts.rs`). An artifact the chat
  published opens as a tab of its own, drawn from the local file the `Artifact`
  call named, and never as a claude.ai page: from Outputs, the start view, `+`,
  the call's row in the chat and its link there. One artifact, by its address,
  keeps one tab; published again, the open tab shows the new version. The tab
  has the page's `<title>`, else the file's name, and a slim header: Reload,
  View Source, Copy Link and Open on claude.ai (the default browser). A
  claude.ai link the chat did not publish is an ordinary link. Markdown is
  drawn as in the editor's preview. An HTML page, often a fragment, gets the
  skeleton the publisher adds (doctype, charset, viewport, light or dark) when
  it is drawn; the file is not changed. When the file is gone, or is of another
  kind, the tab says so and offers Open on claude.ai. A page that uses
  `window.claude` is drawn with a line saying that parts of it only work there.
- **What an artifact's page can reach.** It is untrusted: a WebKit view with a
  store of its own in memory (`browser/webkit.rs`, `IsolatedPage`), the page in
  a sandboxed frame without an origin. It has no local files, cookies, storage,
  sign-in or way to call SOCode. Its content policy is close to claude.ai's:
  scripts and styles from the six hosts claude.ai allows, fonts from Google
  Fonts, images and media only from inside the page, and no `fetch`. A link
  the user clicks opens where links open; the page cannot follow one by itself.
  On macOS only: elsewhere an HTML artifact offers Open on claude.ai.
- **Widths.** The divider drags; a double click on it restores the default
  share. The chat keeps at least 360 points and the panel 320. In a pane
  without room for both, the panel covers the chat until it is closed;
  writing to the chat from elsewhere (Add to Chat, a composer focus) brings
  the chat back.
- **Focus.** The chat stays the active pane (`Workspace::active`) while its
  panel is used; `Shell::panel_focus` says the keyboard is in the panel, and
  `Shell::focused_pane` gives the tab that has it. ⌘W closes the panel's tab
  then, an unsaved file asks as in a group, and the page and editor keys
  (address, find, zoom, save) reach the panel's tab.
- **Agents.** A page or emulator an agent opens (`browser_tab_open`, a popup of
  a page it is driving, `emulator_attach`) joins its own chat's panel
  (`add_agent_panel_tab`), also when that chat is not on screen. The first tab
  shows the panel, unless a tool is open in it; the next ones wait behind the
  tab shown, and a panel the user closed stays closed. `browser_tab_show` and `emulator_attach` with `show`
  bring the tab forward and open a closed panel. None of it takes the keyboard,
  and in a pane without room for both the panel stays closed rather than cover
  the chat.
- Deleting a chat, moving it to a window of its own and turning the setting
  off give the panel's tabs back to the chat's group (`release_panel`).
- A chat is never a panel tab. A workspace saved while it could be one reopens
  that chat as a background tab of its host chat's group, or as a tab of its
  own when the host has none (`restore_panels`).

### Activity panel (`shell/session_menu.rs`)

What a chat works with and what it made, per chat, in the side panel's place.
While the chat keeps its minimum width beside it, it is a column that is part of
the pane: no fill of its own, only a hairline. In a narrower pane it is a
floating card over the chat, inset from the pane's edges with the popover
surface, and closes once a row opens something or a row menu's item is chosen.
It slides in and out like the right panel, and not at all with reduced motion.
A dialog opened from it (Create PR, Commit…, Push) does not open the side panel.

A row's tooltip has two lines (`theme::tip_with`): what the row is, then the
rest of it, such as the full path, the whole branch name or what the totals
are compared with. It never shows a link's credentials or the Remote Control
link, and is away while the row's menu is open. Icon buttons keep one line.

Its sections show only what there is:

- **Environment**: the project; the working folder, as its name and its parent
  (a worktree has its own icon, the tooltip the full path); and the branch, or
  `Detached` and the commit. The folder and branch rows open a menu:
  - Folder: Reveal in Finder (or the platform's wording), Open Repository on
    GitHub (GitLab, Bitbucket and so on, only with a web remote; never with the
    remote's credentials), Copy Path, Open in Terminal and Open in editor.
  - Branch: Copy Branch Name (Copy Commit Hash when detached) and Open in
    Terminal.

  They act on the chat's own folder, the worktree in a worktree chat. The
  terminal opens where new terminals do (a tab or the dock).
  The gear in the project's row opens Edit environment (below).
  In a Claude Code chat two more rows follow (`shell/session_agent_rows.rs`):
  - **Agent memory** is what the agent keeps for the project, not the footer's RAM
    meter: Claude Code's `projects/<project>/memory` folder under the chat's
    own Claude folder (a custom account's, `CLAUDE_CONFIG_DIR`, or
    `~/.claude`), keyed to the repository's main checkout, so a worktree chat
    shares it (`socode_core::claude_memory`). The row is there only when that
    folder has notes; a folder moved with `autoMemoryDirectory` is not
    guessed. It opens `MEMORY.md` in the panel, whose links reach the other
    notes; without an index it lists the notes. Looking never writes.
  - **Remote Control** has a switch showing the chat's own state
    (`conversation/remote_control.rs`): it does what `/rc` does without
    touching the composer, follows the command and the provider, and returns
    to off with the reason when it fails. When on, the row offers the
    session's link. It never turns on by itself.
- **Open** (`shell/session_open_rows.rs`): what is open now, and no section when
  nothing is. The chat's browser pages (three rows, the rest in a menu under
  "N more"), then the mobile emulator of its worktree, whichever chat opened
  it. A row shows the page or device where it is: a panel, open or not, a
  group or a window. The tooltip has the page's address without a login, query
  or fragment, or the device's state.
- **Outputs**: documents the chat wrote (Markdown, pages, images, PDF, text
  and data files among its edited files), the visuals it showed and the
  artifacts it published: a finished `Artifact` tool call that names a file
  and answers `Published … at` a claude.ai artifact link. A document or an
  artifact opens in the panel; a visual scrolls the chat to it.
- **Changes** (`shell/session_changes.rs`): what the chat's own checkout
  holds that its base does not (the working tree, untracked files included,
  against the merge base with the default branch; on the default branch,
  against the last commit; the tooltip says which), opening the app's Changes
  view for that checkout. Then the pull requests of its branch, the one the
  chat is linked to and those it opened, each with its lines, how its checks
  ended (a failing count opens the checks page) and a menu to open or copy
  it. They are read off the main thread, only while the panel is drawn: when
  it opens, after a turn, and once a minute. Without `gh`, a login or a
  GitHub remote there are simply none.
  - **Create PR** (`shell/session_pulls.rs`) opens the app's own pull request
    dialog for the chat's checkout, with Commit… and Push beside it. It is
    there for a branch that differs from its base and has no open pull
    request, and goes as soon as that dialog has created one.
  - **Merge** is there only when GitHub says the pull request can be merged.
    It reads the repository's allowed methods and the pull request again,
    asks with its repository, base branch, account and commit, and merges
    with the method picked, bound to the commit that was shown. Return
    chooses nothing there: only a click on a method merges. It never forces a
    merge and never deletes the branch.

Outputs and Changes fold under their headers, remembered per chat
(`SessionPanel::folded`).

For pictures, a `--features selftest` build started with
`SOCODE_MENU_FIXTURE` set shows made-up totals and pull requests instead of
asking `git` and `gh` (`=create`: a branch with no pull request yet), and
refuses to merge (`shell/session_changes_fixture.rs`).

### Edit environment (`shell/edit_environment.rs`)

The gear of the activity panel's project row edits the chat's project. Everything is
a draft until Save; Cancel, Escape and a press outside ask first when there are
edits.

- **Name** and icon: the project appearance, as in the project menu.
- **Folder**: the Worktree box makes new chats of the project start in a new
  worktree ([worktrees.md](worktrees.md)); it is not offered outside a Git
  repository. The instruction files agents read for the folder
  (`instruction_files::list`: the user's own, then `CLAUDE.md`, `AGENTS.md` and
  their variants from the outermost folder in) drop down as a menu, and one
  opens in the chat's panel. They are found by name and never written.
- **Agent memory**: how many notes there are; opens what the activity panel's row opens.
- **Environment variables**: the `environment` of the project's terminal setup
  (`TerminalSetup`), as rows. Lines that were not touched, comments and the rest
  of the setup stay as they were. Values are masked until a row's eye is
  pressed, and are kept in the app's own data as plain text, never in the
  repository. `terminal_setup::refused_name` refuses names that are malformed
  or that the app needs (`PATH`, `HOME`, `SOCODE_*`, the agents' own folders).
  "Also pass to agents" is `TerminalSetup::agents`; it starts off for a project
  without a setup.

## Closing and keys

| Key | Action |
| --- | --- |
| ⌘W | Close the focused tab (its group's MRU tab takes over; the last tab closes the group) |
| ⌘⇧T | Reopen the scope's last closed tab, in its old group when that is still open (30 per scope, this run only) |
| ⌘1…⌘8, ⌘9 | Tab n / last tab of the focused group |
| ⌘⇧[ ⌘⇧] | Previous / next tab in the focused group |
| ctrl-tab, ctrl-⇧-tab | The focused group's recent tabs list (`shell/tab_switcher.rs`) |
| ⌘D / ⌘⇧D | New session split right / below |
| ⌘⌥ arrows | Focus the neighbouring group |

- While ctrl is held, ctrl-tab lists the focused group's tabs, most recently
  shown first, with the previous one highlighted: tab and ⇧tab move the
  highlight, letting ctrl go shows that tab and escape keeps the current one,
  so a tap flips between the last two tabs. The list is keyboard only (macOS
  turns a click with ctrl held into a right click); a press outside it or
  leaving the window closes it. From a focused browser page, or any other
  native view that has the keyboard, the window does not see ctrl let go, so
  ctrl-tab steps through the strip without the list.
- Closing a chat's tab closes that tab only. It asks whether to archive the
  chat (Settings › General, "Closing a session tab"), never stops or deletes
  it, and never closes the files, terminals or pages it opened. Archiving a
  chat closes only its own tab too.
- A dirty file asks Save / Discard / Cancel; a terminal with a running process
  asks before it closes.
- **Deleting a chat** hands its panes to another chat of the project
  (`shell/session_handover.rs`): an open one in the same group, else in the
  scope's title tab, else open elsewhere, else any chat of the project
  (unarchived first). Only when the project has no other chat do the panes
  close, after one Save / Discard / Cancel for unsaved files and the running
  terminal question.

## Persistence and migration

`groups` (minus `mru`), `view_panes`/`view_scopes` and the pane maps are saved
with the workspace; the Reopen stack is not. Loading an older workspace
(`migrate_tab_groups`, `migrate_view_tabs`): each file list attached beside
a chat becomes one file pane per file stacked after that chat; extra session
title tabs of a scope merge into its focused group; title-strip app, Search
and Mono tabs become view panes in the scope they were focused in. The old
"File tabs" preference is still read and written for older builds but has no
effect.
