//! Original project navigation. Its list and shared image cache stay independent
//! from streamed conversations.
use super::classic_sidebar::ClassicSidebarTab;
use super::panel_places::{
    DraggedLayoutItem, RAIL_SEARCH, RailSection, TOOL_CHANGES, TOOL_FILES, ToolHost, app_from_key,
    app_icon, app_key, view_key,
};
use super::*;
use crate::workspace;
use gpui::{ListAlignment, ListState, list};

const ICON_RAIL_WIDTH: f32 = 48.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ProjectRailRow {
    Monos,
    Heading(&'static str),
    Group(String),
    Project {
        path: String,
        grouped: bool,
    },
    // Tree view only; see project_rail_tree.rs. `last` marks a project's final
    // child, which carries the gap before the next project.
    Session {
        project: String,
        id: i64,
        last: bool,
    },
    Terminal {
        project: String,
        source: RailTerminal,
        nested: bool,
        last: bool,
    },
    /// "N more…": the project's sessions past the tree's limit, or (with
    /// `worktree`) those of an open worktree. A click lists more of them in
    /// place; `extra` is how many it has listed so far, which "Show less"
    /// takes back.
    More {
        project: String,
        hidden: usize,
        extra: usize,
        worktree: Option<String>,
        last: bool,
    },
    // The project's worktrees (project_rail_worktrees.rs): a worktree, a
    // session listed under an open worktree, and a creation in progress.
    Worktree {
        project: String,
        path: String,
        sessions: usize,
        last: bool,
    },
    WorktreeSession {
        project: String,
        id: i64,
        last: bool,
    },
    /// A folder of the project's sessions (chats.rs), `sessions` of them
    /// listed. Its sessions follow as `WorktreeSession` rows while it is open.
    Folder {
        project: String,
        id: String,
        sessions: usize,
        last: bool,
    },
    PendingWorktree {
        project: String,
        id: u64,
        last: bool,
    },
    /// "New session" under an open project that lists nothing else, so an
    /// empty project still opens to something.
    NewSession {
        project: String,
        last: bool,
    },
    /// A running subagent under the session that spawned it, while that
    /// session's child list is open. `nested` follows a worktree session.
    Subagent {
        project: String,
        session: i64,
        id: String,
        nested: bool,
        last: bool,
    },
    Gap,
    Empty,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RailTerminal {
    Dock(usize),
    Pane(i64),
}
/// One section's rows in the tool panel or the left column, with their own
/// scroll position. It is kept while another tab is in front or the section is back in the sidebar.
struct SectionList {
    state: ListState,
    rows: Vec<ProjectRailRow>,
}
/// Where a section can be drawn beside the sidebar's own list.
const SECTION_HOSTS: [ToolHost; 2] = [ToolHost::Panel, ToolHost::Column];

pub(super) struct ProjectRailList {
    owner: gpui::WeakEntity<Shell>,
    /// The sidebar's own list.
    pub(super) state: ListState,
    /// Every row being drawn: the sidebar's, then those of the sections in the
    /// tool panel and the left column. A project is in one section only, so
    /// each row is here once and what looks a row up need not know which side
    /// draws it. Only the moved session list names the projects again, over
    /// their sessions (`in_sessions`).
    pub(super) rows: Vec<ProjectRailRow>,
    /// Where the rows of each of `SECTION_HOSTS` start in `rows`.
    starts: [usize; 2],
    /// The section each of `SECTION_HOSTS` draws.
    hosted: [Option<RailSection>; 2],
    /// The sections in the sidebar's list.
    placed: Vec<RailSection>,
    section_lists: HashMap<RailSection, SectionList>,
    /// Whether the sidebar shows its list, not a tool or the compact rail.
    sidebar_drawn: bool,
    /// Whether the row being drawn is one of the moved session list.
    pub(super) drawing_sessions: bool,
    compact: bool,
    pub(super) bounds: HashMap<String, AnchorSlot>,
    group_bounds: HashMap<String, AnchorSlot>,
    /// Each expanded project's last child, to measure its whole block.
    pub(super) child_bounds: HashMap<String, AnchorSlot>,
    /// Session and folder rows, for a drag in the tree to land on.
    pub(super) row_bounds: HashMap<super::project_rail_drag::TreeRow, AnchorSlot>,
    shifts: HashMap<String, TabShift>,
    settling: Option<String>,
    skip_click: bool,
}
impl ProjectRailList {
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        let owner = cx.weak_entity();
        Self {
            state: Self::list_state(&owner),
            owner,
            rows: Vec::new(),
            starts: [0; 2],
            hosted: [None; 2],
            placed: RailSection::LISTED.to_vec(),
            section_lists: HashMap::new(),
            sidebar_drawn: false,
            drawing_sessions: false,
            compact: false,
            bounds: HashMap::new(),
            group_bounds: HashMap::new(),
            child_bounds: HashMap::new(),
            row_bounds: HashMap::new(),
            shifts: HashMap::new(),
            settling: None,
            skip_click: false,
        }
    }
    fn list_state(owner: &gpui::WeakEntity<Shell>) -> ListState {
        let state = ListState::new(0, ListAlignment::Top, px(96.));
        let owner = owner.clone();
        state.set_scroll_handler(move |_, _, cx| {
            let _ = owner.update(cx, |this, cx| {
                this.project_rail_list.forget_bounds();
                this.projects_frame.update(cx, |_, cx| cx.notify());
            });
        });
        state
    }
    /// Rows are measured again where they are drawn next.
    fn forget_bounds(&self) {
        for bounds in (self.bounds.values())
            .chain(self.group_bounds.values())
            .chain(self.child_bounds.values())
            .chain(self.row_bounds.values())
        {
            bounds.set(None);
        }
    }
    /// Takes the sidebar's rows and those of the section that each of
    /// `SECTION_HOSTS` draws. `placed` are the sections in the sidebar's list.
    fn update(
        &mut self,
        sidebar: Vec<ProjectRailRow>,
        placed: Vec<RailSection>,
        hosted: [Option<(RailSection, Vec<ProjectRailRow>)>; 2],
        compact: bool,
    ) {
        let sections = hosted.each_ref().map(|h| h.as_ref().map(|(s, _)| *s));
        if self.placed != placed || self.hosted != sections {
            self.placed = placed;
            self.hosted = sections;
            self.forget_bounds();
        }
        let old_sidebar = self.starts[0];
        let splice_sidebar = self.rows[..old_sidebar] != sidebar[..];
        if compact != self.compact {
            self.state.reset(sidebar.len());
        } else if splice_sidebar {
            splice_rows(&self.state, &self.rows[..old_sidebar], &sidebar);
        }
        let mut rows = sidebar;
        let mut starts = [0; 2];
        for (start, hosted) in starts.iter_mut().zip(hosted) {
            *start = rows.len();
            let Some((section, new)) = hosted else {
                continue;
            };
            let owner = &self.owner;
            let list = (self.section_lists.entry(section)).or_insert_with(|| SectionList {
                state: Self::list_state(owner),
                rows: Vec::new(),
            });
            if list.rows != new {
                splice_rows(&list.state, &list.rows, &new);
                list.rows.clone_from(&new);
            }
            rows.extend(new);
        }
        let same = self.starts == starts && self.rows == rows;
        // Rows that moved or left are measured again where they are drawn.
        if compact != self.compact || !same {
            for bounds in self.row_bounds.values() {
                bounds.set(None);
            }
        }
        self.compact = compact;
        self.starts = starts;
        self.rows = rows;
        // The global Mono roster is one naturally sized item, not a project
        // card. Its row count can change without the project list changing.
        if self.rows.first() == Some(&ProjectRailRow::Monos) {
            self.state.remeasure_items(0..1);
        }
    }
    /// Whether `rows[ix]` belongs to the session list moved out of the tree.
    pub(super) fn in_sessions(&self, ix: usize) -> bool {
        (0..SECTION_HOSTS.len()).any(|slot| {
            let end = (self.starts.get(slot + 1).copied()).unwrap_or(self.rows.len());
            self.hosted[slot] == Some(RailSection::Sessions)
                && (self.starts[slot]..end).contains(&ix)
        })
    }
    /// The key a project's row or last child is measured under. The session
    /// list has its own, as the sidebar can draw the project at the same time.
    pub(super) fn bounds_key(path: &str, sessions: bool) -> String {
        if sessions {
            format!("sessions\0{path}")
        } else {
            path.to_owned()
        }
    }
    /// Where `host` is in `SECTION_HOSTS`.
    fn slot(host: ToolHost) -> Option<usize> {
        SECTION_HOSTS.iter().position(|h| *h == host)
    }
    /// The list of the section that `host` draws, and where its rows start.
    fn hosted_state(&self, host: ToolHost) -> Option<(&ListState, usize)> {
        let slot = Self::slot(host)?;
        let list = self.section_lists.get(&self.hosted[slot]?)?;
        Some((&list.state, self.starts[slot]))
    }
    /// The drawn list whose column holds `x`: a moved section's or the
    /// sidebar's.
    fn state_at(&self, x: Pixels) -> Option<&ListState> {
        let drawn = self.sidebar_drawn.then_some(&self.state);
        (SECTION_HOSTS.into_iter())
            .filter_map(|host| Some(self.hosted_state(host)?.0))
            .chain(drawn)
            .find(|state| {
                let bounds = state.viewport_bounds();
                bounds.size.height > px(0.) && x >= bounds.left() && x <= bounds.right()
            })
    }
}
/// Takes the sessions out of a project's rows, while the session list is
/// elsewhere. Its worktrees and terminals stay.
fn without_sessions(rows: &mut Vec<ProjectRailRow>) {
    rows.retain(|row| {
        matches!(
            row,
            ProjectRailRow::Terminal { .. }
                | ProjectRailRow::Worktree { .. }
                | ProjectRailRow::PendingWorktree { .. }
        )
    });
    if let Some(row) = rows.last_mut() {
        super::project_rail_worktrees::mark_last(row);
    }
}
/// Leaves what `without_sessions` takes out: the sessions, with the worktrees
/// they are listed under.
fn only_sessions(rows: &mut Vec<ProjectRailRow>) {
    rows.retain(|row| {
        !matches!(
            row,
            ProjectRailRow::Terminal { .. } | ProjectRailRow::PendingWorktree { .. }
        )
    });
    let holds =
        |row: Option<&ProjectRailRow>| row.is_some_and(super::project_rail_tree::is_worktree_child);
    let empty: Vec<bool> = (rows.iter().enumerate())
        .map(|(ix, row)| matches!(row, ProjectRailRow::Worktree { .. }) && !holds(rows.get(ix + 1)))
        .collect();
    let mut empty = empty.into_iter();
    rows.retain(|_| !empty.next().unwrap_or(false));
    if let Some(row) = rows.last_mut() {
        super::project_rail_worktrees::mark_last(row);
    }
}
/// Tells a list which rows changed, so the others keep their heights and the
/// scroll position.
fn splice_rows(state: &ListState, old: &[ProjectRailRow], new: &[ProjectRailRow]) {
    if old == new {
        return;
    }
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = (old[prefix..].iter().rev())
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    state.splice(prefix..old.len() - suffix, new.len() - prefix - suffix);
}
pub(super) struct ProjectRailDrag {
    path: String,
    group: bool,
    order: Vec<String>,
    bounds: Vec<Bounds<Pixels>>,
    from: usize,
    to: usize,
    origin: Point<Pixels>,
    offset: Pixels,
    active: bool,
}
impl ProjectRailDrag {
    /// Variable-height groups keep their full measured block when they move.
    fn layout(&self, to: usize) -> Vec<Pixels> {
        let mut order: Vec<_> = (0..self.order.len()).collect();
        let moved = order.remove(self.from);
        order.insert(to, moved);
        let gap = self
            .bounds
            .get(1)
            .map_or(px(0.), |b| b.top() - self.bounds[0].bottom());
        let mut top = self.bounds[0].top();
        let mut starts = vec![px(0.); self.order.len()];
        for ix in order {
            starts[ix] = top;
            top += self.bounds[ix].size.height + gap;
        }
        starts
    }
}
fn rail_shift_key(id: &str, group: bool) -> String {
    format!("{}:{id}", if group { "group" } else { "project" })
}
struct ProjectTooltip(String);
impl Render for ProjectTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(pane_fill())
            .border_1()
            .border_color(content(0.15))
            .text_size(px(12.))
            .text_color(content(1.))
            .child(self.0.clone())
    }
}
/// How long the pointer rests on the Sessions button before its list
/// opens, and how often the open list checks that the pointer is still there.
const RAIL_SESSIONS_OPEN_MS: u64 = 200;
const RAIL_SESSIONS_WATCH_MS: u64 = 120;

