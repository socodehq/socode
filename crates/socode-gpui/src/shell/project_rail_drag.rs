//! Dragging the project tree's sessions and folders. A session dropped
//! between a folder's sessions goes there, in that place; dropped on a
//! folder's row it goes first in that folder; dropped on the project's own
//! row or its loose sessions it leaves its folder; a loose session dropped
//! on another makes a folder of the two; a session of Chats dropped on
//! another project moves there. A folder moves among the project's folders.
use super::project_rail::ProjectRailRow;
use super::*;

/// How far the pointer travels before a press becomes a drag.
const DRAG_THRESHOLD: f32 = 4.;
/// How close to the list's top or bottom edge a drag scrolls it.
const SCROLL_ZONE: f32 = 36.;
/// The fastest the list scrolls under a drag, per frame.
const SCROLL_STEP: f32 = 14.;

/// A tree row whose bounds a drag reads.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum TreeRow {
    Session(i64),
    Folder { project: String, id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TreeDragItem {
    Session(i64),
    Folder(String),
}

/// What a drop does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TreeDrop {
    /// Files the session in `folder` before `before` (last with `None`);
    /// `shown` is the folder's sessions as the tree lists them.
    InFolder {
        folder: String,
        before: Option<i64>,
        shown: Vec<i64>,
    },
    /// Takes the session out of its folder.
    Unfile,
    /// A new folder of the session and this one.
    NewFolder(i64),
    /// Moves the conversation to another project.
    Project(String),
    /// Moves the folder before this one, or last with `None`.
    FolderBefore(Option<String>),
}

/// How the tree shows where a drop lands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TreeMark {
    /// A line along the row's top edge, or its bottom one with `below`.
    Line { row: TreeRow, below: bool },
    /// The row itself is the target.
    Row(TreeRow),
    /// A project's row is the target.
    Project(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TreeTarget {
    pub(super) drop: TreeDrop,
    pub(super) mark: TreeMark,
    /// What the drop does, under the dragged title; none for a reorder.
    pub(super) caption: Option<String>,
}

pub(super) struct TreeDrag {
    pub(super) project: String,
    pub(super) item: TreeDragItem,
    label: SharedString,
    start: Point<Pixels>,
    pub(super) position: Point<Pixels>,
    pub(super) active: bool,
    pub(super) target: Option<TreeTarget>,
}

/// Where a row stands in the tree, as a drag sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Project(String),
    Folder {
        project: String,
        folder: String,
    },
    Member {
        project: String,
        folder: String,
        id: i64,
    },
    Loose {
        project: String,
        id: i64,
    },
}

impl Shell {
    /// The tree's rows a drag can land on, top to bottom, with where each
    /// was last drawn. Rows out of sight have no bounds and are left out.
    fn tree_places(&self) -> Vec<(Place, Bounds<Pixels>)> {
        let mut places = Vec::new();
        let mut folder: Option<(String, String)> = None;
        for row in &self.project_rail_list.rows {
            let place = match row {
                ProjectRailRow::Project { path, .. } => {
                    folder = None;
                    Place::Project(path.clone())
                }
                ProjectRailRow::Folder { project, id, .. } => {
                    folder = Some((project.clone(), id.clone()));
                    Place::Folder {
                        project: project.clone(),
                        folder: id.clone(),
                    }
                }
                ProjectRailRow::WorktreeSession { project, id, .. } => match &folder {
                    Some((p, f)) if p == project => Place::Member {
                        project: project.clone(),
                        folder: f.clone(),
                        id: *id,
                    },
                    _ => continue,
                },
                ProjectRailRow::Session { project, id, .. } => {
                    folder = None;
                    Place::Loose {
                        project: project.clone(),
                        id: *id,
                    }
                }
                // A subagent's row follows its session's, inside the folder.
                ProjectRailRow::Subagent { .. } => continue,
                _ => {
                    folder = None;
                    continue;
                }
            };
            let bounds = match &place {
                Place::Project(path) => self.project_rail_list.bounds.get(path),
                Place::Folder { project, folder } => {
                    self.project_rail_list.row_bounds.get(&TreeRow::Folder {
                        project: project.clone(),
                        id: folder.clone(),
                    })
                }
                Place::Member { id, .. } | Place::Loose { id, .. } => self
                    .project_rail_list
                    .row_bounds
                    .get(&TreeRow::Session(*id)),
            };
            if let Some(bounds) = bounds.and_then(AnchorSlot::get) {
                places.push((place, bounds));
            }
        }
        places
    }

