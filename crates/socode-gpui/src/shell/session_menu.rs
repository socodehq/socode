//! A chat's side menu: where it runs, what it produced, its pages, the
//! sessions started from it and its changes.
use super::*;
use crate::{
    review::ReviewTab,
    right_panel::{DIFF_ADD, DIFF_DEL, format_integer, selection, stroke, tabular},
    theme::{background_base, content, icon, icon_button, section_label, tip},
};
use socode_core::{files::path_key, visual::VisualDocument};
use std::path::{Path, PathBuf};

pub(super) const MENU_WIDTH: f32 = 264.;

/// Something the session produced: a document it wrote, or a visual it showed
/// at transcript row `row`.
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
}

struct MenuPr {
    number: String,
    url: String,
    detail: Option<String>,
    glyph: &'static str,
    title: Option<String>,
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

fn home_relative(path: &str) -> String {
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

fn section(
    host: i64,
    name: &'static str,
    title: &'static str,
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
        .child(section_label(title))
        .children(rows)
        .into_any_element()
}

fn menu_row(
    id: impl Into<gpui::ElementId>,
    selector: String,
    mark: impl IntoElement,
    label: String,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || selector)
        .h(px(28.))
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
                .text_size(px(13.))
                .text_color(content(0.85))
                .child(label),
        )
}

fn pressable(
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

fn row_detail(text: String) -> gpui::Div {
    div()
        .flex_shrink_0()
        .max_w(px(96.))
        .truncate()
        .text_size(px(12.))
        .text_color(content(0.45))
        .child(text)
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
            (visuals.into_iter()).map(|(id, title, row)| Output::Visual { id, row, title }),
        );
        outputs
    }

    /// This session's open pages, newest first (pane ids count down).
    fn menu_pages(&self, host: i64) -> Vec<i64> {
        let mut pages: Vec<i64> = (self.workspace.browser_panes.iter())
            .filter(|(pane, page)| {
                (page.owner == host || page.opened_by == Some(host))
                    && self.workspace.is_open(**pane)
                    && !self.workspace.browse.owns(**pane)
            })
            .map(|(pane, _)| *pane)
            .collect();
        pages.sort_unstable();
        pages
    }

    fn menu_sub_sessions(&self, host: i64, cx: &App) -> Vec<i64> {
        let tasks = (self.orchestration_summaries.get(&host))
            .into_iter()
            .flat_map(|summary| summary.tasks.iter().filter_map(|task| task.session));
        let mut ids: Vec<i64> = (self.started_by.iter())
            .filter(|(_, caller)| **caller == host)
            .map(|(child, _)| *child)
            .chain(tasks)
            .filter(|id| {
                self.session_summaries.contains_key(id)
                    && !self.deleting.contains(id)
                    && !self.session_metadata(*id, cx).summary.archived
            })
            .collect();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        ids.dedup();
        ids
    }

    /// The branch's pull request while the Changes view reads this checkout,
    /// else the one the session is linked to.
    fn menu_pr(&self, host: i64, cx: &App) -> Option<MenuPr> {
        let folder = self.session_working_copy(host, cx);
        let branch_pr = (path_key(&self.git.read(cx).root) == path_key(folder))
            .then(|| {
                (self.right_panel.as_ref()).and_then(|panel| panel.read(cx).changes.read(cx).pr())
            })
            .flatten()
            .filter(|pr| !pr.url.is_empty());
        if let Some(pr) = branch_pr {
            return Some(MenuPr {
                number: format!("#{}", pr.number),
                url: pr.url.clone(),
                detail: Some(pr.state.clone()),
                glyph: match pr.state.as_str() {
                    "merged" => "git-merge",
                    "closed" => "git-pull-request-closed",
                    _ => "git-pull-request",
                },
                title: Some(pr.title.clone()),
            });
        }
        let item = (self.session_metadata(host, cx).summary.work_item.as_ref())
            .filter(|item| item.kind == "pr")?;
        Some(MenuPr {
            number: format!("#{}", item.number),
            url: item.url.clone(),
            detail: (item.repo.rsplit('/').next())
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            glyph: "git-pull-request",
            title: None,
        })
    }
}

// ---- What a row does ----

impl Shell {
    pub(super) fn session_menu_open(&self, host: i64) -> bool {
        self.session_panel_on()
            && (self.workspace.session_panels.get(&host)).is_some_and(|panel| panel.menu)
    }

    pub(super) fn toggle_session_menu(&mut self, host: i64, cx: &mut Context<Self>) {
        let panel = self.workspace.session_panels.entry(host).or_default();
        panel.menu = !panel.menu;
        self.persist(cx);
        cx.notify();
    }

