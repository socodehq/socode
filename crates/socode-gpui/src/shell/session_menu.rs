//! A chat's side menu: where it runs, what it produced and its changes.
use super::*;
use crate::{
    explorer::{ENTRY_FONT_SIZE, ROW},
    review::ReviewTab,
    right_panel::{selection, stroke},
    theme::{content, icon, icon_button, section_label, tip_with},
};
use socode_core::{
    files::path_key,
    git::Snapshot,
    scm::{RemoteWeb, local_repo},
    tool::{ToolCall, ToolState},
    visual::VisualDocument,
};
use std::{path::Path, sync::LazyLock, time::Instant};

pub(super) const MENU_WIDTH: f32 = 264.;

/// A side menu on its way in or out.
pub(super) struct MenuSlide {
    slide: PaneSlide,
    /// It had a column of its own when the move began.
    pub(super) docked: bool,
    /// How much of `MENU_WIDTH` shows in this frame.
    pub(super) width: f32,
}

/// Something the session produced: a document it wrote, a visual it showed at
/// transcript row `row`, or a page it published.
enum Output {
    File {
        path: String,
        kind: &'static str,
    },
    Visual {
        id: String,
        row: usize,
        title: String,
    },
    Artifact {
        url: String,
        title: String,
        tooltip: String,
    },
}

fn output_kind(path: &str) -> Option<&'static str> {
    let extension = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "md" | "markdown" | "mdx" => "Markdown",
        "html" | "htm" => "Page",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" => "Image",
        "pdf" => "PDF",
        "txt" => "Text",
        "csv" | "tsv" => "Data",
        _ => return None,
    })
}

/// The address, title and tooltip of the page a tool call published. The
/// call's result is the only record of it.
fn published_artifact(
    name: &str,
    input: &str,
    output: &str,
    completed: bool,
) -> Option<(String, String, String)> {
    if name != "Artifact" || !completed {
        return None;
    }
    let input: serde_json::Value = serde_json::from_str(input).ok()?;
    let title = Path::new(input["file_path"].as_str()?).file_stem()?;
    let (_, page) = (output.strip_prefix("Published ")?).split_once(" at https://claude.ai/")?;
    let page = page.split(|c: char| c.is_whitespace() || c == '(').next()?;
    let url = format!("https://claude.ai/{page}");
    if !url.contains("/artifact/") {
        return None;
    }
    let tooltip = (input["description"].as_str())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(&url)
        .to_owned();
    Some((url, title.to_string_lossy().into_owned(), tooltip))
}

pub(super) fn home_relative(path: &str) -> String {
    socode_core::accounts::home()
        .and_then(|home| {
            let rest = Path::new(path).strip_prefix(home).ok()?;
            Some(if rest.as_os_str().is_empty() {
                "~".to_owned()
            } else {
                format!("~/{}", rest.display())
            })
        })
        .unwrap_or_else(|| path.to_owned())
}

pub(super) fn section(
    host: i64,
    name: &'static str,
    header: impl IntoElement,
    rows: Vec<AnyElement>,
) -> AnyElement {
    div()
        .debug_selector(move || format!("session-menu-{name}-{host}"))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .p_1()
        .when(name != "environment", |d| {
            d.border_t_1().border_color(stroke())
        })
        .child(header)
        .children(rows)
        .into_any_element()
}

pub(super) fn menu_row(
    id: impl Into<gpui::ElementId>,
    selector: String,
    mark: impl IntoElement,
    label: impl IntoElement,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || selector)
        .h(px(ROW))
        .flex_shrink_0()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .rounded_md()
        .child(
            div()
                .w(px(TAB_TILE.w))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(mark),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(ENTRY_FONT_SIZE))
                .text_color(content(0.85))
                .child(label),
        )
}

pub(super) fn pressable(
    row: gpui::Stateful<gpui::Div>,
    label: String,
    selected: bool,
) -> gpui::Stateful<gpui::Div> {
    row.role(Role::Button)
        .aria_label(label)
        .aria_selected(selected)
        .cursor_pointer()
        .map(|d| {
            if selected {
                d.bg(selection())
            } else {
                d.hover(|s| s.bg(content(0.05)))
            }
        })
}

pub(super) fn row_detail(text: String) -> gpui::Div {
    div()
        .flex_shrink_0()
        .max_w(px(96.))
        .truncate()
        .text_size(px(12.))
        .text_color(content(0.45))
        .child(text)
}

