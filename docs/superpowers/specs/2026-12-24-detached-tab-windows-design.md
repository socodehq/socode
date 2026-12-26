# Tabs in windows of their own

Date: 2026-12-24. Status: behavior and approach approved in conversation;
the points under "Calls made while writing this" are new.

## Intent

Pull a tab out of the main window into a window of its own, for example on a
second monitor, as PyCharm does, without a noticeable CPU cost. We take the
purpose to be watching a chat, a terminal and code side by side on two
screens.

## Behavior

1. Dropping a tab outside the main window opens a new window there. The tab's
   menu has "Move to New Window" for the same.
2. Chat, terminal, file, diff (and commit) and browser tabs can move. A
   running agent or shell is not interrupted, unsaved text is kept, and a
   page does not reload.
3. The new window has a tab strip and the visible tab's content. It has no
   sidebars and no splits.
4. Tabs can be dragged between windows, in both directions. The tab's menu in
   a detached window has "Move Back to Main Window".
5. Closing a detached window returns its tabs to the main window. Closing a
   tab with its close button or cmd-w closes that tab.
6. Changing the project in the main window leaves detached windows alone.
7. Detached windows come back at restart in the same place, or on the primary
   display when theirs is not connected.
8. Opening something that is already in a detached window (from the sidebar,
   the explorer, search) brings that window forward and shows its tab.

## CPU

- One process and one instance of each view; moving never makes a second one.
- Only the visible tab of a detached window is drawn, and only when it
  changes. Work in the main window does not redraw detached windows.
- Measured with `scripts/perf/frame-run.sh` on a release build, idle and
  while an agent streams, one window against two. Report the numbers. More
  than 1 percentage point of extra main-thread CPU at idle is a defect.

## Non-goals

Splits, sidebars or the terminal dock in a detached window; detaching app
views other than Database and API (Inbox, Notes, Search), Monos or plugin tabs; Browser and
Sprint mode; changing the emulator's own window.

## Approaches

- **Tab windows inside the one app state (chosen).** The workspace lists
  detached windows; the shell keeps owning every view and a small root view
  draws them. The emulator and Little windows already work this way.
- **One tab per window.** Less work, but four tabs make four windows.
- **A second full app window.** Would duplicate the shell, its watchers and
  its saved state, which costs CPU and lets two states disagree.

## Design

- `Workspace::windows` is a list of `DetachedWindow`s: id, tabs in order,
  visible tab, bounds. A tab is in the main layout or in exactly one detached
  window. `open_sessions` includes detached tabs, so nothing prunes them;
  `tab_of` stays main-window only.
- GPUI redraws a window whenever an entity read during its render changes,
  and an entity's "current window" is the last one that drew it. So the
  detached root never reads or updates `Shell` while rendering. The shell
  pushes it a snapshot (tab titles and marks, the visible view) only when the
  snapshot differs. This is what keeps CPU low and keeps the shell's own
  window-bound work in the main window.
- Closing the main window quits as it does now; detached windows never keep
  the app alive. When the main window hides to the menu bar, they stay.

## Calls made while writing this

- A project's chat background picture is not drawn in detached windows.
- While a tab is dragged outside the window, nothing follows the pointer; the
  window appears on drop. GPUI cannot draw outside its windows.
- A chat closed with its close button in a detached window keeps its session, without the
  main window's archive question, unless the saved answer is to archive.
- Pins and previews are not kept: a moved tab becomes an ordinary, kept tab.
- Files opened from a detached chat open in the main window.
- On Wayland, apps do not learn or choose window positions: the menu command
  works, dropping outside opens a window where the compositor puts it.
