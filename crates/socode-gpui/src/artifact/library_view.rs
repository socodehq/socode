//! The library's tab: everything the project's chats published and its Monos
//! wrote, newest first.
use super::{
    HasMenu, Note, OpenMenu,
    library::{Entry, Library, library},
    menu_button, open_source, share,
};
use crate::{
    input::{self, Input},
    popover::{Anchor, AnchorSlot, MenuAction},
    right_panel::stroke,
    shell::{OpenArtifact, OpenChat, Shell},
    theme::{content, icon, icon_button},
};
use gpui::{
    AnyElement, Bounds, Context, Entity, FocusHandle, Focusable, MouseButton, MouseDownEvent,
    PromptLevel, Role, SharedString, Subscription, UniformListScrollHandle, Window, div,
    prelude::*, px, size, uniform_list,
};
use socode_core::files::{leaf_name, path_key};
use std::rc::Rc;

const ROW: f32 = 48.;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Filter {
    Chat,
    Project,
    All,
}
impl Filter {
    const EACH: [(Self, &'static str, &'static str); 3] = [
        (Self::Chat, "filter-chat", "This Chat"),
        (Self::Project, "filter-project", "This Project"),
        (Self::All, "filter-all", "All Projects"),
    ];
    fn label(self) -> &'static str {
        Self::EACH.iter().find(|each| each.0 == self).unwrap().2
    }
}

pub(crate) struct LibraryView {
    /// Empty outside a project.
    project: String,
    /// The chat in front when the library was opened.
    chat: Option<i64>,
    filter: Filter,
    search: Entity<Input>,
    library: Entity<Library>,
    menu: Option<OpenMenu>,
    filter_at: AnchorSlot,
    note: Note,
    scroll: UniformListScrollHandle,
    _changes: [Subscription; 2],
}
impl HasMenu for LibraryView {
    fn menu(&mut self) -> &mut Option<OpenMenu> {
        &mut self.menu
    }
}
impl Focusable for LibraryView {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

pub(crate) fn in_project(entry: &Entry, project: &str) -> bool {
    (entry.projects.iter()).any(|other| path_key(other) == path_key(project))
}

impl LibraryView {
    pub(crate) fn new(project: String, chat: Option<i64>, cx: &mut Context<Self>) -> Self {
        let search =
            cx.new(|cx| Input::field("Search Artifacts", "Search artifacts", content(0.4), cx));
        let library = library(cx);
        Self {
            filter: if project.is_empty() {
                Filter::All
            } else {
                Filter::Project
            },
            project,
            chat,
            _changes: [
                cx.subscribe(&search, |_, _, _: &input::Changed, cx| cx.notify()),
                cx.observe(&library, |_, _, cx| cx.notify()),
            ],
            search,
            library,
            menu: None,
            filter_at: AnchorSlot::default(),
            note: Note::default(),
            scroll: UniformListScrollHandle::new(),
        }
    }

    /// Opened again, perhaps beside another chat.
    pub(crate) fn beside(&mut self, chat: Option<i64>, cx: &mut Context<Self>) {
        self.chat = chat;
        if chat.is_none() && self.filter == Filter::Chat {
            self.filter = Filter::Project;
        }
        cx.notify();
    }

    fn of_chat(&self, entry: &Entry) -> bool {
        self.chat.is_some() && entry.kept.map(|(_, chat)| chat) == self.chat
    }

    /// What the filter and the search leave, this chat's first.
    fn entries(&self, cx: &gpui::App) -> Vec<Entry> {
        let query = self.search.read(cx).content.trim().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&query);
        let mut entries = self.library.read(cx).entries(cx);
        entries.retain(|entry| {
            (match self.filter {
                Filter::Chat => self.of_chat(entry),
                Filter::Project => in_project(entry, &self.project),
                Filter::All => true,
            }) && (has(&entry.title)
                || entry.description.as_deref().is_some_and(has)
                || entry.mono.as_deref().is_some_and(has)
                || (entry.projects.iter()).any(|project| has(&leaf_name(project))))
        });
        entries.sort_by_key(|entry| !self.of_chat(entry));
        entries
    }