/// For `branch` of the checkout at `folder`: whether it is a detached commit,
/// what copying it gives and what its row reads.
fn branch_copy(branch: &str, snapshot: Option<&Snapshot>, folder: &str) -> (bool, String, String) {
    let Some(snapshot) = snapshot.filter(|snapshot| snapshot.detached) else {
        return (false, branch.to_owned(), branch.to_owned());
    };
    let head = (snapshot.worktrees.iter())
        .find(|tree| path_key(&tree.path) == path_key(folder) && !tree.head.is_empty())
        .map(|tree| tree.head.as_str());
    let hash = head.or(snapshot.current.as_deref()).unwrap_or(branch);
    let short: String = hash.chars().take(7).collect();
    (true, hash.to_owned(), format!("Detached {short}"))
}

fn computer_name() -> &'static str {
    static NAME: LazyLock<String> = LazyLock::new(|| {
        if cfg!(test) {
            return "sample-computer".into();
        }
        let name = host_name().unwrap_or_default();
        let name = name.strip_suffix(".local").unwrap_or(&name);
        if name.is_empty() {
            "This computer".into()
        } else {
            name.to_owned()
        }
    });
    &NAME
}

#[cfg(unix)]
fn host_name() -> Option<String> {
    let mut name = [0u8; 256];
    // SAFETY: gethostname writes no more than the length it is given.
    if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } != 0 {
        return None;
    }
    let name = std::ffi::CStr::from_bytes_until_nul(&name).ok()?;
    Some(name.to_string_lossy().into_owned())
}
#[cfg(not(unix))]
fn host_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

/// `text` with the `user:token@` of the addresses in it taken out.
pub(super) fn without_user_info(text: &str) -> String {
    let mut parts = text.split("://");
    let mut clean = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let end = part
            .find(|c: char| c.is_whitespace() || "/?#".contains(c))
            .unwrap_or(part.len());
        let host = part[..end].rfind('@').map_or(0, |at| at + 1);
        clean.push_str("://");
        clean.push_str(&part[host..]);
    }
    clean
}