    /// Starts following a press on a session's or folder's row; it becomes
    /// a drag once the pointer moves.
    pub(super) fn press_tree_row(
        &mut self,
        project: &str,
        item: TreeDragItem,
        label: impl Into<SharedString>,
        event: &MouseDownEvent,
    ) {
        self.tree_skip_click = false;
        if event.modifiers.shift || event.modifiers.platform || event.modifiers.control {
            return;
        }
        self.tree_drag = Some(TreeDrag {
            project: project.to_owned(),
            item,
            label: label.into(),
            start: event.position,
            position: event.position,
            active: false,
            target: None,
        });
    }

    /// A press on a row that clicks through, unless it ended a drag.
    pub(super) fn tree_click_was_drag(&mut self) -> bool {
        std::mem::take(&mut self.tree_skip_click)
    }

    pub(super) fn move_tree_drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.tree_drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.cancel_tree_drag(cx);
            return;
        }
        drag.position = event.position;
        if !drag.active {
            let delta = event.position - drag.start;
            if delta.x.as_f32().hypot(delta.y.as_f32()) < DRAG_THRESHOLD {
                return;
            }
            let item = drag.item.clone();
            // A session listed under a worktree stays where it works.
            let movable = match item {
                TreeDragItem::Session(id) => self.tree_places().iter().any(|(place, _)| {
                    matches!(place, Place::Member { id: m, .. } | Place::Loose { id: m, .. } if *m == id)
                }),
                TreeDragItem::Folder(_) => true,
            };
            if !movable {
                self.tree_drag = None;
                return;
            }
            let drag = self.tree_drag.as_mut().unwrap();
            drag.active = true;
            self.tree_skip_click = true;
            self.close_menu(cx);
            self.close_preview(cx);
        }
        self.retarget_tree_drag(cx);
        if self.tree_scroll_speed().is_some() {
            self.ensure_tree_autoscroll(cx);
        }
        cx.notify();
    }

    fn retarget_tree_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = &self.tree_drag else {
            return;
        };
        let target = self.tree_target(drag, cx);
        let drag = self.tree_drag.as_mut().unwrap();
        if drag.target != target {
            drag.target = target;
            self.projects_frame.update(cx, |_, cx| cx.notify());
        }
    }

    pub(super) fn cancel_tree_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.tree_drag.take() else {
            return;
        };
        self.tree_scroll = None;
        if drag.active {
            self.projects_frame.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    pub(super) fn finish_tree_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.tree_drag.take() else {
            return;
        };
        self.tree_scroll = None;
        if !drag.active {
            return;
        }
        self.projects_frame.update(cx, |_, cx| cx.notify());
        cx.notify();
        let Some(target) = drag.target else {
            return;
        };
        let project = drag.project;
        match (drag.item, target.drop) {
            (
                TreeDragItem::Session(id),
                TreeDrop::InFolder {
                    folder,
                    before,
                    shown,
                },
            ) => self.update_project_groups(&project, cx, |groups| {
                groups.place_in_folder(&folder, id, before, &shown)
            }),
            (TreeDragItem::Session(id), TreeDrop::Unfile) => {
                self.update_project_groups(&project, cx, |groups| groups.remove_sessions(&[id]))
            }
            (TreeDragItem::Session(id), TreeDrop::NewFolder(other)) => {
                let folder = format!("{:x}", socode_core::time::now_ms() ^ ((id as u64) << 40));
                self.update_project_groups(&project, cx, |groups| {
                    groups.create_folder(&[other, id], folder.clone());
                });
                self.name_new_folder(&project, folder, window, cx);
            }
            (TreeDragItem::Session(id), TreeDrop::Project(to)) => {
                self.move_session_to_project(id, to, window, cx)
            }
            (TreeDragItem::Folder(folder), TreeDrop::FolderBefore(before)) => self
                .update_project_groups(&project, cx, |groups| {
                    groups.move_folder(&folder, before.as_deref())
                }),
            _ => {}
        }
    }

    /// Where the drag would land now, if anywhere.
    fn tree_target(&self, drag: &TreeDrag, cx: &App) -> Option<TreeTarget> {
        let at = drag.position;
        let viewport = self.project_rail_viewport()?;
        if !viewport.contains(&at) {
            return None;
        }
        let places = self.tree_places();
        // Between two rows (a card's gap) the nearer one counts.
        let hit = places
            .iter()
            .position(|(_, b)| b.contains(&at))
            .or_else(|| {
                (places.iter().enumerate())
                    .filter(|(_, (_, b))| at.x >= b.left() && at.x <= b.right())
                    .map(|(ix, (_, b))| {
                        let gap = (b.top() - at.y).max(at.y - b.bottom()).as_f32();
                        (ix, gap)
                    })
                    .filter(|(_, gap)| *gap <= 10.)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(ix, _)| ix)
            })?;
        let groups = self.groups.get(&drag.project).cloned().unwrap_or_default();
        match &drag.item {
            TreeDragItem::Session(id) => self.session_target(*id, drag, &places, hit, &groups, cx),
            TreeDragItem::Folder(folder) => folder_target(folder, drag, &places, hit, &groups),
        }
    }

    fn session_target(
        &self,
        id: i64,
        drag: &TreeDrag,
        places: &[(Place, Bounds<Pixels>)],
        hit: usize,
        groups: &socode_core::session_groups::Groups,
        cx: &App,
    ) -> Option<TreeTarget> {
        let project = &drag.project;
        let from = groups.folder_of(id).map(|f| f.id.clone());
        let shown = |folder: &str| -> Vec<i64> {
            (places.iter())
                .filter_map(|(place, _)| match place {
                    Place::Member {
                        project: p,
                        folder: f,
                        id,
                    } if p == project && f == folder => Some(*id),
                    _ => None,
                })
                .collect()
        };
        let into = |folder: &str, before: Option<i64>, mark: TreeMark| {
            let shown = shown(folder);
            // Dropped where it already is, nothing moves.
            if from.as_deref() == Some(folder) {
                let at = shown.iter().position(|s| *s == id);
                let next = at.and_then(|at| shown.get(at + 1).copied());
                if before == Some(id) || (at.is_some() && before == next) {
                    return None;
                }
                if at.is_none() && shown.is_empty() {
                    return None;
                }
            }
            let name = groups.folder(folder).map(|f| f.name.clone())?;
            Some(TreeTarget {
                caption: (from.as_deref() != Some(folder)).then(|| format!("Move to {name}")),
                drop: TreeDrop::InFolder {
                    folder: folder.to_owned(),
                    before,
                    shown,
                },
                mark,
            })
        };
        let (place, bounds) = &places[hit];
        match place {
            Place::Folder { project: p, folder } if p == project => {
                let first = shown(folder).first().copied();
                into(
                    folder,
                    first,
                    TreeMark::Row(TreeRow::Folder {
                        project: p.clone(),
                        id: folder.clone(),
                    }),
                )
            }
            Place::Member {
                project: p,
                folder,
                id: over,
            } if p == project => {
                if *over == id {
                    return None;
                }
                let below = drag.position.y > bounds.center().y;
                let before = if below {
                    let shown = shown(folder);
                    let at = shown.iter().position(|s| s == over)?;
                    shown.get(at + 1).copied()
                } else {
                    Some(*over)
                };
                into(
                    folder,
                    before,
                    TreeMark::Line {
                        row: TreeRow::Session(*over),
                        below,
                    },
                )
            }
            Place::Loose {
                project: p,
                id: over,
            } if p == project && *over != id => {
                if from.is_some() {
                    Some(TreeTarget {
                        drop: TreeDrop::Unfile,
                        mark: TreeMark::Project(p.clone()),
                        caption: Some("Remove from folder".into()),
                    })
                } else {
                    Some(TreeTarget {
                        drop: TreeDrop::NewFolder(*over),
                        mark: TreeMark::Row(TreeRow::Session(*over)),
                        caption: Some("New folder with both".into()),
                    })
                }
            }
            Place::Project(path) if path == project => from.is_some().then(|| TreeTarget {
                drop: TreeDrop::Unfile,
                mark: TreeMark::Project(path.clone()),
                caption: Some("Remove from folder".into()),
            }),
            // Only a conversation of Chats has a project to move to.
            Place::Project(path)
                if self.workspace.is_chats(project)
                    && !self.workspace.is_chats(path)
                    && !self.session_metadata(id, cx).busy =>
            {
                Some(TreeTarget {
                    drop: TreeDrop::Project(path.clone()),
                    mark: TreeMark::Project(path.clone()),
                    caption: Some(format!("Move to {}", self.project_label(path))),
                })
            }
            _ => None,
        }
    }

    /// The mark a row draws for the drag in progress.
    pub(super) fn tree_mark(&self) -> Option<&TreeMark> {
        let drag = self.tree_drag.as_ref().filter(|d| d.active)?;
        drag.target.as_ref().map(|t| &t.mark)
    }

    /// Whether `row` is the one being dragged, drawn faded.
    pub(super) fn tree_row_dragged(&self, row: &TreeRow) -> bool {
        let Some(drag) = self.tree_drag.as_ref().filter(|d| d.active) else {
            return false;
        };
        match (&drag.item, row) {
            (TreeDragItem::Session(a), TreeRow::Session(b)) => a == b,
            (TreeDragItem::Folder(a), TreeRow::Folder { project, id }) => {
                a == id && *project == drag.project
            }
            _ => false,
        }
    }

    pub(super) fn tree_project_marked(&self, path: &str) -> bool {
        matches!(self.tree_mark(), Some(TreeMark::Project(p)) if p == path)
    }

    /// The drop mark over a tree row: an accent line on its edge, or the
    /// row tinted. `indent` is where the row's content starts.
    pub(super) fn tree_row_decor(&self, row: &TreeRow, indent: f32) -> Option<AnyElement> {
        let mark = self.tree_mark()?;
        let accent = crate::theme::accent_color();
        let left = project_rail_tree::CARD_ROW_PADDING + indent;
        let right = project_rail_tree::CARD_ROW_PADDING;
        match mark {
            // Drawn last, so the next row does not cover its lower half.
            TreeMark::Line { row: r, below } if r == row => Some(
                gpui::deferred(
                    div()
                        .debug_selector(|| "tree-drop-line".into())
                        .absolute()
                        .left(px(left - 3.))
                        .right(px(right))
                        .when(*below, |d| d.bottom(px(-3.)))
                        .when(!*below, |d| d.top(px(-3.)))
                        .h(px(6.))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .size(px(6.))
                                .flex_shrink_0()
                                .rounded_full()
                                .border_1()
                                .border_color(accent)
                                .bg(content(0.)),
                        )
                        .child(div().flex_1().h(px(2.)).rounded_full().bg(accent)),
                )
                .with_priority(2)
                .into_any_element(),
            ),
            TreeMark::Row(r) if r == row => {
                let mut wash = accent;
                wash.a = 0.16;
                let mut edge = accent;
                edge.a = 0.6;
                Some(
                    div()
                        .debug_selector(|| "tree-drop-row".into())
                        .absolute()
                        .left(px(left))
                        .right(px(right))
                        .top_0()
                        .bottom_0()
                        .rounded_md()
                        .bg(wash)
                        .border_1()
                        .border_color(edge)
                        .into_any_element(),
                )
            }
            _ => None,
        }
    }

    /// The dragged row's title beside the pointer, with what the drop does.
    pub(super) fn tree_drag_ghost(&self) -> Option<AnyElement> {
        let drag = self.tree_drag.as_ref().filter(|d| d.active)?;
        let glyph = match drag.item {
            TreeDragItem::Session(_) => "message-square",
            TreeDragItem::Folder(_) => "folder",
        };
        let caption = drag.target.as_ref().and_then(|t| t.caption.clone());
        let blocked = drag.target.is_none();
        Some(
            gpui::deferred(
                div()
                    .id("tree-drag-ghost")
                    .debug_selector(|| "tree-drag-ghost".into())
                    .absolute()
                    .left(drag.position.x + px(14.))
                    .top(drag.position.y + px(6.))
                    .max_w(px(260.))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(content(0.12))
                    .bg(crate::theme::floating_fill())
                    .shadow_md()
                    .opacity(if blocked { 0.75 } else { 1. })
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(px(12.))
                            .text_color(content(0.9))
                            .child(icon(glyph, 12.).text_color(content(0.55)))
                            .child(div().min_w_0().truncate().child(drag.label.clone())),
                    )
                    .when_some(caption, |d, caption| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(crate::theme::accent_color())
                                .child(caption),
                        )
                    }),
            )
            .with_priority(5)
            .into_any_element(),
        )
    }

    /// How fast the list scrolls under the drag: negative up, `None` when
    /// the pointer is not near an edge.
    fn tree_scroll_speed(&self) -> Option<f32> {
        let drag = self.tree_drag.as_ref().filter(|d| d.active)?;
        let viewport = self.project_rail_viewport()?;
        let (x, y) = (drag.position.x, drag.position.y);
        if x < viewport.left() || x > viewport.right() {
            return None;
        }
        let top = (y - viewport.top()).as_f32();
        let bottom = (viewport.bottom() - y).as_f32();
        let pull = |distance: f32| ((SCROLL_ZONE - distance.max(0.)) / SCROLL_ZONE).min(1.);
        if top < SCROLL_ZONE {
            Some(-SCROLL_STEP * pull(top))
        } else if bottom < SCROLL_ZONE {
            Some(SCROLL_STEP * pull(bottom))
        } else {
            None
        }
    }

    /// Scrolls the list a step each frame while the drag waits at an edge.
    /// Each step first aims at the rows the last frame drew.
    fn ensure_tree_autoscroll(&mut self, cx: &mut Context<Self>) {
        if self.tree_scroll.is_some() {
            return;
        }
        self.tree_scroll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(16))
                    .await;
                let more = this
                    .update(cx, |this, cx| {
                        let Some(speed) = this.tree_scroll_speed() else {
                            this.tree_scroll = None;
                            return false;
                        };
                        this.retarget_tree_drag(cx);
                        this.scroll_project_rail(px(speed), cx);
                        true
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        }));
    }
}

