//! Browser mode's layout: the sidebar with the user at its head,
//! the pinned tabs and today's in one scrolling part and the projects' pages
//! at the foot in one of their own; the page's address and tools on a bar
//! over it, in the page's own colour (`browser/tone.rs`).
use super::browse_organize::{IconTarget, PinSpot};
use super::modes::{BrowseProject, BrowseTab};
use super::modes_ui::{
    DraggedBrowseFolder, DraggedBrowseTab, ROW_GAP, ROW_HEIGHT, ROW_ICON, ROW_RADIUS, faint,
    host_of, quiet,
};
use super::*;
use crate::browser::BrowserPage;
use crate::modes::BrowseSection;
use gpui::Hsla;

/// The bar over the page.
const BAR: f32 = 44.;
const BAR_BUTTON: f32 = 30.;
/// Narrower than this the bar leaves out Layers and Split View, and Ask its
/// word; the Copilot's header and a tab's menu have the two.
const BAR_NARROW: f32 = 450.;
/// Narrower still (beside an open Copilot): Forward, Reload, the pinned
/// extensions and Ask go too. The keys have the first two, the puzzle's menu
/// the extensions and the Copilot its own close button.
const BAR_TIGHT: f32 = 310.;
/// How much of the sidebar the projects may take before they scroll.
const PROJECTS_SHARE: f32 = 0.52;

