//! Table definitions: Cmd-click (or Go to Definition) on a table's name in a
//! console opens its `CREATE` script (for MongoDB the calls that make it), with the indexes, constraints and
//! triggers, in a read-only tab beside the consoles.

use super::*;
use crate::code_editor::{LinkProvider, LinkTarget, Position, Providers};
use gpui::{App, WeakEntity};

/// A definition's tab.
pub(super) struct Definition {
    source: String,
    pub(super) schema: String,
    pub(super) table: String,
    kind: TableKind,
    pub(super) editor: Entity<Input>,
    pub(super) loading: bool,
    task: Option<Task<()>>,
}

impl Definition {
    pub(super) fn belongs_to(&self, source: &str) -> bool {
        self.source == source
    }

    pub(super) fn title(&self) -> String {
        format!("{}.{}", self.schema, self.table)
    }
}

/// Finds the table under the pointer in the text of one source's editors.
struct TableLinks {
    view: WeakEntity<DatabaseView>,
    source: String,
}

impl TableLinks {
    fn table(&self, at: &Position, cx: &App) -> Option<(String, String, TableKind)> {
        let view = self.view.upgrade()?;
        let view = view.read(cx);
        let path = (view.source(&self.source)).and_then(|s| s.search_path.clone());
        let catalog = view.catalogs.get(&self.source)?.read().ok()?;
        if view.kind_of(&self.source) == DbKind::MongoDb {
            let source = view.source(&self.source)?;
            let database = socode_core::db::mongo::default_database(source);
            return mongo::collection_at(&catalog, &database, &at.text, at.offset);
        }
        sql::table_at(&catalog, path.as_deref(), &at.text, at.offset)
    }
}

impl LinkProvider for TableLinks {
    fn navigable(&self, at: Position, cx: &mut App) -> Task<bool> {
        Task::ready(self.table(&at, cx).is_some())
    }

    /// Opens the tab itself: a definition is not a place in a file.
    fn targets(&self, at: Position, cx: &mut App) -> Task<Vec<LinkTarget>> {
        if let Some((schema, table, kind)) = self.table(&at, cx) {
            let _ = self.view.update(cx, |view, cx| {
                view.open_definition(&self.source, &schema, &table, kind, cx)
            });
        }
        Task::ready(Vec::new())
    }
}

impl DatabaseView {
    /// What makes table names in `source`'s editors links.
    pub(super) fn table_links(source: &str, cx: &Context<Self>) -> Providers {
        Providers {
            links: Some(Rc::new(TableLinks {
                view: cx.weak_entity(),
                source: source.to_owned(),
            })),
            ..Providers::default()
        }
    }

    /// The definition shown in place of the selected source's console.
    pub(super) fn shown_definition(&self) -> Option<usize> {
        let (source, schema, table) = self.definition.as_ref()?;
        if self.selected.as_ref() != Some(source) {
            return None;
        }
        self.definition_index(source, schema, table)
    }

    fn definition_index(&self, source: &str, schema: &str, table: &str) -> Option<usize> {
        (self.definitions.iter())
            .position(|d| d.source == source && d.schema == schema && d.table == table)
    }

    /// Shows the table's definition, read anew: in the tab it has, or in a
    /// new one.
    pub(super) fn open_definition(
        &mut self,
        source: &str,
        schema: &str,
        table: &str,
        kind: TableKind,
        cx: &mut Context<Self>,
    ) {
        self.commit_cell_edit(cx);
        self.close_preview(true, cx);
        let at = match self.definition_index(source, schema, table) {
            Some(at) => at,
            None => {
                let extension = self.kind_of(source).console_extension();
                let editor = cx.new(Input::editor);
                let links = Self::table_links(source, cx);
                editor.update(cx, |input, cx| {
                    input.set_editor_path(format!("definition.{extension}"));
                    input.set_editor_providers(links, cx);
                    input.set_read_only(true);
                });
                self.definitions.push(Definition {
                    source: source.to_owned(),
                    schema: schema.to_owned(),
                    table: table.to_owned(),
                    kind,
                    editor,
                    loading: false,
                    task: None,
                });
                self.definitions.len() - 1
            }
        };
        self.show_definition(at, cx);
        self.load_definition(at, cx);
    }

    pub(super) fn show_definition(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(shown) = self.definitions.get(at) else {
            return;
        };
        self.definition = Some((
            shown.source.clone(),
            shown.schema.clone(),
            shown.table.clone(),
        ));
        self.find = None;
        self.focus_definition = true;
        cx.notify();
    }

    fn set_definition_text(&mut self, at: usize, text: String, cx: &mut Context<Self>) {
        let kind = self.kind_of(&self.definitions[at].source);
        self.definitions[at].editor.update(cx, |input, cx| {
            let colours = Self::colours(kind, &text);
            input.set_text(text, cx);
            input.set_editor_analysis(colours, cx);
        });
    }