    /// A row was chosen: a menu lying over the chat and its panel gets out
    /// of the way of what the row opens.
    fn menu_chose(&mut self, host: i64) {
        if !self.menu_docked(host)
            && let Some(panel) = self.workspace.session_panels.get_mut(&host)
        {
            panel.menu = false;
        }
    }

    fn open_menu_file(
        &mut self,
        host: i64,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = self.session_working_copy(host, cx).to_owned();
        self.menu_chose(host);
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
        self.menu_chose(host);
        self.focus_pane(host, window, cx);
        self.uncover_chat(host);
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

    fn open_menu_page(
        &mut self,
        host: i64,
        pane: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_chose(host);
        self.workspace.add_to_panel(host, pane, true);
        self.open_panel_tab(pane, window, cx);
    }

    fn open_menu_url(
        &mut self,
        host: i64,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.create_browser_pane(host, url);
        self.open_menu_page(host, pane, window, cx);
    }

    fn open_menu_sub_session(
        &mut self,
        host: i64,
        child: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_chose(host);
        if !self.open_sub_session(host, child, window, cx) {
            self.open(child, window, cx);
        }
    }

    fn open_menu_changes(&mut self, host: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.sessions.get(&host) else {
            return;
        };
        let cwd = view.read(cx).review.read(cx).session().1.to_owned();
        self.menu_chose(host);
        self.focus_pane(host, window, cx);
        self.open_review_tab(
            ReviewTab::Session {
                cwd,
                session: host,
                path: None,
            },
            OpenIn::default(),
            window,
            cx,
        );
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
                icon_button("session-menu-toggle", "Session Menu", "sidebar-right")
                    .debug_selector(move || format!("session-menu-toggle-{visible}"))
                    .when(self.session_menu_open(visible), |d| d.bg(content(0.07)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_session_menu(visible, cx)),
                    )
            })
    }

    pub(super) fn session_menu(
        &mut self,
        host: i64,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.session_summaries.contains_key(&host) {
            return div().into_any_element();
        }
        let sections = [
            Some(self.menu_environment(host, cx)),
            self.menu_output_section(host, cx),
            Some(self.menu_browser_section(host, cx)),
            Some(self.menu_sub_session_section(host, cx)),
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
            .bg(background_base())
            .border_l_1()
            .border_color(stroke())
            .children(sections.into_iter().flatten())
            .into_any_element()
    }

    /// The panel tab on screen beside `host`, for marking its row.
    fn menu_shown_tab(&self, host: i64) -> Option<i64> {
        (self.workspace.session_panels.get(&host))
            .filter(|panel| !panel.hidden && !panel.tabs.is_empty())
            .map(|panel| panel.visible)
    }

    fn menu_environment(&self, host: i64, cx: &mut Context<Self>) -> AnyElement {
        let cwd = self.session_metadata(host, cx).summary.cwd.clone();
        let folder = self.session_working_copy(host, cx).to_owned();
        let branch = self.menu_branch(host, cx);
        let key = host as usize;
        let reveal = PathBuf::from(&folder);
        let shown = home_relative(&folder);
        let mut rows = vec![
            menu_row(
                ("session-menu-project", key),
                format!("session-menu-project-{host}"),
                self.project_mark(&cwd, 16.),
                self.project_label(&cwd),
            )
            .into_any_element(),
            pressable(
                menu_row(
                    ("session-menu-folder", key),
                    format!("session-menu-folder-{host}"),
                    icon("folder", 16.),
                    shown.clone(),
                ),
                format!("{REVEAL_LABEL}: {shown}"),
                false,
            )
            .tooltip(tip(REVEAL_LABEL))
            .on_click(move |_, _, cx| cx.reveal_path(&reveal))
            .into_any_element(),
        ];
        if let Some(branch) = branch {
            rows.push(
                menu_row(
                    ("session-menu-branch", key),
                    format!("session-menu-branch-{host}"),
                    icon("git-branch", 16.),
                    branch,
                )
                .into_any_element(),
            );
        }
        if path_key(&folder) != path_key(&cwd) {
            rows.push(
                menu_row(
                    ("session-menu-worktree", key),
                    format!("session-menu-worktree-{host}"),
                    icon("layers-01", 16.),
                    project_name(&folder),
                )
                .into_any_element(),
            );
        }
        section(host, "environment", "Environment", rows)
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
                    .tooltip(tip(relative))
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
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.reveal_menu_visual(host, &visual, row, window, cx)
                }))
                .into_any_element(),
            });
        }
        Some(section(host, "outputs", "Outputs", rows))
    }

    fn menu_browser_section(&self, host: i64, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.menu_shown_tab(host);
        let mut rows = Vec::new();
        for pane in self.menu_pages(host) {
            let title = self.browser_pane_title(pane, cx).unwrap_or_default();
            let favicon = (self.workspace.browser_panes.get(&pane))
                .and_then(|page| page.favicon.clone())
                .and_then(|url| crate::favicons::icon(&url, 16., cx));
            let mark = match favicon {
                Some(image) => gpui::img(image)
                    .size(px(16.))
                    .rounded(px(3.))
                    .into_any_element(),
                None => icon("globe", 16.).into_any_element(),
            };
            rows.push(
                pressable(
                    menu_row(
                        ("session-menu-page", pane as usize),
                        format!("session-menu-page-{pane}"),
                        mark,
                        title.clone(),
                    ),
                    title,
                    shown == Some(pane),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_menu_page(host, pane, window, cx)
                }))
                .into_any_element(),
            );
        }
        rows.push(
            pressable(
                menu_row(
                    ("session-menu-new-page", host as usize),
                    format!("session-menu-new-page-{host}"),
                    icon("plus", 16.),
                    "New Page".to_owned(),
                ),
                "New Page".to_owned(),
                false,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.menu_chose(host);
                this.run_panel_add_menu(host, "browser", window, cx)
            }))
            .into_any_element(),
        );
        section(host, "browser", "Browser", rows)
    }

    fn menu_sub_session_section(&self, host: i64, cx: &mut Context<Self>) -> AnyElement {
        let shown = self.menu_shown_tab(host);
        let mut rows = Vec::new();
        for id in self.menu_sub_sessions(host, cx) {
            let Some(face) = self.tab_face(id, cx) else {
                continue;
            };
            let (tile, mark) = self.pane_tile(&face.mark, true);
            rows.push(
                pressable(
                    menu_row(
                        ("session-menu-subsession", id as usize),
                        format!("session-menu-subsession-{id}"),
                        crate::tab_tile::mark_tile(&TAB_TILE, tile, mark),
                        face.title.clone(),
                    ),
                    face.title,
                    shown == Some(id),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_menu_sub_session(host, id, window, cx)
                }))
                .into_any_element(),
            );
        }
        rows.push(
            pressable(
                menu_row(
                    ("session-menu-new-subsession", host as usize),
                    format!("session-menu-new-subsession-{host}"),
                    icon("plus", 16.),
                    "New Sub-session".to_owned(),
                ),
                "New Sub-session".to_owned(),
                false,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.menu_chose(host);
                this.new_sub_session(host, window, cx)
            }))
            .into_any_element(),
        );
        section(host, "subsessions", "Sub-sessions", rows)
    }

    fn menu_changes_section(&self, host: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let totals =
            (self.sessions.get(&host)).and_then(|view| view.read(cx).review.read(cx).totals());
        let pr = self.menu_pr(host, cx);
        let mut rows = Vec::new();
        if let Some((files, additions, deletions)) = totals {
            let label = if files == 1 {
                "1 file".to_owned()
            } else {
                format!("{files} files")
            };
            let stats = div()
                .flex_shrink_0()
                .flex()
                .gap(px(6.))
                .text_size(px(12.))
                .font_features(tabular())
                .child(
                    div()
                        .text_color(rgb(DIFF_ADD))
                        .child(format!("+{}", format_integer(additions))),
                )
                .child(
                    div()
                        .text_color(rgb(DIFF_DEL))
                        .child(format!("-{}", format_integer(deletions))),
                );
            rows.push(
                pressable(
                    menu_row(
                        ("session-menu-files", host as usize),
                        format!("session-menu-files-{host}"),
                        icon("file-diff", 16.),
                        label.clone(),
                    ),
                    format!("Review {label}"),
                    false,
                )
                .child(stats)
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.open_menu_changes(host, window, cx)
                    }),
                )
                .into_any_element(),
            );
        }
        if let Some(pr) = pr {
            let url = pr.url;
            rows.push(
                pressable(
                    menu_row(
                        ("session-menu-pr", host as usize),
                        format!("session-menu-pr-{host}"),
                        icon(pr.glyph, 16.),
                        pr.number.clone(),
                    ),
                    format!("Open PR {}", pr.number),
                    false,
                )
                .children(pr.detail.map(row_detail))
                .when_some(pr.title, |d, title| d.tooltip(tip(title)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_menu_url(host, url.clone(), window, cx)
                }))
                .into_any_element(),
            );
        }
        (!rows.is_empty()).then(|| section(host, "changes", "Changes", rows))
    }
}

#[cfg(test)]
#[path = "session_menu_tests.rs"]
mod tests;