    fn say(&mut self, text: String, cx: &mut Context<Self>) {
        self.note = Note::new(text, |this: &mut Self| &mut this.note, cx);
        cx.notify();
    }

    fn show_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            return cx.notify();
        }
        let items = (Filter::EACH.iter())
            .filter(|(filter, ..)| match filter {
                Filter::Chat => self.chat.is_some(),
                Filter::Project => !self.project.is_empty(),
                Filter::All => true,
            })
            .map(|(filter, id, label)| MenuAction::new(*id, *label).checked(*filter == self.filter))
            .collect();
        let picked = |this: &mut Self, id: &str, _: &mut Window, _: &mut Context<Self>| {
            if let Some((filter, ..)) = Filter::EACH.iter().find(|each| each.1 == id) {
                this.filter = *filter;
            }
        };
        let anchor = Anchor::Slot(self.filter_at.clone());
        self.menu = Some(OpenMenu::new("Show", items, anchor, picked, window, cx));
        cx.notify();
    }

    fn show_row_menu(
        &mut self,
        entry: Entry,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = (self.library.read(cx)).source(&entry.url, None, &entry.path, cx);
        let files = match &source {
            super::Source::Files(files) => files.clone(),
            _ => Vec::new(),
        };
        let link = share::items(&entry.url, false);
        let chat = entry.kept.map(|(_, chat)| chat);
        let mut items = vec![MenuAction::new("open", "Open").icon(super::ICON)];
        if files.iter().any(|file| file.is_file()) {
            items.push(MenuAction::new("open-source", "Open Source").icon("code"));
        }
        if chat.is_some_and(|chat| chat_title(chat, window, cx).is_some()) {
            items.push(MenuAction::new("go-to-chat", "Go to Chat").icon("chat"));
        }
        if !link.is_empty() {
            items.push(MenuAction::new("share-copy-link", "Copy Link").icon("copy"));
            items.push(MenuAction::new("share-open", "Open on claude.ai").icon("external-link"));
        }
        items.push(
            MenuAction::new("share", "Share")
                .icon("share")
                .submenu(share::items(&entry.url, entry.saved)),
        );
        if entry.kept.is_some() {
            items.push(
                MenuAction::new("remove", "Remove from Library")
                    .icon("trash")
                    .danger(),
            );
        }
        let picked = move |this: &mut Self,
                           id: &str,
                           window: &mut Window,
                           cx: &mut Context<Self>| match (id, entry.kept) {
            ("open", _) => window.dispatch_action(Box::new(OpenArtifact(entry.url.clone())), cx),
            ("open-source", _) => open_source(&files, window, cx),
            ("go-to-chat", Some((_, chat))) => window.dispatch_action(Box::new(OpenChat(chat)), cx),
            ("remove", Some((kept, _))) => this.remove(kept, &entry.title, window, cx),
            _ => {
                let shared = share::Shared {
                    url: entry.url.clone(),
                    title: entry.title.clone(),
                    private: entry.private,
                    source: source.clone(),
                };
                let at = Bounds::new(at, size(px(1.), px(1.)));
                share::run(id, shared, at, Self::say, window, cx);
            }
        };
        let anchor = Anchor::Point(at);
        self.menu = Some(OpenMenu::new("Artifact", items, anchor, picked, window, cx));
        cx.notify();
    }

    fn remove(&mut self, id: i64, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Remove \u{201c}{title}\u{201d} from the library?"),
            Some(
                "This deletes SOCode\u{2019}s own copy. The artifact on claude.ai is not changed.",
            ),
            &["Remove", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(0) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    (this.library).update(cx, |library, cx| library.remove(id, cx))
                });
            }
        })
        .detach();
    }

    fn row(&self, ix: usize, entry: &Entry, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let chat = (entry.kept).and_then(|(_, chat)| chat_title(chat, window, cx));
        let project = entry.projects.first().map(|project| leaf_name(project));
        let place = match &entry.mono {
            Some(mono) => Some(mono.clone()),
            None if self.of_chat(entry) => Some("This chat".into()),
            None if self.filter == Filter::All => project,
            None => chat.or(project),
        };
        let versions = (entry.versions > 1).then(|| format!("{} versions", entry.versions));
        let missing = (!entry.saved).then(|| "Not saved here".to_owned());
        let time = crate::notes::relative_time(entry.at as i64);
        let detail = [place, Some(time), versions, missing];
        let detail: Vec<_> = detail.into_iter().flatten().collect();
        let url = entry.url.clone();
        let more = entry.clone();
        let context = entry.clone();
        let row = div()
            .id(("library-row", ix))
            .debug_selector(move || format!("library-row-{ix}"))
            .group("library-row")
            .role(Role::Button)
            .aria_label(format!("Open {}", entry.title))
            .h(px(ROW))
            .px_2()
            .flex()
            .items_center()
            .gap_3()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(content(0.06)))
            .child(
                icon(entry.icon(), 16.)
                    .flex_shrink_0()
                    .text_color(content(0.6)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(content(0.9))
                            .child(entry.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(content(0.5))
                            .child(detail.join(" \u{b7} ")),
                    ),
            )
            .child(
                div()
                    .invisible()
                    .group_hover("library-row", |s| s.visible())
                    .child(
                        icon_button("library-row-menu", "More", "more-horizontal")
                            .debug_selector(move || format!("library-row-menu-{ix}"))
                            .on_click(cx.listener(
                                move |this, event: &gpui::ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.show_row_menu(more.clone(), event.position(), window, cx);
                                },
                            )),
                    ),
            )
            .on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(OpenArtifact(url.clone())), cx)
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    // Else the pane takes the keyboard from the menu.
                    cx.stop_propagation();
                    this.show_row_menu(context.clone(), event.position, window, cx);
                }),
            );
        div().w_full().px_1().child(row).into_any_element()
    }
}

