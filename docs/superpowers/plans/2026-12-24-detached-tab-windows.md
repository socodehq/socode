# Detached Tab Windows Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Move chat, terminal, file, diff and browser tabs into separate windows with their own tab strip, at a CPU cost that measurement shows to be small.

**Architecture:** `Workspace::windows` holds detached tabs beside the main layout. `Shell` keeps owning every view; a `DetachedRoot` per OS window draws a snapshot the shell pushes and reports user input back. The root never touches `Shell` during render.

**Tech Stack:** Rust, GPUI (`vendor/gpui-pre`), Chromium views through `socode-cef`.

**Spec:** `docs/superpowers/specs/2026-12-24-detached-tab-windows-design.md`

## Global Constraints

- English only in everything written to the repository.
- Every icon-only button has a tooltip naming its action.
- Copy: "Move to New Window", "Move Back to Main Window".
- A pane id is in the main layout or in exactly one detached window.
- `DetachedRoot::render` never reads or updates `Shell` or `WeakEntity<Shell>`.
- `SCHEMA_REVISION` stays: the workspace is saved as JSON, and the new field has a serde default.
- Actions that need the shell's window run through `Shell::in_main_window`.
- Run `cargo fmt --manifest-path crates/socode-gpui/Cargo.toml --all` before each commit.
- Test command, `<T>` below: `cargo test --locked --manifest-path crates/socode-gpui/Cargo.toml -p socode-gpui --profile native-dev -- --test-threads=1`

## Review Focus

- A tab moves while its agent streams or its shell runs: same entity, no output lost (Task 2).
- An open request for a detached tab (sidebar, notification, explorer) must not add it to the main layout too (Task 3).
- A chat visible only in a detached window must keep its history and must not count as idle (Task 3).
- Saved bounds on a disconnected monitor, or a saved tab whose session was deleted (Tasks 1 and 5).
- The main window closes with an unsaved file in a detached window: the question still comes (Task 5).

---

### Task 1: Workspace model

**Files:** Modify and test `crates/socode-gpui/src/workspace.rs`

**Interfaces - Produces:**

```rust
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DetachedWindow {
    pub id: u64,
    pub tabs: Vec<i64>,
    pub visible: i64,
    /// `[x, y, width, height]` in points.
    pub bounds: [f32; 4],
}
// Workspace: #[serde(default, skip_serializing_if = "Vec::is_empty")] pub windows: Vec<DetachedWindow>
pub fn window_of(&self, id: i64) -> Option<u64>;
pub fn detached(&self, window: u64) -> Option<&DetachedWindow>;
pub fn can_detach(&self, id: i64) -> bool;
pub fn detach(&mut self, id: i64, bounds: [f32; 4]) -> Option<u64>;
pub fn move_to_window(&mut self, id: i64, window: u64, index: Option<usize>) -> bool;
pub fn show_detached_tab(&mut self, id: i64) -> bool;
pub fn remove_detached(&mut self, id: i64) -> bool;
pub fn take_window(&mut self, window: u64) -> Vec<i64>;
```