    pub(super) fn load_definition(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(shown) = self.definitions.get(at) else {
            return;
        };
        let (source, schema, table) = (
            shown.source.clone(),
            shown.schema.clone(),
            shown.table.clone(),
        );
        let (kind, empty) = (shown.kind, shown.editor.read(cx).content.is_empty());
        // The tree's own connection, else one a console has open.
        let conn = (self.nodes.get(&source).and_then(|node| node.conn.clone()))
            .into_iter()
            .chain(
                (self.consoles.iter())
                    .filter(|c| c.source == source && !c.running)
                    .filter_map(|c| c.conn.clone()),
            )
            .find(|conn| !conn.is_closed());
        let comment = self.kind_of(&source).line_comment();
        let Some(conn) = conn else {
            if empty {
                let text = format!("{comment} Connect to read the definition");
                self.set_definition_text(at, text, cx);
            }
            self.notice = Some("Connect first".into());
            cx.notify();
            return;
        };
        let work = {
            let (schema, table) = (schema.clone(), table.clone());
            async move { conn.ddl(&schema, &table, kind).await }
        };
        let task = self.spawn_db(cx, work, move |this, out, cx| {
            // Its tab may be closed, or moved, by now.
            let Some(at) = this.definition_index(&source, &schema, &table) else {
                return;
            };
            this.definitions[at].loading = false;
            this.definitions[at].task = None;
            let text = match out {
                Some(Ok(text)) => text,
                Some(Err(error)) => {
                    let lines = error.message.replace('\n', &format!("\n{comment} "));
                    format!("{comment} {lines}")
                }
                None => format!("{comment} The request stopped"),
            };
            this.set_definition_text(at, text, cx);
            cx.notify();
        });
        self.definitions[at].loading = true;
        self.definitions[at].task = Some(task);
        cx.notify();
    }

    /// Back to the console; the definition keeps its tab.
    pub(super) fn leave_definition(&mut self) {
        self.definition = None;
    }

    pub(super) fn close_definition(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.shown_definition() == Some(at) {
            self.leave_definition();
            self.focus_console = true;
        }
        if at < self.definitions.len() {
            self.definitions.remove(at);
        }
        cx.notify();
    }

    /// Moves the focus where the last change of tabs wants it.
    pub(super) fn focus_definitions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let definition = std::mem::take(&mut self.focus_definition);
        let console = std::mem::take(&mut self.focus_console);
        let editor = if definition {
            (self.shown_definition()).map(|at| self.definitions[at].editor.clone())
        } else if console {
            self.active_console().map(|c| c.editor.clone())
        } else {
            None
        };
        if let Some(editor) = editor {
            window.focus(&editor.focus_handle(cx), cx);
        }
    }

    pub(super) fn definition_tabs(&self, source: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let shown = self.shown_definition();
        (self.definitions.iter().enumerate())
            .filter(|(_, d)| d.source == source)
            .map(|(at, definition)| {
                let on = shown == Some(at);
                let title = definition.table.clone();
                div()
                    .id(("database-definition-tab", at))
                    .debug_selector(move || format!("database-definition-tab-{at}"))
                    .role(Role::Tab)
                    .aria_label(format!("Definition of {}", definition.title()))
                    .aria_selected(on)
                    .tooltip(tip(format!("Definition of {}", definition.title())))
                    .h(px(26.))
                    .pl(px(8.))
                    .pr(px(4.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(content(if on { 1. } else { 0.55 }))
                    .when(on, |d| d.bg(content(0.1)))
                    .hover(|s| s.bg(content(0.07)))
                    .child(icon("db-table", 12.).text_color(content(0.5)))
                    .child(title)
                    .child(
                        div()
                            .id(("database-definition-close", at))
                            .debug_selector(move || format!("database-definition-close-{at}"))
                            .role(Role::Button)
                            .aria_label("Close definition")
                            .tooltip(tip("Close definition (⌘W)"))
                            .size(px(18.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(content(0.4))
                            .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
                            .child(icon("close", 10.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_definition(at, cx);
                                cx.stop_propagation();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.show_definition(at, cx)))
                    .into_any_element()
            })
            .collect()
    }

    /// The shown definition: its name, Refresh and Copy, and the script.
    pub(super) fn definition_panel(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let definition = &self.definitions[at];
        let editor = definition.editor.clone();
        let copied = editor.clone();
        div()
            .debug_selector(|| "database-definition".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(36.))
                    .flex_shrink_0()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(content(0.7))
                    .child(definition.title())
                    .when(definition.loading, |d| {
                        d.child(crate::right_panel::spinner(
                            "database-definition-loading",
                            "loader",
                            14.,
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        icon_button(
                            "database-definition-refresh",
                            "Read the definition again",
                            "refresh-cw",
                        )
                        .size(px(26.))
                        .on_click(cx.listener(move |this, _, _, cx| this.load_definition(at, cx))),
                    )
                    .child(
                        icon_button("database-definition-copy", "Copy definition", "copy")
                            .size(px(26.))
                            .on_click(move |_, _, cx| {
                                let text = copied.read(cx).content.to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }),
                    ),
            )
            .child(div().flex_1().min_h_0().overflow_hidden().child(editor))
            .into_any_element()
    }
}