/// A row's tooltip: what it is, and the rest of it below.
pub(super) fn row_tip(
    title: &str,
    detail: &str,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + use<> {
    tip_with(without_user_info(title), without_user_info(detail))
}

fn terminal_item() -> MenuItem {
    MenuAction::new("terminal", "Open in Terminal")
        .icon("terminal")
        .into()
}

// ---- What it lists ----

impl Shell {
    fn menu_branch(&self, host: i64, cx: &App) -> Option<String> {
        let folder = self.session_working_copy(host, cx);
        (self.sessions.get(&host))
            .and_then(|view| view.read(cx).sidebar_details())
            .and_then(|(_, branch)| branch)
            .or_else(|| self.session_details.get(&host)?.branch.clone())
            .or_else(|| {
                let git = self.git.read(cx);
                (path_key(&git.root) == path_key(folder))
                    .then(|| git.index.as_ref().and_then(|index| index.branch.clone()))
                    .flatten()
            })
            .or_else(|| crate::git_cache::get(folder)?.current)
    }

    fn menu_branch_copy(&self, host: i64, cx: &App) -> Option<(bool, String, String)> {
        let branch = self.menu_branch(host, cx)?;
        let folder = self.session_working_copy(host, cx);
        let snapshot = crate::git_cache::get(folder);
        Some(branch_copy(&branch, snapshot.as_ref(), folder))
    }

    /// The web page of the chat folder's repository, when its remote has one.
    fn session_repository(&self, host: i64, cx: &App) -> Option<RemoteWeb> {
        local_repo(Path::new(self.session_working_copy(host, cx)))?.remote
    }

    fn menu_outputs(&self, host: i64, cx: &App) -> Vec<Output> {
        let Some(view) = self.sessions.get(&host) else {
            return Vec::new();
        };
        let conversation = view.read(cx);
        let mut outputs: Vec<Output> = (conversation.session_edits().iter().rev())
            .filter_map(|path| {
                Some(Output::File {
                    kind: output_kind(path)?,
                    path: path.clone(),
                })
            })
            .collect();
        let rows = conversation.transcript.read(cx).history_rows();
        let mut visuals: Vec<(String, String, usize)> = Vec::new();
        for at in 0..rows.len() {
            if rows[at].role != "visual" || !rows[at].first {
                continue;
            }
            let end = (at + 1..rows.len())
                .find(|&i| rows[i].first)
                .unwrap_or(rows.len());
            let text: String = rows[at..end].iter().map(|r| r.text.as_str()).collect();
            let Some(document) = serde_json::from_str::<VisualDocument>(&text)
                .ok()
                .filter(|document| document.validate().is_ok())
            else {
                continue;
            };
            visuals.retain(|(id, ..)| *id != document.id);
            visuals.push((document.id, document.title, at));
        }
        outputs.extend(
            (visuals.into_iter().rev()).map(|(id, title, row)| Output::Visual { id, row, title }),
        );
        let mut artifacts: Vec<(String, String, String)> = Vec::new();
        for row in rows.iter().filter(|row| row.role == "tool") {
            // The name is near the start, so other calls' long results are
            // not read on every draw.
            let named = (row.text.split_once("\"name\":\""))
                .is_some_and(|(_, rest)| rest.starts_with("Artifact\""));
            if !named {
                continue;
            }
            let Some(artifact) =
                (serde_json::from_str::<ToolCall>(&row.text).ok()).and_then(|call| {
                    let completed = call.state == ToolState::Completed;
                    published_artifact(&call.name, &call.input, &call.output, completed)
                })
            else {
                continue;
            };
            artifacts.retain(|(url, ..)| *url != artifact.0);
            artifacts.push(artifact);
        }
        outputs.extend((artifacts.into_iter().rev()).map(|(url, title, tooltip)| {
            Output::Artifact {
                url,
                title,
                tooltip,
            }
        }));
        outputs
    }
}

// ---- What a row does ----

impl Shell {
    /// Never while the app's right panel has the menus' place; what is saved
    /// stays, so the menu is back once that closes.
    pub(super) fn session_menu_open(&self, host: i64, cx: &App) -> bool {
        self.session_panel_on()
            && (self.workspace.session_panels.get(&host)).is_some_and(|panel| panel.menu)
            && !self.right_panel_replaces_menus(cx)
    }

    pub(super) fn toggle_session_menu(
        &mut self,
        host: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.right_panel_replaces_menus(cx) {
            self.workspace.session_panels.entry(host).or_default().menu = true;
            self.set_right_panel_open(false, window, cx);
            return;
        }
        let panel = self.workspace.session_panels.get(&host);
        let open = !panel.is_some_and(|panel| panel.menu);
        self.set_session_menu(host, open, cx);
    }

    fn set_session_menu(&mut self, host: i64, open: bool, cx: &mut Context<Self>) {
        let was_docked = self.menu_docked(host, cx);
        self.workspace.session_panels.entry(host).or_default().menu = open;
        let docked = if open {
            self.menu_docked(host, cx)
        } else {
            was_docked
        };
        self.slide_menu(host, open, docked, cx);
        self.persist(cx);
        cx.notify();
    }

    fn slide_menu(&mut self, host: i64, open: bool, docked: bool, cx: &App) {
        let previous = self.menu_slides.remove(&host);
        if cx.reduce_motion() || !self.session_panel_on() {
            return;
        }
        let to = if open { MENU_WIDTH } else { 0. };
        let (slide, width) = match previous {
            Some(menu) => (menu.slide.retarget(to, Instant::now()), menu.width),
            None => (
                PaneSlide::new(MENU_WIDTH - to, to, MENU_WIDTH),
                MENU_WIDTH - to,
            ),
        };
        let menu = MenuSlide {
            slide,
            docked,
            width,
        };
        self.menu_slides.insert(host, menu);
    }

    /// The side menus on screen, and whether each has a column of its own.
    pub(super) fn menus_shown(&self, cx: &App) -> Vec<(i64, bool)> {
        let leaves = (self.workspace.active_tab()).map(|tab| self.workspace.layout(tab).leaf_ids());
        (leaves.unwrap_or_default().into_iter())
            .filter(|host| self.session_menu_open(*host, cx))
            .map(|host| (host, self.menu_docked(host, cx)))
            .collect()
    }

    /// The app's right panel just opened or closed: the menus that were there
    /// `before` make room for it, or come back.
    pub(super) fn swap_menus(&mut self, before: Vec<(i64, bool)>, cx: &App) {
        if !self.workspace.right_panel_open
            && let Some(mut panes) = self.pane_bounds.get()
        {
            // Whether a menu fits is a matter of the room the panel leaves.
            panes.size.width += px(self.right_drawn);
            self.pane_bounds.set(Some(panes));
        }
        let now = self.menus_shown(cx);
        if now.is_empty() == before.is_empty() {
            return;
        }
        let open = before.is_empty();
        for (host, docked) in if open { now } else { before } {
            self.slide_menu(host, open, docked, cx);
        }
    }

    /// Moves the sliding side menus on for this frame.
    pub(super) fn advance_menu_slides(&mut self, window: &mut Window) {
        let now = Instant::now();
        self.menu_slides.retain(|_, menu| {
            let (width, done) = menu.slide.at(now);
            menu.width = width;
            !done
        });
        if !self.menu_slides.is_empty() {
            window.request_animation_frame();
        }
    }

    /// A row was chosen: a menu lying over the chat and its panel gets out
    /// of the way of what the row opens.
    pub(super) fn menu_chose(&mut self, host: i64, cx: &mut Context<Self>) {
        if self.session_menu_open(host, cx) && !self.menu_docked(host, cx) {
            self.set_session_menu(host, false, cx);
        }
    }

    pub(super) fn open_menu_file(
        &mut self,
        host: i64,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = self.session_working_copy(host, cx).to_owned();
        self.menu_chose(host, cx);
        self.focus_pane(host, window, cx);
        self.open_review_tab(ReviewTab::File { cwd, path }, OpenIn::default(), window, cx);
    }

    fn reveal_menu_visual(
        &mut self,
        host: i64,
        id: &str,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_chose(host, cx);
        self.focus_pane(host, window, cx);
        self.uncover_chat(host, cx);
        self.focus_panel(window, cx);
        if let Some(view) = self.sessions.get(&host) {
            let transcript = view.read(cx).transcript.clone();
            transcript.update(cx, |transcript, cx| {
                // A visual an answer places is drawn there, not at its own row.
                let place = format!("](visual:{id})");
                let row = (transcript.history_rows().iter())
                    .rposition(|r| r.role == "assistant" && r.text.contains(&place))
                    .unwrap_or(row);
                transcript.reveal_search(row, "", cx)
            });
        }
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn open_menu_url(
        &mut self,
        host: i64,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_chose(host, cx);
        let pane = self.create_browser_pane(host, url);
        self.workspace.add_to_panel(host, pane, true);
        self.open_panel_tab(pane, window, cx);
    }
}

// ---- The folder's and the branch's menus ----

impl Shell {
    pub(super) fn session_folder_menu(
        &self,
        host: i64,
        cx: &App,
    ) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        let mut items: Vec<MenuItem> = vec![
            MenuAction::new("reveal", REVEAL_LABEL)
                .icon("folder-open")
                .into(),
        ];
        if let Some(remote) = self.session_repository(host, cx) {
            let label = format!("Open Repository on {}", remote.name());
            items.push(
                MenuAction::new("repository", label)
                    .icon("external-link")
                    .into(),
            );
        }
        items.extend([
            MenuItem::Separator,
            MenuAction::new("copy-path", "Copy Path").into(),
            MenuItem::Separator,
            terminal_item(),
            MenuItem::Separator,
            self.external_editor_menu().into(),
        ]);
        ("Folder actions".into(), items, 228., MenuStyle::Explorer)
    }

    pub(super) fn session_branch_menu(
        &self,
        host: i64,
        cx: &App,
    ) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        let mut items = Vec::new();
        if let Some((detached, ..)) = self.menu_branch_copy(host, cx) {
            let label = if detached {
                "Copy Commit Hash"
            } else {
                "Copy Branch Name"
            };
            items.push(MenuAction::new("copy-branch", label).into());
            items.push(MenuItem::Separator);
        }
        items.push(terminal_item());
        ("Branch actions".into(), items, 228., MenuStyle::Explorer)
    }

    pub(super) fn run_session_row_menu(
        &mut self,
        host: i64,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = self.session_working_copy(host, cx).to_owned();
        self.menu_chose(host, cx);
        match action {
            "reveal" => cx.reveal_path(Path::new(&folder)),
            "repository" => {
                if let Some(remote) = self.session_repository(host, cx) {
                    crate::shell::browser_links::open_link(&remote.base, false, window, cx);
                }
            }
            "copy-path" => cx.write_to_clipboard(ClipboardItem::new_string(folder)),
            "copy-branch" => {
                if let Some((_, text, _)) = self.menu_branch_copy(host, cx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            "terminal" => self.open_session_terminal(host, window, cx),
            _ => {
                if let Some(editor) = action.strip_prefix("external-editor:") {
                    self.open_in_external_editor(editor, &folder, cx);
                }
            }
        }
    }

    /// A new terminal in the chat's working copy, where terminals open.
    fn open_session_terminal(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.session_working_copy(host, cx).to_owned();
        self.focus_pane(host, window, cx);
        if self.terminal_in_title() {
            self.add_title_terminal(host, cwd, window, cx);
        } else {
            self.new_terminal_in(cwd, window, cx);
        }
    }
}

// ---- Drawing ----

impl Shell {
    /// The group strip's toggle for the chat `visible`.
    pub(super) fn session_menu_button(
        &self,
        visible: i64,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        (self.session_panel_on() && visible > 0 && self.session_summaries.contains_key(&visible))
            .then(|| {
                icon_button("session-menu-toggle", "Session Menu", "list-bullet")
                    .debug_selector(move || format!("session-menu-toggle-{visible}"))
                    .when(self.session_menu_open(visible, cx), |d| d.bg(content(0.07)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_session_menu(visible, window, cx)
                    }))
            })
    }

    /// Draws no surface of its own: docked it is part of the pane, else it
    /// sits on the card around it.
    pub(super) fn session_menu(
        &mut self,
        host: i64,
        docked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.session_summaries.contains_key(&host) {
            return div().into_any_element();
        }
        let sections = [
            Some(self.menu_environment(host, cx)),
            self.menu_open_section(host, cx),
            self.menu_output_section(host, cx),
            self.menu_changes_section(host, cx),
        ];
        div()
            .id(("session-menu", host as usize))
            .debug_selector(move || format!("session-menu-{host}"))
            .role(Role::Region)
            .aria_label("Session menu")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .occlude()
            .flex()
            .flex_col()
            .when(docked, |d| d.border_l_1().border_color(stroke()))
            .children(sections.into_iter().flatten())
            .into_any_element()
    }

    /// A section whose header folds its rows away, remembered per chat.
    pub(super) fn folding_section(
        &self,
        host: i64,
        name: &'static str,
        title: &'static str,
        rows: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let folded = self.menu_section_folded(host, name);
        let chevron = if folded {
            "chevron-right"
        } else {
            "chevron-down"
        };
        let header = section_label(title)
            .id((name, host as usize))
            .debug_selector(move || format!("session-menu-{name}-header-{host}"))
            .role(Role::Button)
            .aria_label(title)
            .aria_expanded(!folded)
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(content(0.05)))
            .child(icon(chevron, 12.))
            .on_click(cx.listener(move |this, _, _, cx| {
                let panel = this.workspace.session_panels.entry(host).or_default();
                match panel.folded.iter().position(|folded| folded == name) {
                    Some(at) => drop(panel.folded.remove(at)),
                    None => panel.folded.push(name.to_owned()),
                }
                this.persist(cx);
                cx.notify();
            }));
        let rows = if folded { Vec::new() } else { rows };
        section(host, name, header, rows)
    }

    pub(super) fn menu_section_folded(&self, host: i64, name: &str) -> bool {
        (self.workspace.session_panels.get(&host))
            .is_some_and(|panel| panel.folded.iter().any(|folded| folded == name))
    }

    /// A row that drops `target`'s menu under itself. Its tooltip, `hint`'s
    /// two lines, is away while the menu is open.
    pub(super) fn row_with_menu(
        &self,
        row: gpui::Stateful<gpui::Div>,
        label: String,
        hint: (&str, &str),
        target: MenuTarget,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let anchor = AnchorSlot::default();
        let open = self.menu_open(&target);
        pressable(row, label, open)
            .when(!open, |d| d.tooltip(row_tip(hint.0, hint.1)))
            .relative()
            .child(anchor.probe())
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.menu_open(&target) {
                    this.close_menu(cx);
                } else {
                    this.open_menu(target.clone(), Anchor::Slot(anchor.clone()), window, cx);
                }
            }))
    }

    fn menu_environment(&mut self, host: i64, cx: &mut Context<Self>) -> AnyElement {
        let cwd = self.session_metadata(host, cx).summary.cwd.clone();
        let folder = self.session_working_copy(host, cx).to_owned();
        let key = host as usize;
        // The parent gives way first, so the folder's name stays readable.
        let parent = (Path::new(&folder).parent())
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(|parent| format!(" \u{b7} {}", home_relative(&parent.to_string_lossy())));
        let name = div()
            .flex()
            .min_w_0()
            .child(
                div()
                    .flex_shrink_0()
                    .max_w_full()
                    .truncate()
                    .child(project_name(&folder)),
            )
            .children(parent.map(|parent| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(content(0.45))
                    .child(parent)
            }));
        let (glyph, kind) = if path_key(&folder) != path_key(&cwd) {
            ("layers-01", "Worktree")
        } else {
            ("folder", "Folder")
        };
        let row = menu_row(
            ("session-menu-folder", key),
            format!("session-menu-folder-{host}"),
            icon(glyph, 16.),
            name,
        );
        let label = format!("Folder: {}", home_relative(&folder));
        let mut rows = vec![
            menu_row(
                ("session-menu-project", key),
                format!("session-menu-project-{host}"),
                self.rail_mark(&cwd, 16.),
                self.project_label(&cwd),
            )
            .tooltip(row_tip("Local session", computer_name()))
            .child(
                icon_button(
                    "session-menu-edit-environment",
                    "Edit Environment",
                    "settings",
                )
                .debug_selector(move || format!("session-menu-edit-environment-{host}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_edit_environment(host, window, cx)
                })),
            )
            .into_any_element(),
            self.row_with_menu(
                row,
                label,
                (kind, &folder),
                MenuTarget::SessionFolder(host),
                cx,
            )
            .into_any_element(),
        ];
        if let Some((detached, full, shown)) = self.menu_branch_copy(host, cx) {
            let row = menu_row(
                ("session-menu-branch", key),
                format!("session-menu-branch-{host}"),
                icon("git-branch", 16.),
                shown.clone(),
            );
            let title = if detached {
                "Detached commit"
            } else {
                "Branch"
            };
            let target = MenuTarget::SessionBranch(host);
            rows.push(
                self.row_with_menu(row, shown, (title, &full), target, cx)
                    .into_any_element(),
            );
        }
        rows.extend(self.agent_memory_row(host, cx));
        rows.extend(self.remote_control_row(host, cx));
        section(host, "environment", section_label("Environment"), rows)
    }

    fn menu_output_section(&self, host: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let outputs = self.menu_outputs(host, cx);
        if outputs.is_empty() {
            return None;
        }
        let folder = self.session_working_copy(host, cx).to_owned();
        let mut rows = Vec::new();
        for (index, output) in outputs.into_iter().enumerate() {
            let id = ("session-menu-output", index);
            let selector = format!("session-menu-output-{index}");
            rows.push(match output {
                Output::File { path, kind } => {
                    let name = project_name(&path);
                    let relative = (Path::new(&path).strip_prefix(&folder))
                        .map_or_else(|_| path.clone(), |p| p.display().to_string());
                    let mark = crate::file_icons::file_type_glyph(&name, 16., content(0.5));
                    pressable(
                        menu_row(id, selector, mark, name.clone()),
                        format!("Open {name}"),
                        false,
                    )
                    .child(row_detail(kind.to_owned()))
                    .tooltip(row_tip(&name, &relative))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_menu_file(host, path.clone(), window, cx)
                    }))
                    .into_any_element()
                }
                Output::Visual {
                    id: visual,
                    row,
                    title,
                } => pressable(
                    menu_row(id, selector, icon("chart-square", 16.), title.clone()),
                    format!("Show {title}"),
                    false,
                )
                .child(row_detail("Visual".to_owned()))
                .tooltip(row_tip(&title, "Visual in this chat"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.reveal_menu_visual(host, &visual, row, window, cx)
                }))
                .into_any_element(),
                Output::Artifact {
                    url,
                    title,
                    tooltip,
                } => pressable(
                    menu_row(id, selector, icon("internet", 16.), title.clone()),
                    format!("Open {title}"),
                    false,
                )
                .child(row_detail("Artifact".to_owned()))
                .tooltip(row_tip(&title, &tooltip))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_menu_url(host, url.clone(), window, cx)
                }))
                .into_any_element(),
            });
        }
        Some(self.folding_section(host, "outputs", "Outputs", rows, cx))
    }
}

#[cfg(test)]
#[path = "session_menu_tests.rs"]
mod tests;