`can_detach`: a positive session id, or a `review_owners`, `terminal_panes` or `browser_panes` key that `browse` does not own. `detach` and `move_to_window` first take the id out of wherever it is (`take_out` in the main layout). `remove_detached` shows the right neighbour, else the left one, and drops an empty window. Ids are the highest used plus one.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_detached_tab_leaves_the_layout_but_stays_open() {
    let mut w = Workspace::default();
    w.open(1);
    w.add_to_group(2, 1, None, true);
    let id = w.detach(2, [10., 20., 900., 600.]).unwrap();
    assert_eq!((w.tab_of(2), w.window_of(2)), (None, Some(id)));
    assert_eq!(w.active, Some(1));
    assert_eq!(w.open_sessions(), [1, 2]);
}
#[test]
fn the_last_main_tab_can_be_detached() {
    let mut w = Workspace::default();
    w.open(1);
    assert!(w.detach(1, [0., 0., 900., 600.]).is_some());
    assert_eq!((w.tabs.len(), w.active), (0, None));
}
#[test]
fn removing_the_visible_tab_shows_its_neighbour_and_the_last_drops_the_window() {
    let mut w = Workspace::default();
    for id in 1..=4 { w.open(id); }
    let id = w.detach(1, [0., 0., 900., 600.]).unwrap();
    assert!(w.move_to_window(2, id, None) && w.move_to_window(3, id, Some(1)));
    assert_eq!(w.detached(id).unwrap().tabs, [1, 3, 2]);
    assert!(w.show_detached_tab(3) && w.remove_detached(3));
    assert_eq!(w.detached(id).unwrap().visible, 2);
    w.remove_detached(2);
    w.remove_detached(1);
    assert!(w.windows.is_empty());
}
#[test]
fn restore_keeps_windows_and_drops_missing_or_doubled_tabs() {
    let mut w = Workspace::default();
    w.open(1);
    w.windows = vec![DetachedWindow { id: 1, tabs: vec![1, 2, 99], visible: 99, bounds: [5., 5., 800., 500.] }];
    let json = w.saved_json();
    let back = Workspace::restore(Some(&json), &[(1, "/p".into()), (2, "/p".into())], "/p");
    assert_eq!(back.windows, [DetachedWindow { id: 1, tabs: vec![2], visible: 2, bounds: [5., 5., 800., 500.] }]);
}
```

- [ ] **Step 2:** Run `<T> workspace::`. Expected: compile errors for the missing items.
- [ ] **Step 3:** Implement the interface. Append detached tabs to `open_sessions` after the main ones. In `restore`, prune windows before `open` is computed; the main layout wins over a window, and non-finite bounds become `[0., 0., 900., 640.]`.
- [ ] **Step 4:** Run `<T> workspace::`. Expected: PASS, existing tests included.
- [ ] **Step 5:** Commit: "Keep detached windows and their tabs in the workspace".

### Task 2: The window, its snapshot and the menu

**Files:** Create `src/shell/detached_window.rs` and `src/shell/detached_window_tests.rs`. Modify `src/shell.rs` (modules, field, call sites), `src/shell/group_strip.rs` (menu), `src/main.rs` (`should_quit_after_window_closed`). All under `crates/socode-gpui/`.

**Interfaces - Consumes:** Task 1. **Produces:**

```rust
#[derive(Clone, PartialEq)]
pub(crate) enum DetachedBody {
    Chat(Entity<Conversation>),
    Review(Entity<ReviewPane>),
    Terminal(Entity<Terminal>),
    Browser(Entity<BrowserPage>),
}
#[derive(Clone, PartialEq)]
pub(crate) struct DetachedSnapshot { tabs: Vec<(i64, TabFace)>, visible: i64, body: Option<DetachedBody>, zoom: f32 }
pub(crate) struct DetachedRoot { /* shell, id, snapshot, strip bounds, drag, menu */ }
// Shell: detached_windows: HashMap<u64, WindowHandle<DetachedRoot>>
pub(super) fn move_to_new_window(&mut self, id: i64, at: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>);
pub(super) fn move_to_main_window(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>);
pub(super) fn sync_detached_windows(&mut self, cx: &mut Context<Self>);
```

Decisions:
- `sync_detached_windows` opens missing windows, closes ones the workspace dropped and pushes snapshots. It notifies a root only when `new != old`. Call it through `cx.defer` from `persist` and from wherever a tab face changes (where `invalidate_chrome` is called); coalesce to one pending call.
- Derive `PartialEq` for `TabFace` and `PaneMark`.
- Window options follow `emulator/window.rs`; minimum size 420 x 320, default 900 x 640. The title is the visible tab's title. The strip sits below a native title bar.
- The root draws strip, then body, then `crate::browser::sweep()` last, as `LittleWindow` does. Terminal and review bodies use `.cached(...)`, except a review whose `shows_native_page` is true. It sets text color, font, background and zoom as the main root does.
- A moved file preview is made permanent (`keep_preview`) before it moves.
- `move_to_main_window` places the tab with `open_in_workspace`, switching to its project.
- "Move to New Window" goes after "Split Down", shown when `can_detach`.
- `should_quit_after_window_closed` ignores `DetachedRoot` windows as it does `DiffWindow`.

- [ ] **Step 1: Write the failing tests** with the `shell::tests::window` fixture (sessions `a`, `b`):
  - `moving_a_chat_keeps_its_view_and_draft`: put "draft" in b's input, move b. Its `Conversation` entity id is unchanged, the input still reads "draft", `detached_windows.len() == 1`, `workspace.tab_of(b) == None`.
  - `moving_a_terminal_keeps_its_shell`: the `Terminal` entity id is the same before, in the window, and after `move_to_main_window`.
  - `streaming_into_a_detached_chat_reaches_its_window`: patch a row into b's transcript after the move; the row is in the detached window's transcript.
  - `shell_changes_do_not_redraw_a_detached_window`: count root renders with a `#[cfg(test)]` counter; `shell.update(|_, cx| cx.notify())` ten times with `run_until_parked`; the counter does not change. Renaming session b raises it.
  - `the_menu_offers_only_tabs_that_can_move`: present for a chat, absent for an Inbox view pane.
  - In `main.rs`: `detached_windows_do_not_keep_the_app_open`.