/// Where a dragged folder would go: before the folder whose upper half is
/// under the pointer, or after the one whose lower half is.
fn folder_target(
    folder: &str,
    drag: &TreeDrag,
    places: &[(Place, Bounds<Pixels>)],
    hit: usize,
    groups: &socode_core::session_groups::Groups,
) -> Option<TreeTarget> {
    let project = &drag.project;
    // Each listed folder of the project with the extent of its block.
    let mut blocks: Vec<(String, Bounds<Pixels>, TreeRow)> = Vec::new();
    for (place, bounds) in places {
        match place {
            Place::Folder { project: p, folder } if p == project => blocks.push((
                folder.clone(),
                *bounds,
                TreeRow::Folder {
                    project: p.clone(),
                    id: folder.clone(),
                },
            )),
            Place::Member {
                project: p,
                folder,
                id,
            } if p == project => {
                if let Some(block) = blocks.last_mut().filter(|b| b.0 == *folder) {
                    block.1 = block.1.union(bounds);
                    block.2 = TreeRow::Session(*id);
                }
            }
            _ => {}
        }
    }
    let header = |id: &str| TreeRow::Folder {
        project: project.clone(),
        id: id.to_owned(),
    };
    let order: Vec<&str> = groups.folders.iter().map(|f| f.id.as_str()).collect();
    let from = order.iter().position(|f| *f == folder)?;
    let (before, mark) = match &places[hit].0 {
        Place::Folder {
            project: p,
            folder: over,
        }
        | Place::Member {
            project: p,
            folder: over,
            ..
        } if p == project => {
            let (_, block, last) = blocks.iter().find(|b| b.0 == *over)?;
            if drag.position.y < block.center().y {
                (
                    Some(over.clone()),
                    TreeMark::Line {
                        row: header(over),
                        below: false,
                    },
                )
            } else {
                let at = order.iter().position(|f| f == over)?;
                (
                    order.get(at + 1).map(|f| f.to_string()),
                    TreeMark::Line {
                        row: last.clone(),
                        below: true,
                    },
                )
            }
        }
        // Below the folders, among the loose sessions: last.
        Place::Loose { project: p, .. } if p == project => {
            let (_, _, last) = blocks.last()?;
            (
                None,
                TreeMark::Line {
                    row: last.clone(),
                    below: true,
                },
            )
        }
        _ => return None,
    };
    let to = before
        .as_deref()
        .and_then(|b| order.iter().position(|f| *f == b))
        .unwrap_or(order.len());
    if to == from || to == from + 1 {
        return None;
    }
    Some(TreeTarget {
        drop: TreeDrop::FolderBefore(before),
        mark,
        caption: None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::window;
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, WindowHandle, point, size};

    const PROJECT: &str = "/work/another-project";

    fn add_session(shell: &mut Shell, cx: &mut Context<Shell>) -> i64 {
        let mut summary = locked(&shell.store)
            .unwrap()
            .create("codex", PROJECT)
            .unwrap();
        summary.has_messages = true;
        let id = summary.id;
        shell.add(summary, cx);
        shell.session_summaries.get_mut(&id).unwrap().has_messages = true;
        if let Some(view) = shell.sessions.get(&id) {
            view.update(cx, |v, _| v.summary.has_messages = true);
        }
        id
    }

    /// The tree with PROJECT open: folder "f" holds `a`, `s1` and `s2`,
    /// folder "g" holds `s3`, and `s4` is loose.
    fn fixture(cx: &mut TestAppContext) -> (WindowHandle<Shell>, VisualTestContext, [i64; 5]) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, a, _) = window(cx);
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.simulate_resize(size(px(1500.), px(900.)));
        let ids = window
            .update(&mut visual, |shell, _, cx| {
                shell.workspace.classic_layout = true;
                shell.workspace.project_rail_open = true;
                shell.workspace.preferences.monos = false;
                shell.workspace.project_rail_expanded = [PROJECT.to_string()].into();
                let [s1, s2, s3, s4] = std::array::from_fn(|_| add_session(shell, cx));
                shell.update_project_groups(PROJECT, cx, |groups| {
                    groups.create_folder(&[s3], "g".into());
                    groups.create_folder(&[a, s1, s2], "f".into());
                });
                shell.invalidate_chrome(cx);
                [a, s1, s2, s3, s4]
            })
            .unwrap();
        visual.run_until_parked();
        (window, visual, ids)
    }

    fn at(visual: &mut VisualTestContext, id: String) -> Bounds<Pixels> {
        visual
            .debug_bounds(Box::leak(id.into_boxed_str()))
            .expect("the row is drawn")
    }

    /// Presses at `from`, drags to `to` and holds there.
    fn drag_to(visual: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
        visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(
            from + point(px(0.), px(8.)),
            MouseButton::Left,
            Default::default(),
        );
        visual.run_until_parked();
        visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
        visual.run_until_parked();
    }

    fn drop_at(visual: &mut VisualTestContext, at: Point<Pixels>) {
        visual.simulate_mouse_up(at, MouseButton::Left, Default::default());
        visual.run_until_parked();
    }

    /// The sessions the tree lists under folder `id`, top to bottom.
    fn listed(window: WindowHandle<Shell>, visual: &mut VisualTestContext, id: &str) -> Vec<i64> {
        window
            .update(visual, |shell, _, _| {
                let rows = &shell.project_rail_list.rows;
                let Some(start) = rows
                    .iter()
                    .position(|row| matches!(row, ProjectRailRow::Folder { id: f, .. } if f == id))
                else {
                    return Vec::new();
                };
                rows[start + 1..]
                    .iter()
                    .map_while(|row| match row {
                        ProjectRailRow::WorktreeSession { id, .. } => Some(*id),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap()
    }

    fn folder_of(
        window: WindowHandle<Shell>,
        visual: &mut VisualTestContext,
        id: i64,
    ) -> Option<String> {
        window
            .update(visual, |shell, _, _| {
                shell.groups[PROJECT].folder_of(id).map(|f| f.id.clone())
            })
            .unwrap()
    }

    #[gpui::test]
    fn sessions_reorder_within_a_folder_and_keep_that_order(cx: &mut TestAppContext) {
        let (window, mut visual, _) = fixture(cx);
        let visual = &mut visual;
        let before = listed(window, visual, "f");
        assert_eq!(before.len(), 3);
        let (top, bottom) = (before[0], before[2]);
        let from = at(visual, format!("rail-session-{top}")).center();
        let last = at(visual, format!("rail-session-{bottom}"));
        let to = point(last.center().x, last.bottom() - px(4.));
        drag_to(visual, from, to);
        assert!(visual.debug_bounds("tree-drag-ghost").is_some());
        assert!(
            visual.debug_bounds("tree-drop-line").is_some(),
            "a line shows where it lands"
        );
        drop_at(visual, to);
        assert!(visual.debug_bounds("tree-drag-ghost").is_none());
        let after = listed(window, visual, "f");
        assert_eq!(after, [before[1], before[2], before[0]]);
        window
            .update(visual, |shell, _, _| {
                assert!(shell.groups[PROJECT].folder("f").unwrap().ordered);
                // The drag did not click the row it started on.
                assert_ne!(shell.workspace.active, Some(top));
                let saved = locked(&shell.store).unwrap().groups(PROJECT).unwrap();
                assert!(saved.folder("f").unwrap().ordered);
            })
            .unwrap();
        // Moved above the first session, it leads the folder.
        let first = at(visual, format!("rail-session-{}", after[0]));
        let from = at(visual, format!("rail-session-{}", after[2])).center();
        let to = point(first.center().x, first.top() + px(4.));
        drag_to(visual, from, to);
        drop_at(visual, to);
        assert_eq!(listed(window, visual, "f"), [after[2], after[0], after[1]]);
    }

    #[gpui::test]
    fn sessions_move_into_and_out_of_folders(cx: &mut TestAppContext) {
        let (window, mut visual, [a, _, _, s3, s4]) = fixture(cx);
        let visual = &mut visual;
        // A loose session dropped on a folder's row goes first in it.
        let from = at(visual, format!("rail-session-{s4}")).center();
        let to = at(visual, "rail-folder-f".into()).center();
        drag_to(visual, from, to);
        assert!(visual.debug_bounds("tree-drop-row").is_some());
        drop_at(visual, to);
        assert_eq!(folder_of(window, visual, s4).as_deref(), Some("f"));
        assert_eq!(listed(window, visual, "f")[0], s4);
        // Between another folder's sessions: the last of "g" was s3.
        let from = at(visual, format!("rail-session-{a}")).center();
        let row = at(visual, format!("rail-session-{s3}"));
        let to = point(row.center().x, row.bottom() - px(4.));
        drag_to(visual, from, to);
        drop_at(visual, to);
        assert_eq!(listed(window, visual, "g"), [s3, a]);
        // Onto the project's own row: out of its folder.
        let ix = window
            .update(visual, |shell, _, _| {
                shell
                    .workspace
                    .projects
                    .iter()
                    .position(|p| p == PROJECT)
                    .unwrap()
            })
            .unwrap();
        let from = at(visual, format!("rail-session-{a}")).center();
        let to = at(visual, format!("rail-project-button-{ix}")).center();
        drag_to(visual, from, to);
        drop_at(visual, to);
        assert_eq!(folder_of(window, visual, a), None);
        // A filed session onto a loose one leaves its folder; "g" goes
        // with its last session.
        let from = at(visual, format!("rail-session-{s3}")).center();
        let to = at(visual, format!("rail-session-{a}")).center();
        drag_to(visual, from, to);
        drop_at(visual, to);
        assert_eq!(folder_of(window, visual, s3), None);
        assert!(
            window
                .update(visual, |shell, _, _| shell.groups[PROJECT]
                    .folder("g")
                    .is_none())
                .unwrap()
        );
        // A loose session onto another loose one: a folder of the two.
        let from = at(visual, format!("rail-session-{s3}")).center();
        let to = at(visual, format!("rail-session-{a}")).center();
        drag_to(visual, from, to);
        assert!(visual.debug_bounds("tree-drop-row").is_some());
        drop_at(visual, to);
        window
            .update(visual, |shell, _, _| {
                let groups = &shell.groups[PROJECT];
                let folder = groups.folder_of(a).unwrap();
                assert!(folder.session_ids.contains(&s3));
                assert!(
                    shell.folder_dialog.is_some(),
                    "the new folder is named next"
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn folders_reorder_and_escape_cancels_a_drag(cx: &mut TestAppContext) {
        let (window, mut visual, [a, ..]) = fixture(cx);
        let visual = &mut visual;
        let order = |window: WindowHandle<Shell>, visual: &mut VisualTestContext| {
            window
                .update(visual, |shell, _, _| {
                    (shell.groups[PROJECT].folders.iter())
                        .map(|f| f.id.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap()
        };
        assert_eq!(order(window, visual), ["f", "g"]);
        let from = at(visual, "rail-folder-g".into()).center();
        let header = at(visual, "rail-folder-f".into());
        let to = point(header.center().x, header.top() + px(3.));
        drag_to(visual, from, to);
        drop_at(visual, to);
        assert_eq!(order(window, visual), ["g", "f"]);
        window
            .update(visual, |shell, _, _| {
                assert!(
                    !shell.groups[PROJECT].folder("g").unwrap().collapsed,
                    "the drag did not click the folder shut"
                );
            })
            .unwrap();
        // Escape drops nothing.
        let from = at(visual, format!("rail-session-{a}")).center();
        let to = at(visual, "rail-folder-g".into()).center();
        drag_to(visual, from, to);
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(visual.debug_bounds("tree-drag-ghost").is_none());
        drop_at(visual, to);
        assert_eq!(folder_of(window, visual, a).as_deref(), Some("f"));
    }
}