/// The chat's title, if there still is such a chat.
fn chat_title(chat: i64, window: &Window, cx: &gpui::App) -> Option<String> {
    window.root::<Shell>().flatten()?.read(cx).chat_title(chat)
}

impl Render for LibraryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = Rc::new(self.entries(cx));
        let searched = self.search.read(cx).content.trim().to_owned();
        let empty: Option<SharedString> = entries.is_empty().then(|| {
            if !searched.is_empty() {
                format!("No artifact matches \u{201c}{searched}\u{201d}.").into()
            } else if self.filter == Filter::Chat {
                "What this chat publishes as an artifact appears here.".into()
            } else {
                "Artifacts your chats publish and documents your Monos write appear here.".into()
            }
        });
        let count = entries.len();
        div()
            .id("library")
            .debug_selector(|| "library".into())
            .role(Role::Region)
            .aria_label("Artifacts")
            .size_full()
            .flex()
            .flex_col()
            // Before the field, which keeps the key to itself.
            .capture_action(cx.listener(|this, _: &input::Submit, window, cx| {
                if let Some(first) = this.entries(cx).first() {
                    let open = OpenArtifact(first.url.clone());
                    window.dispatch_action(Box::new(open), cx);
                }
            }))
            .child(
                div()
                    .h(px(36.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_2()
                    .border_b_1()
                    .border_color(stroke())
                    .child(icon("search", 14.).flex_shrink_0().text_color(content(0.5)))
                    .child(div().flex_1().min_w_0().child(self.search.clone()))
                    .child(
                        menu_button("library-filter", self.filter.label().into())
                            .child(self.filter_at.probe())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_filter(window, cx)),
                            ),
                    ),
            )
            .children(self.note.bar())
            .children(empty.map(|text| {
                div()
                    .debug_selector(|| "library-empty".into())
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .text_center()
                    .text_size(px(13.))
                    .text_color(content(0.5))
                    .child(text)
            }))
            .when(count > 0, |d| {
                let rows = cx.processor(
                    move |this: &mut Self, range: std::ops::Range<usize>, window, cx| {
                        range
                            .map(|ix| this.row(ix, &entries[ix], window, cx))
                            .collect::<Vec<_>>()
                    },
                );
                d.child(
                    uniform_list("library-rows", count, rows)
                        .track_scroll(&self.scroll)
                        .flex_1()
                        .min_h_0()
                        .py_1(),
                )
            })
            .children(self.menu.as_ref().map(|menu| menu.popover(cx)))
    }
}