- [ ] **Step 2:** Run `<T> detached`. Expected: compile errors.
- [ ] **Step 3:** Implement the interface and decisions.
- [ ] **Step 4:** Run `<T> detached`, then `<T> group_strip`. Expected: PASS.
- [ ] **Step 5:** Commit: "Move a tab to a window of its own".

### Task 3: Opening, visibility and focus

**Files:** Modify `src/shell.rs` (`open`, `activate_session`, `update_chat_visibility`), `src/shell/tab_router.rs`, `file_panes.rs`, `terminal_panes.rs`, `browser_panes.rs`, `idle_agents.rs`, `notifications.rs`, `project_sleep.rs`. Test in `detached_window_tests.rs`.

**Interfaces - Produces:** `fn reveal_detached(&mut self, id: i64, cx: &mut Context<Self>) -> bool` (shows the tab, activates its window, false when not detached) and `fn detached_visible(&self) -> Vec<i64>`.

Decisions:
- `reveal_detached` is the first line of `open`, `activate_session`, `open_in_workspace`, `open_file_pane`, `open_terminal_pane` and `open_browser_pane`, before any project or mode change. `open_review_tab` calls it once it has found the pane. `place_new_tab` returns early for a detached id.
- `detached_visible` joins the shown set in `update_chat_visibility`, `keep_visible_idle_agents` and `notice_session_visible`.
- Sleeping or removing a project first returns its detached tabs to the main window, then runs the existing path.
- Go through every `tab_of(..).is_none()` / `.is_some()` in `src/shell*` that means "is it open" and add `window_of`. List the ones left alone, with the reason, in the commit message.

- [ ] **Step 1: Write the failing tests:**
  - `opening_a_detached_chat_reveals_it_without_a_second_tab`: after `open(b)`, `tab_of(b) == None`, `window_of(b)` is set, `workspace.project` is unchanged.
  - `opening_a_detached_file_finds_its_window`: open the same `ReviewTab::File` again; `review_owners.len()` is unchanged.
  - `a_detached_chat_keeps_its_history_across_project_switches`: switch the project; b's transcript is still visible and its rows are loaded.
  - `a_detached_visible_chat_counts_as_seen`: `notice_session_visible(b)` is true; for a hidden tab of the same window it is false.
  - `sleeping_a_project_brings_its_tabs_back`: `workspace.windows` is empty afterwards.
- [ ] **Step 2:** Run `<T> detached`. Expected: the five new tests FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the whole `<T>` suite. Expected: PASS.
- [ ] **Step 5:** Commit: "Find and keep alive tabs shown in detached windows".

### Task 4: Dragging between windows

**Files:** Modify `src/shell/group_strip.rs`, `src/shell.rs` (`finish_pane_drag`), `src/shell/detached_window.rs`. Test in `detached_window_tests.rs`.

**Interfaces - Produces:**

```rust
pub(super) enum WindowDrop { Main(Point<Pixels>), Detached { window: u64, index: usize }, Outside(Point<Pixels>) }
pub(super) fn window_drop_at(&self, screen: Point<Pixels>, cx: &App) -> WindowDrop;
```

Decisions:
- Screen position is `window.bounds().origin + event.position * zoom`. Check it at 100% and 125% UI scale; `content_zoom` scales content coordinates.
- Take windows front to back from `cx.window_stack()`, else the active window first, so overlapping windows resolve to the top one.
- A drop inside the source window behaves as today. Dropping `Outside` with a tab that cannot move does nothing. Dropping the only tab of a detached window `Outside` moves that window.
- `Main(point)` uses the existing `pane_drop_target` with the converted point; with no target there, the tab goes to its scope through `move_to_main_window`.
- In a detached strip, a drag reorders until it is pulled out by `PANE_DROP_PULL`. Escape or a lost button cancels.
- A new window's top-left is the drop point minus (60, 16), kept inside the display's visible bounds.