/// Where the compact rail's Explorer and Changes are when the tree is on.
/// The compact rail's button of a key, for the session list, Explorer and
/// Changes.
fn rail_tab(key: &str) -> Option<ClassicSidebarTab> {
    match key {
        TOOL_FILES => Some(ClassicSidebarTab::Files),
        TOOL_CHANGES => Some(ClassicSidebarTab::Changes),
        key => (RailSection::from_key(key) == Some(RailSection::Sessions))
            .then_some(ClassicSidebarTab::Sessions),
    }
}
fn rail_panel_tab(tab: ClassicSidebarTab) -> Option<crate::right_panel::RightTab> {
    match tab {
        ClassicSidebarTab::Sessions => None,
        ClassicSidebarTab::Files => Some(crate::right_panel::RightTab::Files),
        ClassicSidebarTab::Changes => Some(crate::right_panel::RightTab::Changes),
    }
}
impl Shell {
    fn open_rail_sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = Anchor::Slot(self.rail_sessions_anchor.clone());
        self.open_menu(MenuTarget::RailSessions, anchor, window, cx);
    }
    /// The pointer came to rest on the Sessions button, or left it. The
    /// list opens after a moment, so that crossing the rail does not flash
    /// it, and closes once the pointer has left both the button and the list.
    fn hover_rail_sessions(&mut self, hovering: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !hovering {
            if !self.menu_open(&MenuTarget::RailSessions) {
                self.rail_sessions_hover = None;
            }
            return;
        }
        if self.rail_sessions_hover.is_some() || self.menu.is_some() {
            return;
        }
        self.rail_sessions_hover = Some(cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            let wait = |millis: u64| executor.timer(std::time::Duration::from_millis(millis));
            wait(RAIL_SESSIONS_OPEN_MS).await;
            let opened = this.update_in(cx, |this, window, cx| {
                if this.menu.is_none() {
                    this.open_rail_sessions(window, cx);
                }
                this.menu_open(&MenuTarget::RailSessions)
            });
            let mut away = 0;
            while matches!(opened, Ok(true)) && away < 3 {
                wait(RAIL_SESSIONS_WATCH_MS).await;
                let Ok(over) = this.update_in(cx, |this, window, cx| {
                    this.rail_sessions_under(window.mouse_position(), cx)
                }) else {
                    return;
                };
                match over {
                    // Closed some other way: nothing left to watch.
                    None => break,
                    Some(true) => away = 0,
                    Some(false) => away += 1,
                }
            }
            let _ = this.update_in(cx, |this, _, cx| {
                this.rail_sessions_hover = None;
                if away >= 3 && this.menu_open(&MenuTarget::RailSessions) {
                    this.close_menu(cx);
                }
            });
        }));
    }
    /// Whether the pointer is on the Sessions button or its open list;
    /// `None` when the list is not open.
    fn rail_sessions_under(&self, at: Point<Pixels>, cx: &App) -> Option<bool> {
        let open = (self.menu.as_ref()).filter(|m| m.target == MenuTarget::RailSessions)?;
        // A little slack, for the gap between the button and the list.
        let near = |bounds: Option<Bounds<Pixels>>| {
            bounds.is_some_and(|bounds| bounds.dilate(px(10.)).contains(&at))
        };
        Some(
            near(self.rail_sessions_anchor.get())
                || near(open.menu.read(cx).surface_region().get()),
        )
    }
    /// The sessions the tree lists, as a list to pick from: each project
    /// with its sessions under it, opened and closed like the tree's.
    pub(super) fn rail_sessions_menu_items(&self, cx: &App) -> Vec<MenuItem> {
        let pinned = &self.workspace.project_rail_pinned;
        let projects = &self.workspace.projects;
        let ordered = (projects.iter().filter(|p| pinned.contains(*p)))
            .chain(projects.iter().filter(|p| !pinned.contains(*p)))
            .filter(|p| !self.workspace.archived_projects.contains(*p));
        let mut items: Vec<MenuItem> = Vec::new();
        for project in ordered {
            let expanded = self.project_rail_expanded(project);
            items.push(
                MenuAction::new(
                    format!("rail-project:{project}"),
                    self.project_label(project),
                )
                .icon(if expanded {
                    "chevron-down"
                } else {
                    "chevron-right"
                })
                .keep_open()
                .into(),
            );
            if !expanded {
                continue;
            }
            let mut sessions = 0;
            for row in self.project_rail_children(project, cx) {
                match row {
                    ProjectRailRow::Session { id, .. } => {
                        sessions += 1;
                        let meta = self.session_metadata(id, cx);
                        let provider = socode_core::provider::Kind::from_id(&meta.summary.provider);
                        items.push(
                            MenuAction::new(format!("rail-session:{id}"), meta.display_title())
                                .image(provider.id())
                                .indent(16.)
                                .checked(self.workspace.active == Some(id))
                                .into(),
                        );
                    }
                    ProjectRailRow::More {
                        hidden,
                        worktree: None,
                        ..
                    } if hidden > 0 => items.push(
                        MenuAction::new("rail-more", format!("{hidden} more in the tree"))
                            .indent(16.)
                            .disabled(true)
                            .into(),
                    ),
                    _ => {}
                }
            }
            if sessions == 0 {
                items.push(
                    MenuAction::new("rail-empty", "No sessions")
                        .indent(16.)
                        .disabled(true)
                        .into(),
                );
            }
        }
        if items.is_empty() {
            items.push(MenuItem::Note("No projects yet.".into()));
        }
        items
    }
    /// The compact rail's three buttons with the tree on. There is no
    /// sessions column to switch then: Sessions lists them in a menu of
    /// its own, and the other two show (or, when already shown, close)
    /// their tab of the right panel.
    fn open_rail_tab_with_tree(
        &mut self,
        tab: ClassicSidebarTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel_tab) = rail_panel_tab(tab) else {
            self.rail_sessions_hover = None;
            if self.menu_open(&MenuTarget::RailSessions) {
                self.close_menu(cx);
            } else {
                self.open_rail_sessions(window, cx);
            }
            return;
        };
        self.toggle_tool_panel(panel_tab, false, window, cx);
    }
    pub(super) fn project_rail_drawn_width(&self) -> f32 {
        if !self.workspace.classic_layout {
            0.
        } else if self.workspace.project_rail_open || self.settings_fill_window() {
            self.workspace.project_rail_width
        } else {
            ICON_RAIL_WIDTH
        }
    }
    pub(super) fn toggle_primary_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The classic layout's settings stand in for the project rail and
        // can't be hidden.
        if self.settings_fill_window() && self.workspace.classic_layout {
            return;
        }
        if self.workspace.classic_layout && !self.settings_fill_window() {
            if self.workspace.project_rail_open {
                self.release_sidebar_tool_focus(window, cx);
            }
            self.workspace.project_rail_open = !self.workspace.project_rail_open;
            self.project_resize = None;
            self.fit_sidebar(cx);
            self.sync_right_panel(cx);
            self.persist(cx);
            self.invalidate_chrome(cx);
            cx.notify();
        } else {
            self.toggle_sidebar(window, cx);
        }
    }
    pub(super) fn project_rail_frame(&self, cx: &mut Context<Self>) -> AnyElement {
        let width = self.project_rail_drawn_width();
        let on_right = self.sidebar_on_right();
        let frame = div()
            .id("project-rail-frame")
            .debug_selector(|| "project-rail-frame".into())
            .relative()
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .map(|d| {
                if on_right {
                    d.border_l_1()
                } else {
                    d.border_r_1()
                }
            })
            // Browser mode's sidebar runs into the frame around its page.
            .border_color(content(0.07 * (1. - self.browser_presence())))
            .child(
                self.projects_frame
                    .clone()
                    .cached(StyleRefinement::default().w(px(width - 1.)).h_full()),
            )
            .when(
                self.workspace.project_rail_open && !self.settings_fill_window(),
                |d| {
                    d.child(
                        div()
                            .id("project-rail-resize")
                            .debug_selector(|| "project-rail-resize".into())
                            .group("resize-handle")
                            .role(Role::Splitter)
                            .aria_label("Resize project sidebar")
                            .absolute()
                            .map(|d| {
                                if on_right {
                                    d.left(px(-3.5))
                                } else {
                                    d.right(px(-3.5))
                                }
                            })
                            .top_0()
                            .bottom_0()
                            .w(px(6.))
                            .cursor(CursorStyle::ResizeLeftRight)
                            .child(resize_border(true, self.project_resize.is_some()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                                    this.project_resize =
                                        Some((e.position.x, this.workspace.project_rail_width));
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                                if event.click_count() == 2 {
                                    this.workspace.project_rail_width =
                                        workspace::PROJECT_RAIL_DEFAULT_WIDTH;
                                    this.fit_sidebar(cx);
                                    this.persist(cx);
                                    this.invalidate_chrome(cx);
                                    cx.notify();
                                }
                            })),
                    )
                },
            )
            .into_any_element();
        if cfg!(target_os = "macos")
            && !on_right
            && !self.workspace.project_rail_open
            && !self.settings_fill_window()
            && (self.classic_surface_open(cx) || self.strips_titlebar)
        {
            // Destination headers, or the group strips as the title bar,
            // live beside the rail. Keep its divider below
            // the traffic lights, at the same height as the sessions view.
            div()
                .w(px(width))
                .h_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .child(
                    titlebar_drag_area()
                        .w_full()
                        .h(px(TITLE_BAR_HEIGHT))
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(content(0.07)),
                )
                .child(div().flex_1().min_h_0().child(frame))
                .into_any_element()
        } else {
            frame
        }
    }
    pub(super) fn project_rail(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let compact = !self.workspace.project_rail_open && !self.settings_fill_window();
        let header = titlebar_drag_area().h(px(TITLE_BAR_HEIGHT)).flex_shrink_0();
        if self.settings_fill_window() {
            let nav = self.sidebar(cx);
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(header)
                .child(nav)
                .into_any();
        }
        // Each mode's body slides beside the others (docs/native/modes.md);
        // the header, live agents and footer stay put.
        let width = self.project_rail_drawn_width() - 1.;
        let body = self.mode_slider(
            width,
            window,
            |this, stop, window, cx| match stop.mode {
                crate::modes::AppMode::Dev => {
                    this.project_rail_dev_body(compact, width, window, cx)
                }
                crate::modes::AppMode::Browser => this.browse_sidebar(compact, cx),
                crate::modes::AppMode::Sprint => this.sprint_rail_body(compact, cx),
                crate::modes::AppMode::Plugin(id) => {
                    crate::plugin_views::surfaces::rail_body(id, compact)
                }
            },
            cx,
        );
        if compact {
            let show_header = !cfg!(target_os = "macos")
                || (self.sidebar_on_right()
                    && !(self.classic_titlebar_spans_window(cx) && !self.strips_titlebar));
            return div()
                .id("project-rail")
                .debug_selector(|| "project-rail".into())
                .role(Role::Navigation)
                .aria_label("Project shortcuts")
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .overflow_hidden()
                .when(show_header, |d| d.child(header))
                .child(body)
                .child(
                    div()
                        .w_full()
                        .py(px(6.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.))
                        .child(self.mode_bar(true, cx)),
                )
                .child(self.mode_swipe_catcher(cx))
                .into_any();
        }
        div()
            .id("project-rail")
            .debug_selector(|| "project-rail".into())
            .role(Role::Navigation)
            .aria_label("Projects")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(!self.classic_titlebar_spans_window(cx), |d| d.child(header))
            .child(body)
            .children(self.live_agents_preview(cx))
            .child(self.project_rail_footer(compact, cx))
            .child(self.mode_swipe_catcher(cx))
            .into_any_element()
    }
    /// Tab row drawn under the sidebar's header when the sidebar holds at least
    /// one visible tool: first the non-draggable tab for the sidebar's own list
    /// ("Projects", or "Home" while that section is in the panel), then the tools placed in the sidebar in order.
    fn sidebar_tool_tabs(
        &self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use super::panel_places::tab_from_key;
        use crate::right_panel::RightTab;
        if !self.sidebar_tool_tabs_shown(cx) {
            self.layout_drag.sidebar_tabs_bar.set(None);
            return None;
        }
        let extras = self.active_extra_keys(cx);
        let hidden = self.hidden_tab_keys();
        let visible_keys =
            self.workspace
                .panel_places
                .visible_tabs(ToolHost::Sidebar, &extras, &hidden);
        if visible_keys.is_empty() {
            self.layout_drag.sidebar_tabs_bar.set(None);
            return None;
        }
        let extra_tabs = crate::code_shell::panel_tabs::tabs(cx);
        let tabs: Vec<(&'static str, &'static str, &'static str, RightTab)> = visible_keys
            .into_iter()
            .filter_map(|key| {
                let tab = tab_from_key(key, &extras)?;
                let (id, label, path) = match tab {
                    RightTab::Files => ("sidebar-tab-explorer", "Explorer", "file-script"),
                    RightTab::Graph => ("sidebar-tab-history", "History", "clock"),
                    RightTab::Worktrees => ("sidebar-tab-worktrees", "Worktrees", "layers-01"),
                    RightTab::Changes => ("sidebar-tab-changes", "Changes", "git-branch"),
                    RightTab::Extra(extra) => {
                        let info = extra_tabs.iter().find(|e| e.id == extra.0)?;
                        (info.id, info.title, info.icon)
                    }
                };
                Some((id, label, path, tab))
            })
            .collect();
        let total = 1 + tabs.len();
        let available = (width - 12.).max(crate::right_panel::tab_icons_width(total));
        let label_max = crate::right_panel::tab_label_width(available, total);
        let current = self.sidebar_active_tool(cx);
        let projects_selected = current.is_none();
        let changes_dot = self.git.read(cx).has_changes();
        let progress = current.and_then(|cur| {
            self.sidebar_tab_reveal
                .as_ref()
                .and_then(|r| r.progress(cur, window, cx))
        });

        let (list_label, list_icon) = match self.section_host(RailSection::Projects) {
            ToolHost::Sidebar => ("Projects", "folder"),
            ToolHost::Panel | ToolHost::Column => ("Home", "home-01"),
        };
        let projects_tab = crate::project_tabs::tab_button(
            "sidebar-tab-projects",
            crate::project_tabs::TabLabel::from(list_label).max_width(label_max),
            list_icon,
            projects_selected,
            false,
            if projects_selected { 1. } else { 0. },
            window,
        )
        .tooltip(tip(list_label))
        .on_click(cx.listener(|this, _, window, cx| this.select_sidebar_list(window, cx)));

        let tool_tabs = tabs.into_iter().map(|(id, label, path, tab)| {
            let selected = current == Some(tab);
            let unfolded = match progress {
                Some((_, p)) if selected => p,
                Some((closing, p)) if tab == closing => 1. - p,
                _ if selected => 1.,
                _ => 0.,
            };
            let tab_key = tab.key().to_owned();
            let drag_item = DraggedLayoutItem::tool(tab_key.clone(), label, path);
            crate::project_tabs::tab_button(
                id,
                crate::project_tabs::TabLabel::from(label).max_width(label_max),
                path,
                selected,
                tab == RightTab::Changes && changes_dot,
                unfolded,
                window,
            )
            .tooltip(tip(label))
            .relative()
            .child(
                self.layout_drag
                    .tab_slot(ToolHost::Sidebar, tab.key())
                    .probe(),
            )
            .on_drag(drag_item, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, _, cx| {
                    if let Some(panel) = this.right_panel.clone() {
                        panel.update(cx, |p, cx| p.close_extra(tab, cx));
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event, window, cx| {
                    this.open_panel_tab_menu(
                        ToolHost::Sidebar,
                        Some(tab_key.clone()),
                        event,
                        window,
                        cx,
                    )
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_tool(tab, true, window, cx);
            }))
        });

        Some(
            div()
                .id("sidebar-tool-tabs")
                .debug_selector(|| "sidebar-tool-tabs".into())
                .role(Role::TabList)
                .aria_label("Sidebar tools")
                .relative()
                .w_full()
                .h(px(32.))
                .px(px(6.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(2.))
                .overflow_hidden()
                .border_b_1()
                .border_color(crate::right_panel::stroke())
                .child(self.layout_drag.sidebar_tabs_bar.probe())
                .child(projects_tab)
                .children(tool_tabs)
                .into_any_element(),
        )
    }

    /// Dev mode's part of the rail: the navigation and the projects, or a tool
    /// hosted inside the sidebar, or the compact rail's shortcuts.
    fn project_rail_dev_body(
        &mut self,
        compact: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.project_rail_list.sidebar_drawn = false;
        if compact {
            self.layout_drag.sidebar_tabs_bar.set(None);
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .child(self.project_rail_compact_actions(cx))
                .child(
                    div()
                        .id("project-rail-compact-room")
                        .debug_selector(|| "project-rail-compact-room".into())
                        .w_full()
                        .min_h(px(8.))
                        .flex_1()
                        .on_drag(DraggedLayoutItem::sidebar(), |dragged, _, _, cx| {
                            cx.new(|_| dragged.clone())
                        })
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.open_menu(
                                    MenuTarget::SidebarPosition,
                                    Anchor::Point(event.position),
                                    window,
                                    cx,
                                );
                            }),
                        ),
                )
                .into_any_element();
        }
        let tabs_row = self.sidebar_tool_tabs(width, window, cx);
        if let Some(tool) = self.sidebar_active_tool(cx)
            && let Some(panel) = self.right_panel.clone()
        {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .children(tabs_row)
                .child(
                    div()
                        .id("sidebar-tool-body")
                        .debug_selector(|| "sidebar-tool-body".into())
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(
                            panel
                                .read(cx)
                                .render_pane("sidebar-tool-pane", tool, 0., cx),
                        ),
                )
                .into_any_element();
        }
        self.prepare_project_rail(compact, cx);
        self.project_rail_list.sidebar_drawn = true;
        let owner = cx.weak_entity();
        let rows = list(self.project_rail_list.state.clone(), move |ix, _, cx| {
            owner
                .update(cx, |this, cx| this.project_rail_list_row(ix, compact, cx))
                .unwrap_or_else(|_| div().into_any())
        })
        .size_full();
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(tabs_row)
            .child(self.original_rail_navigation(cx))
            .child(
                div()
                    .id("project-rail-scroll")
                    .debug_selector(|| "project-rail-scroll".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .on_drag(DraggedLayoutItem::sidebar(), |dragged, _, _, cx| {
                        cx.new(|_| dragged.clone())
                    })
                    .child(rows),
            )
            .into_any_element()
    }
    /// The sections that have rows. Projects always does: without any it says
    /// so, and its heading adds one. So does the session list, which can start
    /// a session.
    pub(super) fn sections_with_rows(&self) -> Vec<RailSection> {
        let workspace = &self.workspace;
        RailSection::ALL
            .into_iter()
            .filter(|section| match section {
                RailSection::Sessions => true,
                RailSection::Chats => workspace.chats.is_some(),
                RailSection::Pinned => (workspace.projects.iter())
                    .any(|p| !workspace.is_chats(p) && workspace.project_rail_pinned.contains(p)),
                RailSection::Groups => !workspace.project_rail_groups.is_empty(),
                RailSection::Projects => true,
            })
            .collect()
    }
    /// Whether the sections can be moved: with the project rail, and not over
    /// a Mono, whose own panel is there then.
    pub(super) fn sections_movable(&self, cx: &App) -> bool {
        self.workspace.classic_layout && !self.mono_active(cx)
    }
    /// Where a section was put.
    pub(super) fn section_host(&self, section: RailSection) -> ToolHost {
        self.workspace.panel_places.host_of(section.key())
    }
    /// Whether the section is out of the sidebar now. Over a Mono all of them
    /// are in the sidebar's list; their places are kept.
    pub(super) fn section_moved(&self, section: RailSection, cx: &App) -> bool {
        self.sections_movable(cx) && self.section_host(section) != ToolHost::Sidebar
    }
    /// The keys of everything the sidebar has a place for now: its sections
    /// with rows and, beside the tree, its apps.
    pub(super) fn sidebar_item_keys(&self) -> Vec<&'static str> {
        let mut keys: Vec<_> = (self.sections_with_rows().into_iter())
            .map(RailSection::key)
            .collect();
        if self.project_rail_tree_on() {
            keys.extend(self.shown_sidebar_apps().into_iter().filter_map(app_key));
        }
        keys
    }
    /// The section the tool panel or the left column has in front, while it is
    /// drawn.
    pub(super) fn drawn_section(&self, host: ToolHost, cx: &App) -> Option<RailSection> {
        RailSection::from_tab(self.drawn_item(host, cx)?)
    }
    /// What the tool panel or the left column has in front, while it is drawn
    /// and not a Mono's.
    pub(super) fn drawn_item(
        &self,
        host: ToolHost,
        cx: &App,
    ) -> Option<crate::right_panel::RightTab> {
        let drawn = match host {
            ToolHost::Sidebar => false,
            ToolHost::Panel => self.right_panel_shown(cx),
            ToolHost::Column => self.column_shown(cx),
        };
        if !drawn || !self.sections_movable(cx) {
            return None;
        }
        self.selected_item(host, cx)
    }
    fn drawn_rail_sections(&self, cx: &App) -> [Option<RailSection>; 2] {
        SECTION_HOSTS.map(|host| self.drawn_section(host, cx))
    }
    /// Prepares the rows again when the sections belong elsewhere than they
    /// were last put, which a Mono or a panel closing changes. Returns whether
    /// they moved.
    pub(super) fn settle_sections(&mut self, cx: &App) -> bool {
        let list = &self.project_rail_list;
        let moved = list.hosted != self.drawn_rail_sections(cx)
            || (RailSection::LISTED.into_iter())
                .any(|s| list.placed.contains(&s) == self.section_moved(s, cx));
        if moved {
            self.prepare_project_rail(self.project_rail_list.compact, cx);
        }
        moved
    }
    /// Lets go of a section that lost its last row or an app taken out of the
    /// sidebar in Settings, or takes one that is back, as tools that leave and come back.
    pub(super) fn sync_rail_sections(&mut self, cx: &mut Context<Self>) {
        let sections = self.sidebar_item_keys();
        let Some(known) = self.rail_sections.replace(sections.clone()) else {
            return;
        };
        if known == sections {
            return;
        }
        self.sync_legacy_right_from_workspace(cx);
        let extras = self.active_extra_keys(cx);
        let hidden = self.hidden_tab_keys();
        self.workspace
            .panel_places
            .reconcile_selections(&extras, &hidden);
        self.workspace.sync_right_panel_from_places();
        self.sync_right_panel(cx);
        cx.notify();
    }
    /// The rows of the sidebar's list and of the sections drawn beside it.
    fn prepare_project_rail(&mut self, compact: bool, cx: &App) {
        let mut sidebar = Vec::new();
        if self.workspace.preferences.monos {
            sidebar.push(ProjectRailRow::Monos);
        }
        let placed: Vec<RailSection> = RailSection::LISTED
            .into_iter()
            .filter(|section| !self.section_moved(*section, cx))
            .collect();
        for section in &placed {
            sidebar.extend(self.rail_section_rows(*section, compact, cx));
        }
        let hosted = self.drawn_rail_sections(cx).map(|section| {
            section.map(|section| (section, self.rail_section_rows(section, false, cx)))
        });
        self.project_rail_list
            .update(sidebar, placed, hosted, compact);
    }
    /// A section's heading and rows, with those of its open projects, or
    /// nothing when it has none. The same rows on either side.
    fn rail_section_rows(
        &self,
        section: RailSection,
        compact: bool,
        cx: &App,
    ) -> Vec<ProjectRailRow> {
        let mut rows = Vec::new();
        let projects = || (self.workspace.projects.iter()).filter(|p| !self.workspace.is_chats(p));
        let pinned = |path: &String| self.workspace.project_rail_pinned.contains(path);
        let project = |path: &String| ProjectRailRow::Project {
            path: path.clone(),
            grouped: false,
        };
        match section {
            // What the rail's Sessions button lists: every project, the pinned
            // ones first, with its sessions under it. Its tab is its heading.
            RailSection::Sessions => {
                let shown = || {
                    (self.workspace.projects.iter())
                        .filter(|p| !self.workspace.archived_projects.contains(*p))
                };
                for path in (shown().filter(|p| pinned(p))).chain(shown().filter(|p| !pinned(p))) {
                    rows.push(project(path));
                    if self.project_rail_expanded(path) {
                        let mut sessions = self.project_rail_tree_children(path, cx);
                        only_sessions(&mut sessions);
                        rows.extend(sessions);
                    }
                }
                if rows.is_empty() {
                    rows.push(ProjectRailRow::Empty);
                }
                rows.push(ProjectRailRow::Gap);
                return rows;
            }
            // Chats leads the rail, above every section of the user's
            // projects. It has a heading of its own, like Monos above it, so
            // the Chats card does not read as one of the Monos.
            RailSection::Chats => rows.extend(self.workspace.chats.iter().map(project)),
            RailSection::Pinned => rows.extend(projects().filter(|p| pinned(p)).map(project)),
            RailSection::Groups => {
                for group in &self.workspace.project_rail_groups {
                    if !compact {
                        rows.push(ProjectRailRow::Group(group.id.clone()));
                    }
                    if compact || !group.collapsed {
                        rows.extend(
                            projects()
                                .filter(|p| {
                                    !pinned(p)
                                        && self.workspace.project_rail_assignments.get(*p)
                                            == Some(&group.id)
                                })
                                .map(|path| ProjectRailRow::Project {
                                    path: path.clone(),
                                    grouped: !compact,
                                }),
                        );
                    }
                }
            }
            RailSection::Projects => {
                let grouped = |path: &String| {
                    (self.workspace.project_rail_assignments.get(path)).is_some_and(|id| {
                        (self.workspace.project_rail_groups.iter()).any(|g| &g.id == id)
                    })
                };
                rows.extend(
                    projects()
                        .filter(|p| !pinned(p) && !grouped(p))
                        .map(project),
                );
                if rows.is_empty() && self.workspace.project_rail_groups.is_empty() {
                    rows.push(ProjectRailRow::Empty);
                }
            }
        }
        if rows.is_empty() && section != RailSection::Projects {
            return rows;
        }
        if !compact || section == RailSection::Projects {
            rows.insert(0, ProjectRailRow::Heading(section.label()));
        }
        rows.push(ProjectRailRow::Gap);
        if !compact && self.project_rail_tree_on() {
            let sessions_moved = self.section_moved(RailSection::Sessions, cx);
            let mut tree = Vec::with_capacity(rows.len());
            for row in rows {
                let open = match &row {
                    ProjectRailRow::Project { path, .. } if self.project_rail_expanded(path) => {
                        Some(path.clone())
                    }
                    _ => None,
                };
                tree.push(row);
                if let Some(path) = open {
                    let mut children = self.project_rail_tree_children(&path, cx);
                    if sessions_moved {
                        without_sessions(&mut children);
                    }
                    tree.extend(children);
                }
            }
            rows = tree;
        }
        rows
    }
    /// The body of a section's tab in the tool panel or the left column: its
    /// rows as the sidebar draws them, under the heading with its buttons.
    pub(super) fn hosted_section(&mut self, host: ToolHost, cx: &mut Context<Self>) -> AnyElement {
        self.prepare_project_rail(false, cx);
        let Some((state, _)) = self.project_rail_list.hosted_state(host) else {
            return div().into_any_element();
        };
        let state = state.clone();
        let owner = cx.weak_entity();
        let rows = list(state, move |ix, _, cx| {
            owner
                .update(cx, |this, cx| {
                    let start = this.project_rail_list.hosted_state(host).map(|(_, s)| s);
                    match start {
                        Some(start) => this.project_rail_list_row(start + ix, false, cx),
                        None => div().into_any(),
                    }
                })
                .unwrap_or_else(|_| div().into_any())
        })
        .size_full();
        let sessions = self.drawn_section(host, cx) == Some(RailSection::Sessions);
        div()
            .id("panel-section")
            .debug_selector(move || {
                match host {
                    _ if sessions => "sessions-section",
                    ToolHost::Column => "column-section",
                    _ => "panel-section",
                }
                .into()
            })
            .role(Role::Navigation)
            .aria_label(if sessions { "Sessions" } else { "Projects" })
            .size_full()
            .pt_1()
            .child(rows)
            .into_any_element()
    }
    fn project_rail_list_row(
        &mut self,
        ix: usize,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.project_rail_list.rows.get(ix).cloned() else {
            return div().into_any();
        };
        self.project_rail_list.drawing_sessions = self.project_rail_list.in_sessions(ix);
        let row_gap = matches!(
            self.project_rail_list.rows.get(ix + 1),
            Some(ProjectRailRow::Project { .. })
        );
        let child = |row: Option<&ProjectRailRow>| {
            matches!(
                row,
                Some(
                    ProjectRailRow::Session { .. }
                        | ProjectRailRow::Terminal { .. }
                        | ProjectRailRow::More { .. }
                        | ProjectRailRow::Worktree { .. }
                        | ProjectRailRow::WorktreeSession { .. }
                        | ProjectRailRow::Folder { .. }
                        | ProjectRailRow::PendingWorktree { .. }
                        | ProjectRailRow::NewSession { .. }
                        | ProjectRailRow::Subagent { .. }
                )
            )
        };
        // In the tree each project is a card; cards that follow one another
        // stand apart.
        let previous = ix
            .checked_sub(1)
            .and_then(|ix| self.project_rail_list.rows.get(ix));
        let card_gap = matches!(previous, Some(ProjectRailRow::Project { .. })) || child(previous);
        let has_children = child(self.project_rail_list.rows.get(ix + 1));
        match row {
            ProjectRailRow::Monos => self
                .monos
                .clone()
                .map(|m| m.update(cx, |m, cx| m.project_navigation_rail(compact, cx)))
                .unwrap_or_else(|| div().into_any()),
            ProjectRailRow::Heading(label) => self.project_rail_heading(label, compact, cx),
            ProjectRailRow::Project { path, grouped } => self.project_rail_row(
                ix,
                path,
                compact,
                grouped,
                (row_gap, card_gap, has_children),
                cx,
            ),
            ProjectRailRow::Group(id) => self.project_rail_group_header(id, cx),
            row @ (ProjectRailRow::Session { .. }
            | ProjectRailRow::Terminal { .. }
            | ProjectRailRow::More { .. }
            | ProjectRailRow::Worktree { .. }
            | ProjectRailRow::WorktreeSession { .. }
            | ProjectRailRow::Folder { .. }
            | ProjectRailRow::PendingWorktree { .. }
            | ProjectRailRow::NewSession { .. }
            | ProjectRailRow::Subagent { .. }) => self.project_rail_child_row(ix, row, cx),
            ProjectRailRow::Gap => div().h(px(8.)).into_any(),
            ProjectRailRow::Empty => div()
                .px_4()
                .pb_1()
                .text_size(px(11.))
                .line_height(px(13.75))
                .text_color(content(0.4))
                .when(!compact, |d| d.child("No projects yet"))
                .into_any(),
        }
    }
    fn project_rail_heading(
        &self,
        label: &'static str,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("rail-heading-{}", label.to_lowercase()));
        div()
            .id(id.clone())
            .debug_selector(move || id.to_string())
            .w_full()
            .h(px(30.))
            .pl(px(10.))
            .pr_3()
            .pt_1()
            .pb(px(6.))
            .flex()
            .items_center()
            .gap_1()
            .map(|d| {
                // A heading carries its own section; the room below the list
                // and the sidebar's toggle carry the whole sidebar.
                let Some(section) =
                    RailSection::from_label(label).filter(|_| self.sections_movable(cx))
                else {
                    return d.on_drag(DraggedLayoutItem::sidebar(), |dragged, _, _, cx| {
                        cx.new(|_| dragged.clone())
                    });
                };
                d.on_drag(DraggedLayoutItem::section(section), |dragged, _, _, cx| {
                    cx.new(|_| dragged.clone())
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        this.open_menu(
                            MenuTarget::RailSection(section),
                            Anchor::Point(event.position),
                            window,
                            cx,
                        );
                    }),
                )
            })
            .when(compact, |d| d.px(px(14.)))
            .when(!compact, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_1()
                        .text_size(px(12.))
                        .line_height(px(20.))
                        .text_color(content(0.5))
                        .child(label),
                )
            })
            .when(label == crate::chats::NAME, |d| {
                d.children(self.workspace.chats.clone().map(|path| {
                    icon_button("rail-new-chat", "New chat", "plus")
                        .debug_selector(|| "rail-new-chat".into())
                        .size(px(20.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.new_chat_from_rail(&path, window, cx);
                        }))
                }))
            })
            .when(label == "Groups", |d| {
                d.child(
                    icon_button("rail-new-project-group", "New project group", "folder-tree")
                        .size(px(20.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, e: &gpui::ClickEvent, w, cx| {
                            let id = this.create_project_rail_group(None, cx);
                            this.open_menu(
                                MenuTarget::ProjectRailGroup(id),
                                Anchor::Point(e.position()),
                                w,
                                cx,
                            );
                        })),
                )
            })
            .when(label == "Projects" && self.project_rail_tree_on(), |d| {
                d.child(self.sidebar_filter_button(cx))
            })
            .when(label == "Projects", |d| {
                let anchor = AnchorSlot::default();
                d.child(
                    icon_button("rail-open-project", "Open project", "plus")
                        .debug_selector(|| "rail-open-project".into())
                        .child(anchor.probe())
                        .aria_expanded(self.menu_open(&MenuTarget::ProjectRailAdd))
                        .size(px(20.))
                        .when(self.menu_open(&MenuTarget::ProjectRailAdd), |d| {
                            d.bg(content(0.08)).text_color(content(1.))
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.menu_open(&MenuTarget::ProjectRailAdd) {
                                this.close_menu(cx);
                            } else {
                                this.open_menu(
                                    MenuTarget::ProjectRailAdd,
                                    Anchor::Slot(anchor.clone()),
                                    window,
                                    cx,
                                );
                            }
                        })),
                )
            })
            // The rail's way to the Sidebar options menu, which otherwise
            // lives only in the Focused layout's session sidebar header.
            .when(label == "Projects", |d| {
                let anchor = AnchorSlot::default();
                let open = self.menu_open(&MenuTarget::SidebarOptions);
                d.child(
                    icon_button("rail-sidebar-options", "Sidebar options", "more-horizontal")
                        .debug_selector(|| "rail-sidebar-options".into())
                        .child(anchor.probe())
                        .aria_expanded(open)
                        .size(px(20.))
                        .when(open, |d| d.bg(content(0.08)).text_color(content(1.)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.menu_open(&MenuTarget::SidebarOptions) {
                                this.close_menu(cx);
                            } else {
                                this.open_menu(
                                    MenuTarget::SidebarOptions,
                                    Anchor::Slot(anchor.clone()),
                                    window,
                                    cx,
                                );
                            }
                        })),
                )
            })
            .into_any()
    }
    fn project_rail_footer(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .py_2()
            .pl(px(if compact { 8. } else { 6. }))
            .pr_2()
            .flex_shrink_0()
            .child(self.mode_bar(compact, cx))
            .into_any()
    }
    fn original_rail_navigation(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .pl(px(6.))
            .pr_2()
            .pt(px(2.))
            .pb_2()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_px()
            .when(self.workspace.preferences.sidebar_search, |d| {
                d.child(
                    div()
                        .id("rail-search")
                        .debug_selector(|| "sidebar-search-field".into())
                        .group("rail-search")
                        .role(Role::Button)
                        .aria_label("Search")
                        .cursor_pointer()
                        .h(px(32.))
                        .mb(px(2.))
                        .px(px(6.))
                        .rounded_md()
                        .border_1()
                        .border_color(content(0.08))
                        .shadow(vec![
                            BoxShadow::new(px(0.), px(1.), rgba(0x0000001a).into())
                                .blur_radius(px(3.)),
                            BoxShadow::new(px(0.), px(1.), rgba(0x0000001a).into())
                                .blur_radius(px(2.))
                                .spread_radius(px(-1.)),
                        ])
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(content(0.5))
                        .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
                        .child(icon("search", 16.).text_color(content(0.35)))
                        .child(div().flex_1().min_w_0().child("Search"))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(content(0.4))
                                .child(if cfg!(target_os = "macos") {
                                    "⇧⇧"
                                } else {
                                    "Shift Shift"
                                }),
                        )
                        .on_click(cx.listener(|this, _, w, cx| this.focus_search(w, cx))),
                )
            })
            .children(
                // Settings → Appearance → Sidebar puts each app at the top,
                // on every project's row, or in the More menu.
                (self.workspace.preferences)
                    .sidebar_apps_in(crate::settings::SidebarPlace::Top)
                    .into_iter()
                    .filter_map(|app| {
                        crate::settings::SIDEBAR_APPS
                            .iter()
                            .find(|(id, ..)| *id == app)
                    })
                    .filter_map(|&(id, label, glyph, _)| {
                        let view = workspace::AppView::from_app_id(id)?;
                        (!self.app_moved(view, cx)).then_some((app_key(id)?, view, label, glyph))
                    })
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|(key, view, label, glyph)| {
                        let selected = self.app_view_label() == Some(label);
                        let unread = label == "Inbox"
                            && self
                                .inbox
                                .as_ref()
                                .is_some_and(|inbox| inbox.read(cx).unread_count() > 0);
                        div()
                            .id(label)
                            .debug_selector(move || format!("sidebar-navigation-{label}"))
                            .role(Role::Button)
                            .aria_label(if unread { "Inbox, new items" } else { label })
                            .aria_selected(selected)
                            .cursor_pointer()
                            .h(px(32.))
                            .px_2()
                            .rounded_md()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(if selected { 1. } else { 0.5 }))
                            .when(selected, |d| d.bg(content(0.1)))
                            .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
                            .child(icon(glyph, 16.).text_color(content(if selected {
                                0.7
                            } else {
                                0.35
                            })))
                            .child(div().flex_1().child(label))
                            .when(unread, |d| {
                                d.child(div().size(px(8.)).rounded_full().bg(accent_color()))
                            })
                            .on_drag(
                                DraggedLayoutItem::rail_icon(key, label, app_icon(view)),
                                |dragged, _, _, cx| cx.new(|_| dragged.clone()),
                            )
                            .on_mouse_down(MouseButton::Right, Self::rail_icon_menu(key, cx))
                            .on_click(cx.listener(move |this, _, w, cx| this.open_app(view, w, cx)))
                    }),
            )
            .into_any()
    }
    fn project_rail_compact_actions(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let icons: Vec<AnyElement> = (self.rail_icons(cx).into_iter())
            .filter_map(|key| {
                let slot = self.layout_drag.rail_icon_slot(key);
                let (label, glyph) = self.rail_icon_look(key, cx)?;
                let button = match (rail_tab(key), app_from_key(key)) {
                    (Some(tab), _) => self.rail_tab_button(tab, cx),
                    (_, Some(view)) => self.rail_app_button(view, cx),
                    _ if key == RAIL_SEARCH => self.rail_search_button(cx),
                    _ => self.rail_tool_button(key, label, glyph, cx)?,
                };
                Some(
                    button
                        .size(px(32.))
                        .relative()
                        .child(slot.probe())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_drag(
                            DraggedLayoutItem::rail_icon(key, label, glyph),
                            |dragged, _, _, cx| cx.new(|_| dragged.clone()),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        let mono_rail =
            if self.workspace.project_rail_monos_pinned && self.workspace.preferences.monos {
                self.monos
                    .clone()
                    .filter(|m| !m.read(cx).roster.monos.is_empty())
                    .map(|m| m.update(cx, |m, cx| m.project_navigation_rail(true, cx)))
            } else {
                None
            };
        let active_mono = self
            .monos
            .as_ref()
            .filter(|_| self.workspace.preferences.monos)
            .and_then(|manager| {
                let manager = manager.read(cx);
                manager.current().map(|mono| {
                    let status = manager
                        .chat()
                        .map_or("idle", |chat| chat.read(cx).mono_status());
                    (
                        mono.label(),
                        crate::monos::avatar::avatar(&mono.mascot, mono.color, status, 16., true),
                    )
                })
            });
        let (picker_label, picker_mark) = active_mono.map_or_else(
            || {
                (
                    format!(
                        "Switch project, {}",
                        self.project_label(&self.workspace.project)
                    ),
                    self.project_mark(&self.workspace.project, 16.),
                )
            },
            |(name, mark)| (format!("Switch project, current mono {name}"), mark),
        );
        div()
            .w_full()
            .py(px(6.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .when_some(mono_rail, |d, monos| {
                d.child(monos)
                    .child(div().w(px(24.)).h(px(1.)).bg(content(0.07)))
            })
            .child(
                div()
                    .id("rail-current-project")
                    .debug_selector(|| "rail-current-project".into())
                    .role(Role::Button)
                    .aria_label(picker_label)
                    .aria_expanded(self.menu_open(&MenuTarget::CompactProjectPicker))
                    .size(px(32.))
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(content(0.1)))
                    .child(picker_mark)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, e: &gpui::ClickEvent, w, cx| {
                        if this.menu_open(&MenuTarget::CompactProjectPicker) {
                            this.close_menu(cx);
                        } else {
                            this.open_menu(
                                MenuTarget::CompactProjectPicker,
                                Anchor::Point(e.position()),
                                w,
                                cx,
                            )
                        }
                    })),
            )
            .children(icons)
            .into_any()
    }
    /// Whether the compact rail's icons are drawn: Dev mode, sidebar closed.
    pub(super) fn compact_rail_icons_shown(&self) -> bool {
        self.workspace.classic_layout
            && !self.workspace.project_rail_open
            && self.workspace.mode == crate::modes::AppMode::Dev
    }
    /// The keys of the compact rail's icons, in the user's order. What was
    /// moved out of the rail is only where it was put.
    pub(super) fn rail_icons(&self, cx: &App) -> Vec<&'static str> {
        let mut keys = Vec::new();
        for id in (self.workspace.classic_sidebar_tab_order.iter())
            .map(String::as_str)
            .chain(["sessions", "files", "changes"])
        {
            let tab = ClassicSidebarTab::from_id(id);
            let (key, moved) = match rail_panel_tab(tab) {
                Some(tool) => {
                    let places = &self.workspace.panel_places;
                    let moved = match self.tool_host(tool) {
                        ToolHost::Sidebar => false,
                        ToolHost::Column => self.column_usable(cx),
                        ToolHost::Panel => {
                            self.project_rail_tree_on()
                                && places.rail_away.iter().any(|key| key == tool.key())
                        }
                    };
                    (tool.key(), moved)
                }
                None => {
                    let sessions = RailSection::Sessions;
                    (sessions.key(), self.section_moved(sessions, cx))
                }
            };
            if !moved && !keys.contains(&key) {
                keys.push(key);
            }
        }
        // Other tools moved into the sidebar, whose tabs only the open one has.
        if self.sidebar_tools_available(cx) && self.project_rail_tree_on() {
            for (key, ..) in self.host_items(ToolHost::Sidebar, cx) {
                if ![TOOL_FILES, TOOL_CHANGES].contains(&key) {
                    keys.push(key);
                }
            }
        }
        keys.push(RAIL_SEARCH);
        keys.extend(
            (self.shown_sidebar_apps().into_iter())
                .filter_map(workspace::AppView::from_app_id)
                .filter(|view| !self.app_moved(*view, cx))
                .filter_map(view_key),
        );
        self.workspace.panel_places.rail_icons_in_order(&keys)
    }
    /// A rail icon's name and glyph.
    pub(super) fn rail_icon_look(
        &self,
        key: &'static str,
        cx: &App,
    ) -> Option<(&'static str, &'static str)> {
        if key == RAIL_SEARCH {
            return Some(("Search", "search"));
        }
        if let Some(view) = app_from_key(key) {
            return Some((view.label(), app_icon(view)));
        }
        if let Some(tab) = rail_tab(key) {
            return Some(match tab {
                ClassicSidebarTab::Sessions => ("Sessions", "chatting"),
                ClassicSidebarTab::Files => ("Explorer", "file-script"),
                ClassicSidebarTab::Changes => ("Changes", "git-branch"),
            });
        }
        (self.host_items(ToolHost::Sidebar, cx).into_iter())
            .find(|(tool, ..)| *tool == key)
            .map(|(_, label, glyph, _)| (label, glyph))
    }
    /// Opens the menu that moves one of the sidebar's icons.
    fn rail_icon_menu(
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
            if this.project_rail_tree_on() {
                this.open_menu(
                    MenuTarget::RailIcon(key),
                    Anchor::Point(event.position),
                    window,
                    cx,
                );
            }
        })
    }
    fn rail_dot() -> gpui::Div {
        div()
            .absolute()
            .right(px(6.))
            .top(px(6.))
            .size(px(6.))
            .rounded_full()
            .bg(accent_color())
    }
    fn rail_tab_button(
        &self,
        tab: ClassicSidebarTab,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let workspace_active = !self.mono_active(cx);
        let (id, label, glyph) = match tab {
            ClassicSidebarTab::Sessions => ("rail-workspace-sessions", "Sessions", "chatting"),
            ClassicSidebarTab::Files => ("rail-workspace-files", "Explorer", "file-script"),
            ClassicSidebarTab::Changes => ("rail-workspace-changes", "Changes", "git-branch"),
        };
        // With the tree the sessions column is gone: Explorer and Changes are
        // lit while whichever panel holds them shows them.
        let selected = if self.project_rail_tree_on() {
            workspace_active && rail_panel_tab(tab).is_some_and(|t| self.tool_is_open(t, cx))
        } else {
            workspace_active && self.workspace.sidebar_visible && self.classic_sidebar_tab == tab
        };
        let changed = tab == ClassicSidebarTab::Changes
            && (self.git.read(cx).stats.as_ref())
                .is_some_and(|s| s.files > 0 || s.additions > 0 || s.deletions > 0);
        icon_button(id, label, glyph)
            .debug_selector(move || id.into())
            .role(Role::Tab)
            .aria_selected(selected)
            .when(selected, |d| d.bg(content(0.1)))
            .map(|d| match rail_panel_tab(tab) {
                Some(tool) => {
                    d.on_mouse_down(MouseButton::Right, Self::rail_icon_menu(tool.key(), cx))
                }
                None if self.project_rail_tree_on() => d
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            this.open_menu(
                                MenuTarget::RailSection(RailSection::Sessions),
                                Anchor::Point(event.position),
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(self.rail_sessions_anchor.probe())
                    .when(self.menu_open(&MenuTarget::RailSessions), |d| {
                        d.bg(content(0.1))
                    })
                    .on_hover(cx.listener(|this, hovering: &bool, w, cx| {
                        this.hover_rail_sessions(*hovering, w, cx)
                    })),
                None => d,
            })
            .when(changed, |d| d.child(Self::rail_dot()))
            .on_click(cx.listener(move |this, _, w, cx| {
                this.leave_app_views(cx);
                this.leave_app_search(cx);
                if let Some(m) = &this.monos {
                    m.update(cx, |m, cx| m.close(cx));
                }
                if this.project_rail_tree_on() {
                    this.open_rail_tab_with_tree(tab, w, cx);
                } else {
                    this.select_classic_sidebar_tab(tab, w, cx);
                }
                this.projects_frame.update(cx, |_, cx| cx.notify());
            }))
    }
    /// A tool that was moved into the sidebar; its pane is a tab of the open
    /// one.
    fn rail_tool_button(
        &self,
        key: &'static str,
        label: &'static str,
        glyph: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let (.., tab) =
            (self.host_items(ToolHost::Sidebar, cx).into_iter()).find(|(tool, ..)| *tool == key)?;
        Some(
            icon_button(key, label, glyph)
                .debug_selector(move || format!("rail-tool-{key}"))
                .on_mouse_down(MouseButton::Right, Self::rail_icon_menu(key, cx))
                .on_click(cx.listener(move |this, _, w, cx| this.open_tool(tab, true, w, cx))),
        )
    }
    fn rail_search_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        icon_button("rail-global-search", "Search", "search")
            .debug_selector(|| "rail-global-search".into())
            .when(self.everywhere.is_some(), |d| d.bg(content(0.1)))
            .on_click(cx.listener(|this, _, w, cx| {
                if this.everywhere.is_some() {
                    this.close_everywhere(w, cx)
                } else {
                    this.focus_search(w, cx)
                }
            }))
    }
    fn rail_app_button(
        &self,
        view: workspace::AppView,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let id = match view {
            workspace::AppView::Inbox => "rail-inbox",
            workspace::AppView::Notes => "rail-notes",
            workspace::AppView::Automations => "rail-automations",
            workspace::AppView::Database => "rail-database",
            workspace::AppView::Api => "rail-api",
            workspace::AppView::Redis => "rail-redis",
            workspace::AppView::Sprint => "rail-sprint",
            workspace::AppView::Plugins => "rail-plugins",
        };
        icon_button(id, view.label(), app_icon(view))
            .debug_selector(move || id.into())
            .when(self.active_app_view() == Some(view), |d| d.bg(content(0.1)))
            .when(self.app_unread(view, cx), |d| d.child(Self::rail_dot()))
            .when_some(view_key(view), |d, key| {
                d.on_mouse_down(MouseButton::Right, Self::rail_icon_menu(key, cx))
            })
            .on_click(cx.listener(move |this, _, w, cx| {
                if this.active_app_view() == Some(view) {
                    this.close_app_view(w, cx);
                } else {
                    this.open_app(view, w, cx);
                }
            }))
    }
    fn project_rail_group_header(&mut self, id: String, cx: &mut Context<Self>) -> AnyElement {
        let Some(group) = self
            .workspace
            .project_rail_groups
            .iter()
            .find(|g| g.id == id)
        else {
            return div().into_any();
        };
        let name = group.name.clone();
        let collapsed = group.collapsed;
        let context = id.clone();
        let options = id.clone();
        let drag_id = id.clone();
        let bounds = self
            .project_rail_list
            .group_bounds
            .entry(id.clone())
            .or_default()
            .clone();
        let offset = self.project_rail_item_offset(&id, true);
        let dragging = self.project_rail_item_raised(&id, true);
        let color = group
            .custom_color
            .as_ref()
            .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
            .or_else(|| {
                group
                    .color_index
                    .and_then(|i| socode_core::project_appearance::COLORS.get(i).copied())
            });
        let appearance = socode_core::project_appearance::ProjectAppearance {
            color,
            mascot: group.mascot.clone(),
            ..Default::default()
        };
        let row = div()
            .w_full()
            .px_2()
            .child(
                div()
                    .id(SharedString::from(format!("rail-group-{id}")))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("rail-group-{id}")
                    })
                    .group("project-rail-group")
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .aria_expanded(!collapsed)
                    .h(px(32.))
                    .px_2()
                    .rounded_md()
                    .relative()
                    .top(px(offset))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(1.))
                    .opacity(0.65)
                    .when(!collapsed, |d| d.bg(content(0.05)))
                    .hover(|s| s.bg(content(0.08)).opacity(1.))
                    .child(
                        div()
                            .size(px(16.))
                            .flex_shrink_0()
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(collapsed, |d| {
                                d.child(
                                    div()
                                        .group_hover("project-rail-group", |s| s.invisible())
                                        .child(crate::project_settings::project_icon(
                                            &appearance,
                                            &id,
                                            12.,
                                        )),
                                )
                            })
                            .child(
                                icon(
                                    if collapsed {
                                        "chevron-right"
                                    } else {
                                        "chevron-down"
                                    },
                                    14.,
                                )
                                .when(collapsed, |d| {
                                    d.invisible()
                                        .group_hover("project-rail-group", |s| s.visible())
                                })
                                .absolute()
                                .left(px(1.))
                                .top(px(1.)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .group_hover("project-rail-group", |s| s.pr(px(24.)))
                            .child(name),
                    )
                    .child(
                        div()
                            .absolute()
                            .right_1()
                            .top(px(4.))
                            .invisible()
                            .group_hover("project-rail-group", |s| s.visible())
                            .child(
                                icon_button(
                                    "rail-group-options",
                                    "Group options",
                                    "more-horizontal",
                                )
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(
                                    move |this, e: &gpui::ClickEvent, w, cx| {
                                        cx.stop_propagation();
                                        this.open_menu(
                                            MenuTarget::ProjectRailGroup(options.clone()),
                                            Anchor::Point(e.position()),
                                            w,
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    )
                    .child(bounds.probe())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.start_project_rail_drag(drag_id.clone(), true, event, window, cx)
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                            cx.stop_propagation();
                            this.open_menu(
                                MenuTarget::ProjectRailGroup(context.clone()),
                                Anchor::Point(e.position),
                                w,
                                cx,
                            );
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if std::mem::take(&mut this.project_rail_list.skip_click) {
                            return;
                        }
                        if let Some(g) = this
                            .workspace
                            .project_rail_groups
                            .iter_mut()
                            .find(|g| g.id == id)
                        {
                            g.collapsed = !g.collapsed;
                        }
                        this.persist(cx);
                        this.projects_frame.update(cx, |_, cx| cx.notify());
                    })),
            )
            .into_any();
        if dragging {
            gpui::deferred(row).with_priority(1).into_any()
        } else {
            row
        }
    }
    pub(super) fn project_rail_group_controls(
        &self,
        id: &str,
        events: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<crate::project_settings::AppearanceControls> {
        use crate::project_settings::{AppearanceControls, Event};
        let group = self
            .workspace
            .project_rail_groups
            .iter()
            .find(|g| g.id == id)
            .cloned()
            .unwrap_or_default();
        let color = group
            .custom_color
            .as_ref()
            .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
            .or_else(|| {
                group
                    .color_index
                    .and_then(|i| socode_core::project_appearance::COLORS.get(i).copied())
            });
        let appearance = socode_core::project_appearance::ProjectAppearance {
            name: group.name,
            color,
            mascot: group.mascot,
            ..Default::default()
        };
        let controls =
            cx.new(|cx| AppearanceControls::new(id.into(), appearance, cx).for_project_group());
        let id = id.to_owned();
        events.push(cx.subscribe_in(
            &controls,
            window,
            move |this, _, event: &Event, window, cx| match event {
                Event::Changed(appearance) => {
                    if let Some(group) = this
                        .workspace
                        .project_rail_groups
                        .iter_mut()
                        .find(|g| g.id == id)
                    {
                        if !appearance.name.trim().is_empty() {
                            group.name = appearance.name.trim().into();
                        }
                        group.mascot = appearance.mascot.clone();
                        group.color_index = appearance.color.and_then(|c| {
                            socode_core::project_appearance::COLORS
                                .iter()
                                .position(|v| *v == c)
                        });
                        group.custom_color = appearance
                            .color
                            .filter(|_| group.color_index.is_none())
                            .map(|c| format!("#{c:06x}"));
                    }
                    this.persist(cx);
                    this.projects_frame.update(cx, |_, cx| cx.notify());
                }
                Event::Close => {
                    this.close_menu(cx);
                    this.focus_workspace(window, cx);
                }
            },
        ));
        controls
    }
    fn project_rail_row(
        &mut self,
        ix: usize,
        path: String,
        compact: bool,
        grouped: bool,
        // A project row follows; a card precedes; child rows follow.
        (row_gap, card_gap, has_children): (bool, bool, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The moved session list only names the project; it is arranged in the
        // sidebar.
        let sessions = self.project_rail_list.drawing_sessions;
        let ix = self
            .workspace
            .projects
            .iter()
            .position(|p| p == &path)
            .unwrap_or(ix);
        let selected = self.workspace.project == path;
        // Chats: its own icon, no pin, and it stays where it is.
        let chats = self.workspace.is_chats(&path);
        let label = self.project_label(&path);
        let tooltip = label.clone();
        let asleep = self.project_asleep(&path);
        let menu_path = path.clone();
        let options_path = path.clone();
        let pin_path = path.clone();
        let drag_path = path.clone();
        let pinned = self.workspace.project_rail_pinned.contains(&path);
        let tree = !compact && self.project_rail_tree_on();
        let expanded = self.project_rail_expanded(&path);
        if tree && expanded {
            // Only a drawn, open project reads its worktrees, off the main thread.
            self.ensure_rail_worktrees(&path, cx);
        }
        let chevron_path = path.clone();
        let (app_icons, has_real_apps) = match if compact {
            None
        } else {
            self.project_rail_app_icons(&path, cx)
        } {
            Some((icons, has_apps)) => (Some(icons), has_apps),
            None => (None, false),
        };
        let has_trailing_strip = app_icons.is_some();
        let offset = self.project_rail_project_offset(&path);
        let card_top = if tree && card_gap {
            project_rail_tree::CARD_GAP
        } else {
            0.
        };
        let card = (!compact)
            .then(|| self.project_rail_card(&path, true, !has_children, card_top))
            .flatten();
        let raised = self.project_rail_project_raised(&path);
        let reordering = self.project_rail_reordering();
        let bounds = self
            .project_rail_list
            .bounds
            .entry(ProjectRailList::bounds_key(&path, sessions))
            .or_default()
            .clone();
        let appearance = self.appearance(&path);
        let seed = workspace::project_name(&path);
        let mark = if appearance.logo.is_some() {
            self.project_mark(&path, 16.)
        } else if chats {
            icon("chat", 14.).into_any_element()
        } else {
            crate::project_settings::project_icon(&appearance, &seed, 12.)
        };
        let mark = self.with_sleep_badge(&path, mark, 16.);
        let row = div()
            .id(("rail-project", ix))
            .debug_selector(move || format!("rail-project-{ix}"))
            .h(px(if tree { 36. } else { 32. }
                + if row_gap { 1. } else { 0. }
                + card_top))
            .when(tree, |d| d.px(px(project_rail_tree::CARD_ROW_PADDING)))
            .when(!tree, |d| d.pl(px(6.)).pr_2())
            .when(row_gap, |d| d.pb_px())
            .when(grouped, |d| d.px_3())
            .pt(px(card_top))
            .relative()
            .children(card)
            .child(
                div()
                    .id(("rail-project-button", ix))
                    .debug_selector(move || format!("rail-project-button-{ix}"))
                    .group("project-rail-row")
                    .role(Role::Button)
                    .aria_label(if chats {
                        label.clone()
                    } else if asleep {
                        format!("Switch project, {label}, asleep")
                    } else {
                        format!("Switch project, {label}")
                    })
                    .aria_description(path.clone())
                    .aria_selected(selected)
                    .cursor_pointer()
                    .size_full()
                    .relative()
                    .top(px(offset))
                    .px_2()
                    .rounded_md()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(1.))
                    .opacity(match (selected, asleep) {
                        (true, _) => 1.,
                        (false, true) => 0.45,
                        (false, false) => 0.65,
                    })
                    .when(selected, |d| d.bg(content(0.1)))
                    .hover(|s| s.bg(content(0.08)).opacity(1.))
                    // A session dragged onto the project lands in it.
                    .when(self.tree_project_marked(&path), |d| {
                        let mut wash = crate::theme::accent_color();
                        wash.a = 0.18;
                        d.bg(wash).opacity(1.)
                    })
                    .when(tree, |d| {
                        d.child(
                            div()
                                .id(("rail-project-chevron", ix))
                                .debug_selector(move || format!("rail-project-chevron-{ix}"))
                                .role(Role::Button)
                                .aria_label(if expanded {
                                    "Collapse project"
                                } else {
                                    "Expand project"
                                })
                                .aria_expanded(expanded)
                                .size(px(14.))
                                .ml(px(-4.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_sm()
                                .hover(|s| s.bg(content(0.1)))
                                .child(
                                    icon(
                                        if expanded {
                                            "chevron-down"
                                        } else {
                                            "chevron-right"
                                        },
                                        12.,
                                    )
                                    .text_color(content(0.55)),
                                )
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_project_rail_expanded(&chevron_path, cx);
                                })),
                        )
                    })
                    .child(
                        div()
                            .size(px(16.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!compact && !reordering && !chats, |d| {
                                d.group_hover("project-rail-row", |s| s.invisible())
                            })
                            .child(mark),
                    )
                    .when(!compact, |d| {
                        d.child(
                            div()
                                .id(("rail-project-label", ix))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                // The options button always takes the row's
                                // last 24px: the label gives them up unless the
                                // trailing icon strip or the moon come after it.
                                .when(!reordering && !has_trailing_strip && !asleep, |d| {
                                    d.pr(px(24.))
                                })
                                .child(label),
                        )
                        .when(asleep && !has_real_apps, |d| {
                            d.child(
                                div()
                                    .id(("rail-project-asleep", ix))
                                    .debug_selector(move || format!("rail-project-asleep-{ix}"))
                                    .flex_shrink_0()
                                    .when(!reordering && !has_trailing_strip, |d| d.mr(px(24.)))
                                    .child(icon("moon", 12.).text_color(content(0.5))),
                            )
                        })
                    })
                    .when_some(app_icons, |d, icons| {
                        d.child(
                            div()
                                .id(("rail-app-icons", ix))
                                .debug_selector(move || format!("rail-app-icons-{ix}"))
                                .flex_shrink_0()
                                // Room for the always-shown options button.
                                .when(!reordering, |d| d.pr(px(24.)))
                                .child(icons),
                        )
                    })
                    .when(!compact && !reordering, |d| {
                        d.when(!chats, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .left(px(if tree { 22. } else { 8. }))
                                    .top(px(8.))
                                    .invisible()
                                    .group_hover("project-rail-row", |s| s.visible())
                                    .child(
                                        icon_button(
                                            "rail-pin-project",
                                            if pinned {
                                                "Unpin project"
                                            } else {
                                                "Pin project"
                                            },
                                            if pinned { "pin-off" } else { "pin" },
                                        )
                                        .size(px(16.))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.toggle_project_rail_pin(&pin_path, cx);
                                            }),
                                        ),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .debug_selector(move || format!("rail-project-options-{ix}"))
                                .absolute()
                                .right_1()
                                .top(px(4.))
                                .child(
                                    icon_button(
                                        "rail-project-options",
                                        if chats {
                                            "Chats options"
                                        } else {
                                            "Project options"
                                        },
                                        "more-horizontal",
                                    )
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(
                                        move |this, e: &gpui::ClickEvent, window, cx| {
                                            cx.stop_propagation();
                                            this.open_menu(
                                                MenuTarget::Project {
                                                    path: options_path.clone(),
                                                    rail: true,
                                                },
                                                Anchor::Point(e.position()),
                                                window,
                                                cx,
                                            );
                                        },
                                    )),
                                ),
                        )
                    })
                    .child(bounds.probe())
                    .tooltip(move |_, cx| cx.new(|_| ProjectTooltip(tooltip.clone())).into())
                    .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                        if std::mem::take(&mut this.project_rail_list.skip_click) {
                            return;
                        }
                        // The first click already selected the project; the
                        // second opens a new chat in a new tab there.
                        if e.click_count() == 2 {
                            this.new_chat_from_rail(&path, window, cx);
                            return;
                        }
                        this.select_project(path.clone(), window, cx);
                        if tree && !this.workspace.project_rail_expanded.contains(&path) {
                            this.toggle_project_rail_expanded(&path, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if !chats && !sessions {
                                this.start_project_rail_drag(
                                    drag_path.clone(),
                                    false,
                                    e,
                                    window,
                                    cx,
                                );
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            this.open_menu(
                                MenuTarget::Project {
                                    path: menu_path.clone(),
                                    rail: true,
                                },
                                Anchor::Point(e.position),
                                window,
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    ),
            )
            .into_any_element();
        if raised {
            gpui::deferred(row).with_priority(1).into_any()
        } else {
            row
        }
    }
    /// A new chat tab in `path`'s main checkout, placed by the router in its
    /// focused group (an open view or Mono stays a tab beside it).
    pub(super) fn new_chat_from_rail(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.project != path {
            self.select_project(path.to_owned(), window, cx);
        }
        if self.workspace.project != path {
            return;
        }
        // Selecting may already be placing a blank chat there; don't add a second.
        let prefix = format!("{path}\0");
        if self
            .pending_project_blanks
            .iter()
            .any(|key| key.starts_with(&prefix))
        {
            return;
        }
        // The project row always targets the main checkout, even when a focused
        // worktree has nothing open and shows the empty workspace.
        self.worktree_focus.remove(path);
        self.new_chat(cx);
    }
    pub(super) fn reveal_active_project_rail(&self) {
        if let Some(ix) = self.project_rail_list.rows.iter().position(
            |row| matches!(row,ProjectRailRow::Project {path,..} if path==&self.workspace.project),
        ) {
            let list = &self.project_rail_list;
            let hosted = (SECTION_HOSTS.into_iter().rev())
                .filter_map(|host| list.hosted_state(host))
                .find(|(_, start)| ix >= *start);
            match hosted {
                Some((state, start)) => state.scroll_to_reveal_item(ix - start),
                None => list.state.scroll_to_reveal_item(ix),
            }
        }
    }
    pub(super) fn toggle_project_rail_pin(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.workspace.project_rail_pinned.remove(path) {
            self.workspace.project_rail_pinned.insert(path.into());
        }
        self.persist(cx);
        self.projects_frame.update(cx, |_, cx| cx.notify());
    }
    pub(super) fn assign_project_rail_group(
        &mut self,
        path: &str,
        group: &str,
        cx: &mut Context<Self>,
    ) {
        if group.is_empty() {
            self.workspace.project_rail_assignments.remove(path);
        } else {
            self.workspace
                .project_rail_assignments
                .insert(path.into(), group.into());
        }
        self.persist(cx);
        self.projects_frame.update(cx, |_, cx| cx.notify());
    }
    pub(super) fn create_project_rail_group(
        &mut self,
        path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> String {
        let id = format!(
            "group-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        self.workspace
            .project_rail_groups
            .push(workspace::ProjectRailGroup {
                id: id.clone(),
                name: "New group".into(),
                ..Default::default()
            });
        if let Some(path) = path {
            self.workspace
                .project_rail_assignments
                .insert(path.into(), id.clone());
        }
        self.persist(cx);
        self.projects_frame.update(cx, |_, cx| cx.notify());
        id
    }
    fn project_rail_item_offset(&self, id: &str, group: bool) -> f32 {
        if let Some(drag) = &self.project_rail_drag
            && drag.group == group
            && drag.path == id
            && drag.active
        {
            return drag.offset.as_f32();
        }
        self.project_rail_list
            .shifts
            .get(&rail_shift_key(id, group))
            .map_or(0., |shift| shift.at(std::time::Instant::now()).0)
    }
    pub(super) fn project_rail_project_offset(&self, path: &str) -> f32 {
        let project = self.project_rail_item_offset(path, false);
        if self.workspace.project_rail_pinned.contains(path) {
            return project;
        }
        project
            + self
                .workspace
                .project_rail_assignments
                .get(path)
                .map_or(0., |group| self.project_rail_item_offset(group, true))
    }
    fn project_rail_item_raised(&self, id: &str, group: bool) -> bool {
        let key = rail_shift_key(id, group);
        self.project_rail_drag
            .as_ref()
            .is_some_and(|drag| drag.active && drag.group == group && drag.path == id)
            || self.project_rail_list.settling.as_ref() == Some(&key)
                && self
                    .project_rail_list
                    .shifts
                    .get(&key)
                    .is_some_and(|shift| !shift.at(std::time::Instant::now()).1)
    }
    pub(super) fn project_rail_project_raised(&self, path: &str) -> bool {
        self.project_rail_item_raised(path, false)
            || !self.workspace.project_rail_pinned.contains(path)
                && self
                    .workspace
                    .project_rail_assignments
                    .get(path)
                    .is_some_and(|id| self.project_rail_item_raised(id, true))
    }
    fn project_rail_reordering(&self) -> bool {
        self.project_rail_drag
            .as_ref()
            .is_some_and(|drag| drag.active)
    }
    pub(super) fn project_rail_animating(&self) -> bool {
        if self.mode_moving() {
            return true;
        }
        self.workspace.classic_layout
            && self.workspace.project_rail_open
            && self.project_rail_rows_moving()
    }
    /// Whether a reorder is still sliding rows, on either side.
    pub(super) fn project_rail_rows_moving(&self) -> bool {
        (self.project_rail_list.shifts.values())
            .any(|shift| shift.from != shift.to && !shift.at(std::time::Instant::now()).1)
    }
    fn start_project_rail_drag(
        &mut self,
        id: String,
        group: bool,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The earlier desktop app's row buttons take keyboard focus on press. Keep Escape on the
        // workspace while a native div row is being dragged as well.
        window.focus(&self.focus, cx);
        let now = std::time::Instant::now();
        let items: Vec<(String, Bounds<Pixels>)> = if group {
            self.workspace
                .project_rail_groups
                .iter()
                .filter_map(|candidate| {
                    let mut bounds = self
                        .project_rail_list
                        .group_bounds
                        .get(&candidate.id)?
                        .get()?;
                    if !candidate.collapsed {
                        for path in &self.workspace.projects {
                            if !self.workspace.project_rail_pinned.contains(path)
                                && self.workspace.project_rail_assignments.get(path)
                                    == Some(&candidate.id)
                                && let Some(row) = self
                                    .project_rail_list
                                    .bounds
                                    .get(path)
                                    .and_then(AnchorSlot::get)
                            {
                                bounds.size.height =
                                    bounds.size.height.max(row.bottom() - bounds.top());
                            }
                        }
                    }
                    let offset = self.project_rail_item_offset(&candidate.id, true);
                    bounds.origin.y -= px(offset);
                    Some((candidate.id.clone(), bounds))
                })
                .collect()
        } else {
            self.workspace
                .projects
                .iter()
                .filter(|path| self.workspace.project_rail_peers(path, &id))
                .filter_map(|path| {
                    let mut bounds = self.project_rail_list.bounds.get(path)?.get()?;
                    if let Some(child) = self
                        .project_rail_list
                        .child_bounds
                        .get(path)
                        .and_then(AnchorSlot::get)
                    {
                        bounds.size.height = bounds.size.height.max(child.bottom() - bounds.top());
                    }
                    bounds.origin.y -= px(self.project_rail_project_offset(path));
                    Some((path.clone(), bounds))
                })
                .collect()
        };
        let Some(from) = items.iter().position(|(path, _)| *path == id) else {
            return;
        };
        // A new press finishes any previous settling, as useAnimatedReorder does.
        self.project_rail_list
            .shifts
            .retain(|_, shift| !shift.at(now).1);
        self.project_rail_list.shifts.clear();
        self.project_rail_list.settling = None;
        self.project_rail_list.skip_click = false;
        self.project_rail_drag = Some(ProjectRailDrag {
            path: id,
            group,
            order: items.iter().map(|(id, _)| id.clone()).collect(),
            bounds: items.into_iter().map(|(_, bounds)| bounds).collect(),
            from,
            to: from,
            origin: event.position,
            offset: px(0.),
            active: false,
        });
    }
    pub(super) fn move_project_rail_drag(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.cancel_project_rail_drag(cx);
            return;
        }
        let Some(drag) = &mut self.project_rail_drag else {
            return;
        };
        let offset = event.position.y - drag.origin.y;
        if !drag.active && offset.abs() < px(5.) {
            return;
        }
        drag.active = true;
        self.project_rail_list.skip_click = true;
        let slots: Vec<_> = (0..drag.order.len())
            .map(|to| drag.layout(to)[drag.from] - drag.bounds[drag.from].top())
            .collect();
        drag.offset = offset.max(slots[0]).min(*slots.last().unwrap());
        let to = slots
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (a.as_f32() - drag.offset.as_f32())
                    .abs()
                    .total_cmp(&(b.as_f32() - drag.offset.as_f32()).abs())
            })
            .map_or(drag.from, |(ix, _)| ix);
        if drag.to != to {
            drag.to = to;
            let starts = drag.layout(to);
            let now = std::time::Instant::now();
            for (ix, id) in drag.order.iter().enumerate() {
                if ix == drag.from {
                    continue;
                }
                let key = rail_shift_key(id, drag.group);
                let target = (starts[ix] - drag.bounds[ix].top()).as_f32();
                let from = self
                    .project_rail_list
                    .shifts
                    .get(&key)
                    .map_or(0., |shift| shift.at(now).0);
                self.project_rail_list.shifts.insert(
                    key,
                    TabShift {
                        from: if cx.reduce_motion() { target } else { from },
                        to: target,
                        start: now,
                    },
                );
            }
        }
        self.projects_frame.update(cx, |_, cx| cx.notify());
    }
    pub(super) fn finish_project_rail_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.project_rail_drag.take() else {
            return;
        };
        if !drag.active {
            return;
        }
        let mut reordered = drag.order.clone();
        let moved = reordered.remove(drag.from);
        reordered.insert(drag.to, moved);
        let starts = drag.layout(drag.to);
        let now = std::time::Instant::now();
        for (ix, id) in drag.order.iter().enumerate() {
            let key = rail_shift_key(id, drag.group);
            let old_offset = if ix == drag.from {
                drag.offset.as_f32()
            } else {
                self.project_rail_list
                    .shifts
                    .get(&key)
                    .map_or(0., |shift| shift.at(now).0)
            };
            self.project_rail_list.shifts.insert(
                key,
                TabShift {
                    from: (drag.bounds[ix].top() - starts[ix]).as_f32() + old_offset,
                    to: 0.,
                    start: now,
                },
            );
        }
        self.project_rail_list.settling = Some(rail_shift_key(&drag.path, drag.group));
        let subset: HashSet<String> = drag.order.iter().cloned().collect();
        let mut order = reordered.into_iter();
        if drag.group {
            let groups: HashMap<_, _> = self
                .workspace
                .project_rail_groups
                .iter()
                .map(|g| (g.id.clone(), g.clone()))
                .collect();
            for group in &mut self.workspace.project_rail_groups {
                if subset.contains(&group.id)
                    && let Some(id) = order.next()
                    && let Some(next) = groups.get(&id)
                {
                    *group = next.clone();
                }
            }
        } else {
            for path in &mut self.workspace.projects {
                if subset.contains(path.as_str())
                    && let Some(id) = order.next()
                {
                    *path = id;
                }
            }
        }
        self.project_rail_list.skip_click = true;
        if cx.reduce_motion() {
            self.project_rail_list.shifts.clear();
        }
        self.persist(cx);
        self.projects_frame.update(cx, |_, cx| cx.notify());
    }
    #[cfg(test)]
    pub(super) fn panel_scroll_top(&self) -> gpui::ListOffset {
        (self
            .project_rail_list
            .hosted_state(ToolHost::Panel)
            .unwrap()
            .0)
            .logical_scroll_top()
    }
    /// The visible area of the tree list at `x`, once it has been laid out:
    /// the sidebar's, or that of a section drawn beside it.
    pub(super) fn project_rail_viewport(&self, x: Pixels) -> Option<Bounds<Pixels>> {
        Some(self.project_rail_list.state_at(x)?.viewport_bounds())
    }
    /// Scrolls the tree list at `x`; rows are measured again where they are
    /// drawn next.
    pub(super) fn scroll_project_rail(&mut self, x: Pixels, by: Pixels, cx: &mut Context<Self>) {
        let Some(state) = self.project_rail_list.state_at(x) else {
            return;
        };
        state.scroll_by(by);
        self.project_rail_list.forget_bounds();
        self.projects_frame.update(cx, |_, cx| cx.notify());
    }
    pub(super) fn cancel_project_rail_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.project_rail_drag.take() else {
            return false;
        };
        if drag.active {
            self.project_rail_list.settling = Some(rail_shift_key(&drag.path, drag.group));
            let now = std::time::Instant::now();
            for (ix, id) in drag.order.iter().enumerate() {
                let key = rail_shift_key(id, drag.group);
                let from = if ix == drag.from {
                    drag.offset.as_f32()
                } else {
                    self.project_rail_list
                        .shifts
                        .get(&key)
                        .map_or(0., |shift| shift.at(now).0)
                };
                self.project_rail_list.shifts.insert(
                    key,
                    TabShift {
                        from,
                        to: 0.,
                        start: now,
                    },
                );
            }
            self.project_rail_list.skip_click = true;
            if cx.reduce_motion() {
                self.project_rail_list.shifts.clear();
            }
            self.projects_frame.update(cx, |_, cx| cx.notify());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{EntityInputHandler, TestAppContext, VisualTestContext, size};

    #[gpui::test]
    fn original_layout_keeps_project_icons_when_sessions_are_hidden(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, _) = super::super::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(size(px(1500.), px(900.)));
        // The tree lists the sessions, so the workspace follows the rail.
        let projects = visual.debug_bounds("project-rail-frame").unwrap();
        let main = visual.debug_bounds("main-pane-frame").unwrap();
        assert_eq!(projects.left(), px(0.));
        assert!(visual.debug_bounds("sidebar-frame").is_none());
        assert!(main.left() >= projects.right());
        let gap = main.left() - projects.right();
        let grip = visual.debug_bounds("project-rail-resize").unwrap().center();
        let end = grip + gpui::point(px(28.), px(0.));
        visual.simulate_mouse_down(grip, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
        visual.run_until_parked();
        let resized = visual.debug_bounds("project-rail-frame").unwrap();
        assert_eq!(resized.size.width, projects.size.width + px(28.));
        assert_eq!(
            visual.debug_bounds("main-pane-frame").unwrap().left(),
            resized.right() + gap
        );
        // Collapsed, the rail keeps the project icons.
        let toggle = visual.debug_bounds("toggle-sidebar").unwrap();
        visual.simulate_click(toggle.center(), Default::default());
        visual.run_until_parked();
        let collapsed = visual.debug_bounds("project-rail-frame").unwrap();
        assert_eq!(collapsed.size.width, px(48.));
        assert_eq!(
            visual.debug_bounds("main-pane-frame").unwrap().left(),
            collapsed.right() + gap
        );
        window
            .update(visual, |shell, w, cx| {
                shell.open_settings(crate::settings::Section::Appearance, w, cx);
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("settings-nav-appearance").is_some());
        window
            .update(visual, |shell, w, cx| shell.close_settings(w, cx))
            .unwrap();
        visual.run_until_parked();
        assert_eq!(
            visual
                .debug_bounds("project-rail-frame")
                .unwrap()
                .size
                .width,
            px(48.)
        );
    }

    #[gpui::test]
    fn original_project_rail_reorders_groups_and_projects(cx: &mut TestAppContext) {
        cx.update(crate::shell::bind_keys);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, _) = super::super::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(size(px(1500.), px(900.)));
        window
            .update(visual, |shell, _, cx| {
                shell.workspace.classic_layout = true;
                shell.workspace.project_rail_open = true;
                shell.workspace.preferences.monos = false;
                shell.workspace.project = "/rail/a".into();
                shell.workspace.projects = ["/rail/a", "/rail/b", "/rail/c", "/rail/d"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                shell.workspace.project_rail_groups = [("first", "First"), ("second", "Second")]
                    .into_iter()
                    .map(|(id, name)| workspace::ProjectRailGroup {
                        id: id.into(),
                        name: name.into(),
                        ..Default::default()
                    })
                    .collect();
                shell.workspace.project_rail_assignments = [
                    ("/rail/a", "first"),
                    ("/rail/b", "first"),
                    ("/rail/c", "second"),
                    ("/rail/d", "second"),
                ]
                .into_iter()
                .map(|(p, g)| (p.into(), g.into()))
                .collect();
                shell.invalidate_chrome(cx);
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        let first = visual.debug_bounds("rail-group-first").unwrap();
        let second = visual.debug_bounds("rail-group-second").unwrap();
        let member = visual.debug_bounds("rail-project-button-0").unwrap();
        let delta = second.top() - first.top();
        visual.simulate_mouse_down(first.center(), MouseButton::Left, Default::default());
        window
            .update(visual, |shell, _, _| {
                let drag = shell
                    .project_rail_drag
                    .as_ref()
                    .expect("pressing a group header starts its reorder");
                assert_eq!(drag.path, "first");
                assert_eq!(drag.order, vec!["first", "second"]);
            })
            .unwrap();
        visual.simulate_mouse_move(second.center(), MouseButton::Left, Default::default());
        window
            .update(visual, |shell, _, _| {
                let drag = shell
                    .project_rail_drag
                    .as_ref()
                    .expect("drag survives pointer movement");
                assert!(drag.active);
                assert_eq!(drag.offset, delta);
            })
            .unwrap();
        visual.run_until_parked();
        assert_eq!(
            visual.debug_bounds("rail-group-first").unwrap().top(),
            first.top() + delta
        );
        let moved = visual.debug_bounds("rail-project-button-0").unwrap();
        assert_eq!(
            moved.top(),
            member.top() + delta,
            "the group's members must travel with its header"
        );
        visual.simulate_mouse_up(second.center(), MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, w, cx| {
                assert_eq!(
                    shell
                        .workspace
                        .project_rail_groups
                        .iter()
                        .map(|g| g.id.as_str())
                        .collect::<Vec<_>>(),
                    vec!["second", "first"]
                );
                assert!(
                    !shell.project_rail_animating(),
                    "reduced motion must settle immediately"
                );
                assert!(shell.project_rail_drag.is_none());
                assert_eq!(shell.workspace.project_rail_assignments["/rail/a"], "first");
                let saved = locked(&shell.store).unwrap().ui_state().unwrap().unwrap();
                let restored = workspace::Workspace::restore(Some(&saved), &[], "/rail/a");
                assert_eq!(restored.project_rail_groups[0].id, "second");
                shell.focus_workspace(w, cx);
            })
            .unwrap();
        // On the names, clear of the tree's app icons at the rows' ends.
        let name = |row: Bounds<Pixels>| gpui::point(row.left() + px(40.), row.center().y);
        let a = name(visual.debug_bounds("rail-project-button-0").unwrap());
        let b = name(visual.debug_bounds("rail-project-button-1").unwrap());
        visual.simulate_mouse_down(a, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(b, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(b, MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(
                    shell.workspace.projects,
                    vec!["/rail/b", "/rail/a", "/rail/c", "/rail/d"]
                );
                let saved = locked(&shell.store).unwrap().ui_state().unwrap().unwrap();
                let restored = workspace::Workspace::restore(Some(&saved), &[], "/rail/a");
                assert_eq!(restored.projects, shell.workspace.projects);
            })
            .unwrap();
        let second = visual.debug_bounds("rail-group-second").unwrap();
        let first = visual.debug_bounds("rail-group-first").unwrap();
        visual.simulate_mouse_down(second.center(), MouseButton::Left, Default::default());
        visual.simulate_mouse_move(first.center(), MouseButton::Left, Default::default());
        visual.simulate_keystrokes("escape");
        visual.simulate_mouse_up(first.center(), MouseButton::Left, Default::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, _, _| {
                assert_eq!(
                    shell
                        .workspace
                        .project_rail_groups
                        .iter()
                        .map(|g| g.id.as_str())
                        .collect::<Vec<_>>(),
                    vec!["second", "first"]
                );
                assert!(shell.project_rail_drag.is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn project_rail_virtualizes_projects_without_loading_their_sessions(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, _) = super::super::tests::window(cx);
        let count = window
            .update(cx, |shell, _, cx| {
                for i in 0..1000 {
                    shell
                        .workspace
                        .add_project(&format!("/projects/project-{i}"));
                }
                shell.invalidate_chrome(cx);
                shell.sessions.len()
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("rail-project-0").is_some());
        assert!(visual.debug_bounds("rail-project-999").is_none());
        window
            .update(visual, |shell, _, _| {
                assert_eq!(shell.sessions.len(), count)
            })
            .unwrap();
    }

    #[gpui::test]
    fn project_rail_and_transcript_stay_cached_during_independent_updates(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, active) = super::super::tests::window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(size(px(1500.), px(900.)));
        for compact in [false, true] {
            window
                .update(visual, |shell, _, cx| {
                    shell.workspace.project_rail_open = !compact;
                    shell.invalidate_chrome(cx);
                    cx.notify();
                })
                .unwrap();
            visual.run_until_parked();
            let (projects, transcript) = window
                .update(visual, |shell, _, cx| {
                    (
                        shell.projects_frame.clone(),
                        shell.sessions[&active].read(cx).transcript.clone(),
                    )
                })
                .unwrap();
            let before = [projects.read_with(visual, |v, _| v.renders)];
            assert!(before.iter().all(|count| *count > 0));
            window
                .update(visual, |shell, w, cx| {
                    shell.sessions[&active].update(cx, |view, cx| {
                        view.input.update(cx, |input, cx| {
                            input.replace_text_in_range(None, "typing", w, cx)
                        });
                        view.transcript.update(cx, |t, cx| {
                            t.patch(
                                0,
                                vec![socode_core::transcript::Row {
                                    role: "assistant".into(),
                                    text: "Streaming output".into(),
                                    first: true,
                                    sent_at: None,
                                }],
                                cx,
                            )
                        });
                        cx.notify();
                    });
                })
                .unwrap();
            visual.refresh().unwrap();
            visual.run_until_parked();
            assert_eq!(
                projects.read_with(visual, |v, _| v.renders),
                before[0],
                "streaming must reuse the project rail"
            );
            let before = transcript.read_with(visual, |v, _| v.render_passes);
            if !compact {
                let first = visual.debug_bounds("rail-project-button-0").unwrap();
                visual.simulate_mouse_move(first.center(), None, Default::default());
                visual.run_until_parked();
                let second = visual.debug_bounds("rail-project-button-1").unwrap();
                visual.simulate_mouse_move(second.center(), None, Default::default());
                visual.run_until_parked();
                assert_eq!(
                    transcript.read_with(visual, |v, _| v.render_passes),
                    before,
                    "rail hover must not rebuild the chat"
                );
            }
        }
    }
}