/// The bar's ink on `tone`: near black on a light page, near white on a dark
/// one. The two meet where their contrast with the page is the same.
fn ink_on(tone: u32) -> Hsla {
    let linear = |v: u32| {
        let v = (v & 0xff) as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance =
        0.2126 * linear(tone >> 16) + 0.7152 * linear(tone >> 8) + 0.0722 * linear(tone);
    if luminance > 0.179 {
        rgb(0x17181b).into()
    } else {
        rgb(0xf2f3f5).into()
    }
}

impl Shell {
    pub(super) fn browse_sidebar_wide(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let browse = &self.workspace.browse;
        let tabs = |panes: &[i64]| -> Vec<BrowseTab> {
            (panes.iter())
                .filter_map(|pane| self.browse_tab(*pane, cx))
                .collect()
        };
        let favorites = tabs(&browse.favorite_panes());
        // Recents folded lists the tab on screen alone.
        let recent = browse.today();
        let clear = !recent.is_empty();
        let today = tabs(&self.browse_shown_recents(recent));
        let projects = self.browse_projects();
        self.browse_note_rows(&today, &projects, cx);

        let mut list: Vec<AnyElement> = Vec::new();
        self.browse_pinned_rows(&mut list, cx);
        if !list.is_empty() {
            list.insert(0, self.browse_section_heading("Pinned", None, cx));
        }
        list.push(self.browse_section_heading("Recents", Some(clear), cx));
        for tab in today {
            let pane = tab.pane;
            let row = self.browse_row(tab, 0, cx);
            list.push(self.browse_row_in(IconTarget::Tab(pane), row));
        }

        div()
            .id("browse-sidebar")
            .debug_selector(|| "browse-sidebar".into())
            .role(Role::Navigation)
            .aria_label("Browser tabs")
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .px(px(8.))
            .pt(px(4.))
            .children(self.browse_user_pull_slide(false))
            .child(self.browse_favorites(favorites, cx))
            .child(
                div()
                    .id("browse-tabs")
                    .debug_selector(|| "browse-tabs".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.browse_live.tabs_scroll)
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap(px(ROW_GAP))
                    .children(list)
                    // The room under the last row: the sidebar's menu.
                    .child(
                        div()
                            .id("browse-sidebar-room")
                            .flex_1()
                            .min_h(px(24.))
                            .on_drag(
                                super::panel_places::DraggedLayoutItem::sidebar(),
                                |dragged, _, _, cx| cx.new(|_| dragged.clone()),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.open_menu(
                                        MenuTarget::BrowseSidebar,
                                        Anchor::Point(event.position),
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .on_drop(cx.listener(|this, dragged: &DraggedBrowseTab, _, cx| {
                                this.browse_place(dragged.pane, BrowseSection::Today, None, cx)
                            })),
                    ),
            )
            .children(self.browse_projects_panel(projects, cx))
            .children(self.browse_media_card(cx))
            .children(self.browse_user_picker(false))
            .child(self.browse_user_pull_catcher(cx))
            .into_any_element()
    }

    /// The heading over the pinned tabs, or over the recent ones, which
    /// stands for the line between the two: a recent tab dropped on it is
    /// pinned and any other goes to the recents, a folder goes to the pinned
    /// ones' end. With `recents` (whether there is anything to clear) a click
    /// folds the tabs, and Clear and New Tab sit at its end.
    fn browse_section_heading(
        &self,
        label: &'static str,
        recents: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let over_pinned = recents.is_none();
        let folded = !over_pinned && self.browse_recents_folded();
        div()
            .id(SharedString::from(format!("browse-heading-{label}")))
            .debug_selector(move || format!("browse-heading-{}", label.to_lowercase()))
            .flex_shrink_0()
            .h(px(28.))
            .mt(px(4.))
            .pl(px(10.))
            .pr(px(4.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(quiet())
            .child(label)
            .when(!over_pinned, |d| {
                d.role(Role::Button)
                    .aria_label(label)
                    .aria_expanded(!folded)
                    .cursor_pointer()
                    .hover(|s| s.text_color(content(1.)))
                    .child(
                        icon(
                            if folded {
                                "chevron-right"
                            } else {
                                "chevron-down"
                            },
                            12.,
                        )
                        .ml(px(5.))
                        .text_color(quiet()),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.browse_toggle_recents(cx)))
            })
            .child(div().flex_1())
            .when(recents == Some(true), |d| {
                d.child(
                    div()
                        .id("browse-clear-tabs")
                        .debug_selector(|| "browse-clear-tabs".into())
                        .role(Role::Button)
                        .aria_label("Clear: close the recent tabs")
                        .cursor_pointer()
                        .px(px(6.))
                        .h(px(24.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .text_color(faint())
                        .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                        .child("Clear")
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.browse_clear(window, cx)
                        })),
                )
            })
            .when(!over_pinned, |d| {
                d.child(
                    div()
                        .id("browse-new-tab")
                        .debug_selector(|| "browse-new-tab".into())
                        .role(Role::Button)
                        .aria_label("New Tab")
                        .cursor_pointer()
                        .size(px(24.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(content(0.08)))
                        .child(icon("plus", 14.).text_color(quiet()))
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.browse_open_command_bar(
                                super::command_bar::BarTarget::NewTab,
                                window,
                                cx,
                            );
                        })),
                )
            })
            .drag_over::<DraggedBrowseTab>(|style, _, _, _| style.bg(content(0.06)))
            .drag_over::<DraggedBrowseFolder>(|style, _, _, _| style.bg(content(0.06)))
            .on_drop(cx.listener(|this, dragged: &DraggedBrowseFolder, _, cx| {
                cx.stop_propagation();
                this.browse_move_folder(dragged.id, PinSpot::End, cx)
            }))
            .on_drop(cx.listener(move |this, dragged: &DraggedBrowseTab, _, cx| {
                cx.stop_propagation();
                let section = match this.workspace.browse.section(dragged.pane) {
                    _ if over_pinned => BrowseSection::Pinned,
                    Some(BrowseSection::Today) => BrowseSection::Pinned,
                    _ => BrowseSection::Today,
                };
                this.browse_place(dragged.pane, section, None, cx)
            }))
            .into_any_element()
    }

    /// The projects' pages, held at the sidebar's foot and scrolling on their
    /// own; nothing while no project has a page.
    fn browse_projects_panel(
        &self,
        projects: Vec<BrowseProject>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if projects.is_empty() {
            return None;
        }
        let paths: Vec<String> = projects.iter().map(|p| p.path.clone()).collect();
        let all_folded = paths.iter().all(|path| self.browse_folded(path));
        let tool = |id: &'static str, label: &'static str, path: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .aria_label(label)
                .cursor_pointer()
                .size(px(24.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(content(0.1)))
                .child(icon(path, 14.).text_color(quiet()))
        };
        let groups = (projects.into_iter())
            .map(|project| self.browse_project_group(project, cx))
            .collect::<Vec<_>>();
        Some(
            div()
                .id("browse-projects")
                .debug_selector(|| "browse-projects".into())
                .role(Role::Group)
                .aria_label("Projects")
                .flex_shrink_0()
                .max_h(gpui::relative(PROJECTS_SHARE))
                .min_h_0()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(content(0.09))
                .child(
                    div()
                        .flex_shrink_0()
                        .h(px(34.))
                        .pl(px(10.))
                        .pr(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(quiet())
                        .child(div().flex_1().child("Projects"))
                        .child(
                            tool(
                                "browse-projects-new",
                                "New page in the current project",
                                "plus",
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    let project = this.workspace.project.clone();
                                    this.new_browser_in_project(&project, window, cx);
                                },
                            )),
                        )
                        .child(
                            tool(
                                "browse-projects-fold",
                                if all_folded {
                                    "Unfold all projects"
                                } else {
                                    "Fold all projects"
                                },
                                if all_folded {
                                    "unfold-vertical"
                                } else {
                                    "fold-vertical"
                                },
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    for path in &paths {
                                        if this.browse_folded(path) == all_folded {
                                            this.browse_toggle_fold(path, cx);
                                        }
                                    }
                                },
                            )),
                        ),
                )
                .child(
                    div()
                        .id("browse-projects-scroll")
                        .min_h_0()
                        .overflow_y_scroll()
                        .pb_2()
                        .flex()
                        .flex_col()
                        .gap(px(ROW_GAP))
                        .children(groups),
                )
                .into_any_element(),
        )
    }

    /// One project: its heading, its pages, and the ones agents opened under
    /// a row of their own. The project of the page on screen sits on a card.
    fn browse_project_group(&self, project: BrowseProject, cx: &mut Context<Self>) -> AnyElement {
        let active = self.workspace.browse.active;
        let here = active.is_some_and(|pane| project.panes.contains(&pane));
        let heading = self.browse_project_heading(&project, cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        if !self.browse_folded(&project.path) {
            let (own, agents) = self.browse_agent_pages(&project);
            let open = self.browse_agents_open(&project.path);
            for pane in own {
                rows.extend(self.browse_project_row(pane, cx));
            }
            if !agents.is_empty() {
                rows.push(self.browse_agents_row(&project.path, agents.len(), open, cx));
                for pane in agents {
                    if open || active == Some(pane) {
                        rows.extend(self.browse_project_row(pane, cx));
                    }
                }
            }
        }
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .when(here, |d| {
                d.rounded(px(13.))
                    .bg(content(0.06))
                    .border_1()
                    .border_color(content(0.09))
                    .p(px(3.))
            })
            .child(heading)
            .children(rows)
            .into_any_element()
    }

    fn browse_project_row(&self, pane: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self.browse_row(self.browse_tab(pane, cx)?, 1, cx);
        Some(self.browse_row_in(IconTarget::Tab(pane), row))
    }

    fn browse_agents_row(
        &self,
        project: &str,
        count: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = socode_core::files::path_key(project);
        let hover = Self::browse_hover_fill();
        let project = project.to_owned();
        div()
            .id(SharedString::from(format!("browse-agents-{key}")))
            .debug_selector(|| "browse-agents".into())
            .role(Role::Button)
            .aria_label(format!("{count} pages opened by agents"))
            .aria_expanded(open)
            .cursor_pointer()
            .flex_shrink_0()
            .h(px(ROW_HEIGHT - 4.))
            .pl(px(26.))
            .pr(px(10.))
            .rounded(px(ROW_RADIUS))
            .flex()
            .items_center()
            .gap(px(10.))
            .text_size(px(12.5))
            .text_color(quiet())
            .hover(move |s| s.bg(hover).text_color(content(1.)))
            .child(
                div()
                    .size(px(ROW_ICON))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("bot", 14.).text_color(faint())),
            )
            .child(div().min_w_0().truncate().child("Opened by agents"))
            .child(
                icon(
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.,
                )
                .text_color(faint()),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(faint())
                    .child(count.to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.browse_toggle_agents(&project, cx)))
            .into_any_element()
    }

    /// The rail's header: the traffic lights' room, the sidebar toggle, the
    /// user who browses, whose menu it opens, and the search for a new tab.
    pub(super) fn browse_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let compact = self.browse_rail_compact();
        let browse = &self.workspace.browse;
        let user = browse.user(browse.active_user());
        let open = self.menu_open(&MenuTarget::BrowseUser);
        let on_right = self.sidebar_on_right();
        let row = || {
            div()
                .absolute()
                .top_0()
                .h(px(TITLE_BAR_HEIGHT))
                .flex()
                .items_center()
        };
        let lead = row()
            .left_0()
            .child(
                titlebar_drag_area()
                    .w(px(self.traffic_lights()))
                    .h_full()
                    .flex_shrink_0(),
            )
            .child(self.sidebar_toggle(cx));
        if compact {
            return lead.into_any_element();
        }
        // A sidebar on the right has the user and the search over it; the
        // traffic lights and the toggle stay in the window's left corner.
        let (lead, over_sidebar) = if on_right {
            (Some(lead), row().right_0())
        } else {
            (None, lead)
        };
        let over_sidebar = over_sidebar
            .w(px(self.browse_rail_width()))
            .pr(px(8.))
            .children(user.map(|user| {
                div()
                    .id("browse-user-name")
                    .debug_selector(|| "browse-user-name".into())
                    .role(Role::Button)
                    .aria_label(format!("Browser user {}", user.name))
                    .aria_expanded(open)
                    .relative()
                    .cursor_pointer()
                    .min_w_0()
                    .ml(px(4.))
                    .h(px(26.))
                    .px(px(7.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(content(1.))
                    .when(open, |d| d.bg(content(0.1)))
                    .hover(|s| s.bg(content(0.1)))
                    .child(self.browse_live.user_name_anchor.probe())
                    .child(div().min_w_0().truncate().child(user.name.clone()))
                    .child(icon("chevron-down", 12.).text_color(quiet()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.toggle_browse_user_menu(window, cx);
                    }))
            }))
            .child(titlebar_drag_area().flex_1().h_full())
            .child(
                div()
                    .id("browse-search")
                    .debug_selector(|| "browse-search".into())
                    .role(Role::Button)
                    .aria_label("Search or enter address")
                    .cursor_pointer()
                    .flex_shrink_0()
                    .size(px(26.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(content(0.1)))
                    .child(icon("search", 15.).text_color(quiet()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browse_open_command_bar(
                            super::command_bar::BarTarget::NewTab,
                            window,
                            cx,
                        );
                    })),
            );
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(TITLE_BAR_HEIGHT))
            .children(lead)
            .child(over_sidebar)
            .into_any_element()
    }

    /// The bar over the page: its history, its address, and at the far end
    /// its downloads, Layers, Split View, Site Controls and Ask, which opens
    /// the Copilot. It takes the page's colour; `loose` is a Split View's,
    /// over all its panes and on no colour of its own. The pinned extensions
    /// and the puzzle button lead the tools; pinned ones that do not fit wrap
    /// out of sight, and the puzzle's menu still has them. `room` is the
    /// width the bar has.
    pub(super) fn browse_page_bar(
        &self,
        pane: i64,
        page: &Entity<BrowserPage>,
        loose: bool,
        room: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (narrow, tight) = (room < BAR_NARROW, room < BAR_TIGHT);
        let (status, probe, downloads) = page.update(cx, |page, cx| {
            (
                page.address_status(cx),
                page.address_field_probe(),
                page.downloads_place(),
            )
        });
        let (back, forward, loading, controls, url, tone) = {
            let page = page.read(cx);
            (
                page.can_go_back(),
                page.can_go_forward(),
                page.loading(),
                page.site_controls_open(),
                page.url.clone(),
                page.tone.filter(|_| !loose),
            )
        };
        let ink = tone.map_or_else(|| content(1.), ink_on);
        let fill = tone.map(|tone| -> Hsla { rgb(tone).into() });
        let (pinned, puzzle) = page.update(cx, |page, cx| {
            (
                page.pinned_extensions(Some(ink)),
                page.extensions_button(Some(ink), cx),
            )
        });
        let layers = (self.workspace.browse.model.active_user_profile().boosts)
            .matching(&url)
            .count();
        let asking = self.workspace.browse.copilot.open;
        // No tooltips here: they would draw over the page, which then gives
        // way to its picture (docs/native/modes.md).
        let tool = |id: &'static str, label: SharedString, path: &'static str, enabled: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .aria_label(label)
                .relative()
                .flex_shrink_0()
                .size(px(BAR_BUTTON))
                .rounded(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .when(enabled, |d| {
                    d.cursor_pointer().hover(|s| s.bg(ink.opacity(0.12)))
                })
                .child(icon(path, 15.).text_color(ink.opacity(if enabled { 0.72 } else { 0.28 })))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let address: SharedString = if url.is_empty() {
            "Search or enter address".into()
        } else {
            host_of(&url).into()
        };
        let (of_reload, of_downloads, of_controls) = (page.clone(), page.clone(), page.clone());
        div()
            .id("browse-bar")
            .debug_selector(|| "browse-bar".into())
            .role(Role::Toolbar)
            .aria_label("Page")
            .flex_shrink_0()
            .w_full()
            .h(px(BAR))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(2.))
            // The card clips a square: its own corners, inside its line.
            .when(!loose, |d| d.rounded_t(px(11.)))
            .when_some(fill, |d, fill| d.bg(fill))
            .child(
                tool("browse-back", "Back".into(), "arrow-left-2", back)
                    .on_click(cx.listener(|this, _, _, cx| this.browse_history_step(true, cx))),
            )
            .children((!tight).then(|| {
                tool("browse-forward", "Forward".into(), "arrow-right-2", forward)
                    .on_click(cx.listener(|this, _, _, cx| this.browse_history_step(false, cx)))
            }))
            .children((!tight).then(|| {
                tool(
                    "browse-reload",
                    if loading { "Stop" } else { "Reload" }.into(),
                    if loading { "x" } else { "refresh-cw" },
                    true,
                )
                .on_click(move |_, _, cx| of_reload.update(cx, |page, _| page.reload_or_stop()))
            }))
            .child(
                div()
                    .id("browse-address")
                    .debug_selector(|| "browse-address".into())
                    .role(Role::Button)
                    .aria_label(format!("Address: {address}"))
                    .cursor_pointer()
                    .min_w(px(72.))
                    .h(px(BAR_BUTTON))
                    .ml(px(4.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .text_color(ink.opacity(0.68))
                    .hover(|s| s.bg(ink.opacity(0.09)).text_color(ink))
                    .child(div().min_w_0().truncate().child(address))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.browse_open_command_bar(
                            super::command_bar::BarTarget::Current(pane),
                            window,
                            cx,
                        );
                    })),
            )
            // An agent's presence and the page's warnings are drawn in the
            // theme's ink, so they keep the theme's ground under them.
            .children(status.map(|status| {
                div()
                    .debug_selector(|| "browse-bar-status".into())
                    .flex_shrink_0()
                    .rounded(px(8.))
                    .px(px(3.))
                    .when(tone.is_some(), |d| d.bg(crate::theme::background_base()))
                    .child(status)
            }))
            .child(titlebar_drag_area().flex_1().h_full())
            .children(downloads.map(|(probe, open)| {
                tool(
                    "browse-downloads",
                    "Downloads".into(),
                    "arrow-down-circle",
                    true,
                )
                .when(open, |d| d.bg(ink.opacity(0.12)))
                .child(probe)
                .on_click(move |_, _, cx| {
                    of_downloads.update(cx, |page, cx| page.toggle_downloads(cx))
                })
            }))
            .when(!tight && !pinned.is_empty(), |d| {
                d.child(
                    div()
                        .id("browse-pinned-extensions")
                        .debug_selector(|| "browse-pinned-extensions".into())
                        .role(Role::Group)
                        .aria_label("Pinned extensions")
                        .min_w_0()
                        .h(px(BAR_BUTTON))
                        .overflow_hidden()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .gap(px(2.))
                        .children(pinned),
                )
            })
            .children(puzzle)
            .children((!narrow).then(|| {
                tool(
                    "browse-layers-badge",
                    if layers > 0 {
                        format!("Layers: {layers} on").into()
                    } else {
                        "Layers".into()
                    },
                    "wand",
                    true,
                )
                .when(layers > 0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(5.))
                            .right(px(5.))
                            .size(px(6.))
                            .rounded_full()
                            .bg(crate::theme::accent_color()),
                    )
                })
                .on_click(cx.listener(|this, _, _, cx| this.browse_open_layers(cx)))
            }))
            .children((!narrow).then(|| {
                tool("browse-split", "Split View".into(), "panel-right", true).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.browse_open_command_bar(
                            super::command_bar::BarTarget::Split(pane),
                            window,
                            cx,
                        );
                    }),
                )
            }))
            .child(
                tool(
                    "browse-site-controls",
                    "Site Controls".into(),
                    "more-horizontal",
                    true,
                )
                .when(controls, |d| d.bg(ink.opacity(0.12)))
                .child(probe)
                .on_click(move |_, _, cx| {
                    of_controls.update(cx, |page, cx| page.toggle_site_controls(cx))
                }),
            )
            .children((!(tight && asking)).then(|| {
                div()
                    .id("browse-copilot-toggle")
                    .debug_selector(|| "browse-copilot-toggle".into())
                    .role(Role::Button)
                    .aria_label("Ask about this page")
                    .aria_expanded(asking)
                    .cursor_pointer()
                    .flex_shrink_0()
                    .h(px(BAR_BUTTON))
                    .ml(px(6.))
                    .map(|d| {
                        if narrow {
                            d.w(px(BAR_BUTTON)).justify_center()
                        } else {
                            d.pl(px(11.)).pr(px(14.))
                        }
                    })
                    .rounded(px(BAR_BUTTON / 2.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .map(|d| {
                        if asking {
                            d.bg(ink.opacity(0.16)).text_color(ink)
                        } else {
                            let on = fill.unwrap_or_else(crate::theme::background_base);
                            d.bg(ink).text_color(on).hover(|s| s.opacity(0.88))
                        }
                    })
                    .child(icon("sparkles", 14.).text_color(if asking {
                        ink
                    } else {
                        fill.unwrap_or_else(crate::theme::background_base)
                    }))
                    .when(!narrow, |d| d.child("Ask"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.toggle_browse_copilot(window, cx)),
                    )
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bars_ink_reads_on_the_pages_colour() {
        let dark = |tone| ink_on(tone).l < 0.5;
        for light in [0xffffff, 0xf4f1ea, 0xffd400] {
            assert!(dark(light), "{light:06x}");
        }
        for deep in [0x000000, 0x0d1117, 0x1f4fd8] {
            assert!(!dark(deep), "{deep:06x}");
        }
    }
}