- [ ] **Step 1: Write the failing tests:** `dropping_outside_opens_a_window_there`, `dropping_on_another_strip_inserts_at_the_slot`, `dropping_on_the_main_window_returns_the_tab`, `dropping_a_view_tab_outside_changes_nothing`, `a_scaled_interface_drops_where_the_pointer_is` (125%), `escape_cancels_a_drag_outside`. Each asserts `workspace.windows` and `tab_of` afterwards.
- [ ] **Step 2:** Run `<T> detached`. Expected: the new tests FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `<T> detached` and `<T> panes_split_resize`. Expected: PASS.
- [ ] **Step 5:** Commit: "Drag tabs between windows".

### Task 5: Closing, keys and restart

**Files:** Modify `src/shell/detached_window.rs`, `src/shell.rs`, `src/shell/browse_little.rs` (share its `keys::Monitor`), `src/window_state.rs`. Test in `detached_window_tests.rs`.

**Interfaces - Produces:** `fn close_detached_tab(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>)`, `fn detached_window_closed(&mut self, window: u64, cx: &mut Context<Self>)`, and in `window_state.rs` `fn bounds_on_screen(bounds: [f32; 4], displays: &[Bounds<Pixels>]) -> Option<Bounds<Pixels>>` (`None` when less than 80 x 40 points would be visible; the caller then centers on the primary display).

Decisions:
- `close_detached_tab`: a file goes through `ReviewPane::close_active`, which asks in its own view; a terminal through `confirm_close_terminal_panes` with the detached window; a chat applies a saved "archive" answer, otherwise only closes. Record it with `remember_closed_tab`, so Reopen Closed Tab works (it reopens in the main window). Update the `ReviewEvent::Empty` handler to remove a detached pane.
- Closing the window by its button returns its tabs in order to their scopes' groups without changing the main window's active tab or project. Windows closed by quitting are not returned, so they are saved as detached.
- Keys in key context "DetachedWindow": cmd-w closes the tab, ctrl-tab and ctrl-shift-tab step through tabs, cmd-shift-w closes the window (ctrl instead of cmd elsewhere). Generalize the Little window's monitor so cmd-w also works while Chromium has the keyboard.
- Save bounds through a 500 ms debounce on bounds changes and once on close.
- At startup open the restored windows on the frame after the first one, unfocused.

- [ ] **Step 1: Write the failing tests:** `closing_the_window_returns_its_tabs_without_moving_the_main_one`, `closing_a_dirty_file_tab_asks_first`, `closing_a_running_terminal_tab_asks_first`, `closing_the_last_tab_closes_the_window`, `quitting_asks_about_an_unsaved_detached_file`, `restart_reopens_detached_windows`, and for `bounds_on_screen`: `[3000., 100., 900., 640.]` with one 1920 x 1080 display is `None`; `[100., 100., 900., 640.]` is kept as is.
- [ ] **Step 2:** Run `<T> detached` and `<T> window_state`. Expected: the new tests FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the whole `<T>` suite. Expected: PASS.
- [ ] **Step 5:** Commit: "Close, save and restore detached windows".

### Task 6: Real app check, CPU numbers and docs

**Files:** Modify `docs/native/tab-groups.md` (new section "Windows"), `scripts/perf/README.md`; `src/shell/detached_window.rs` for a `SOCODE_PERF_DETACH=1` hook that detaches the first chat at launch.

- [ ] **Step 1:** Add the hook and the docs.
- [ ] **Step 2:** `scripts/build.sh`, then `scripts/perf/frame-run.sh <binary> 20` three times without and three times with `SOCODE_PERF_DETACH=1`. Repeat for 30 idle seconds without a prompt. Record `fps`, `draw`, `busy` and `main` averages of each.
- [ ] **Step 3:** Expected at idle: at most 1 percentage point more `main` than one window. If it is higher, find the notifier in the log's `by:` list and fix it before going on.
- [ ] **Step 4:** In the running development app, on macOS: move each of the five tab kinds out and back while it is working; a page keeps its scroll position and typed text; menus, pickers and approvals in a detached chat open in that window; copy, paste and typing work; two displays; full screen; light and dark.
- [ ] **Step 5:** Run `cargo fmt ... --all -- --check`, `cargo clippy --locked --manifest-path crates/socode-gpui/Cargo.toml -p socode-core -p socode-gpui --profile native-dev`, and `<T>`. Expected: no findings, PASS.
- [ ] **Step 6:** Commit: "Document detached windows and measure their cost".
