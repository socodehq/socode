//! What active plugins add to the file editor: editor providers
//! (`contributes.editorProviders`, contribution-points.md §16) answered by
//! the plugin's worker, and language servers (`contributes.languageServers`,
//! §17) handed to the language server registry.
//!
//! Providers wrap whatever the editor already has in a slot (the language
//! servers', the debugger's hover), so a plugin adds to it: completion items
//! after the built-in ones, hover text below theirs, links and code actions
//! after theirs, and signature help or rename only where nothing built in
//! answers. `gutter` and `header` are about a whole file: they are asked
//! when it opens and when it is saved, and shown as notes after line ends
//! and as a header button. A request goes to the worker as
//! `provider.request { kind, params }` off the main thread, with a deadline;
//! a worker is never started by typing (only when a matching file opens, or
//! in the background when an idle one was stopped), and whatever a plugin
//! answers is checked and clipped before the editor sees it.
use crate::code_editor::{
    self, CodeActionItem, CodeActionProvider, CompletionItem, CompletionProvider,
    CompletionRequest, Completions, DocumentEvent, DocumentInfo, FileEdit, HeaderAction,
    HeaderProvider, Hover, HoverProvider, HubEvent, InlineNote, LinkProvider, LinkTarget, Location,
    NoteTone, Position, Providers, RenameProvider, RenameRange, Signature, SignatureProvider,
    TargetPosition, TextEdit,
    refactor::{ActionChange, FileChange},
};
use gpui::{App, Global, SharedString, Task};
use serde_json::{Value, json};
use socode_core::code::lsp::registry::{PluginServer, set_plugin_servers};
use socode_core::plugins::socode_plugins::capabilities::Kind;
use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

/// Documents bigger than this are not sent to plugins.
const MAX_TEXT: usize = 1024 * 1024;
/// Items, links, marks, actions and edits taken from one answer.
const MAX_ITEMS: usize = 200;
/// Characters of a label, title, detail or note.
const MAX_LABEL: usize = 200;
/// Characters of an inserted text.
const MAX_INSERT: usize = 10_000;
/// Characters of Markdown (hover, documentation).
const MAX_MARKDOWN: usize = 20_000;
/// Requests one plugin may have waiting at once; more are not sent.
const MAX_IN_FLIGHT: usize = 4;
/// How long typing-paced questions wait: completion, hover, signature.
const QUICK: Duration = Duration::from_millis(1500);
/// How long the others wait.
const SLOW: Duration = Duration::from_secs(3);

/// One plugin's provider of one kind.
#[derive(Clone, Debug, PartialEq)]
struct Source {
    key: String,
    /// The plugin's name, shown beside what it adds.
    name: String,
    kind: String,
    /// File extensions with the dot, or `*`.
    languages: Vec<String>,
}

/// What a plugin shows in a file's header.
#[derive(Clone, Debug, PartialEq)]
struct HeaderNote {
    key: String,
    name: String,
    text: String,
    tone: Option<String>,
}

#[derive(Default)]
struct PluginProviders {
    registered: bool,
    sources: Vec<Source>,
    servers: Vec<PluginServer>,
    headers: HashMap<PathBuf, Vec<HeaderNote>>,
    /// Files a plugin put line notes on, to clear them.
    noted: HashSet<(PathBuf, String)>,
    in_flight: HashMap<String, Arc<AtomicUsize>>,
}
impl Global for PluginProviders {}

/// Follows the active plugins: their providers and language servers. Called
/// whenever the plugin list is applied.
pub(crate) fn reconcile(data_dir: &Path, cx: &mut App) {
    let Some(plugins) = cx.try_global::<crate::plugins::Plugins>() else {
        return;
    };
    let mut sources = Vec::new();
    let mut servers = Vec::new();
    for plugin in plugins.list.iter().filter(|p| p.active()) {
        let Some(manifest) = plugin.manifest() else {
            continue;
        };
        if manifest.has(Kind::EditorRead) {
            for entry in &manifest.contributes.editor_providers {
                sources.push(Source {
                    key: plugin.key().to_owned(),
                    name: manifest.name.clone(),
                    kind: entry.kind.clone(),
                    languages: entry.languages.clone(),
                });
            }
        }
        let root = &plugin.discovered.root;
        let data = socode_core::plugins::plugin_data_dir(data_dir, plugin.key());
        for entry in &manifest.contributes.language_servers {
            servers.push(PluginServer {
                plugin: plugin.key().to_owned(),
                id: entry.id.clone(),
                extensions: entry.extensions.clone(),
                command: server_command(&entry.command, root, &data),
                args: (entry.args.iter())
                    .map(|arg| substitute(arg, root, &data))
                    .collect(),
            });
        }
    }
    set_plugin_servers(&servers);

    let state = cx.default_global::<PluginProviders>();
    let changed = state.sources != sources || state.servers != servers;
    let gone: Vec<String> = (state.sources.iter())
        .filter(|old| !sources.iter().any(|new| new.key == old.key))
        .map(|old| old.key.clone())
        .collect();
    state.sources = sources;
    state.servers = servers;
    let first = !state.registered;
    state.registered = true;
    for key in gone {
        forget_plugin(&key, cx);
    }
    if first {
        register(cx);
    } else if changed {
        // Editors install their providers again, the language servers'
        // included (a plugin's server may serve files nothing served).
        code_editor::hub(cx).update(cx, |_, cx| cx.emit(HubEvent::Providers));
    }
    if first || changed {
        let hub = code_editor::hub(cx);
        let open: Vec<PathBuf> = (hub.read(cx).open_documents())
            .map(|open| open.doc.path.clone())
            .collect();
        for path in open {
            refresh_document(&path, cx);
        }
    }
}

/// `${pluginRoot}`, `${pluginData}` and `${target}` in a command or
/// argument, as for MCP servers.
fn substitute(text: &str, root: &Path, data: &Path) -> String {
    text.replace("${pluginRoot}", &root.to_string_lossy())
        .replace("${pluginData}", &data.to_string_lossy())
        .replace(
            "${target}",
            socode_core::plugins::socode_plugins::manifest::current_target(),
        )
}

/// A server's program: a path (absolute, or relative to the plugin's
/// folder when it has a slash) or a program name looked for on the PATH.
fn server_command(command: &str, root: &Path, data: &Path) -> String {
    let command = substitute(command, root, data);
    let path = Path::new(&command);
    if path.is_absolute() || !command.contains('/') {
        return command;
    }
    root.join(command.trim_start_matches("./"))
        .to_string_lossy()
        .into_owned()
}

fn register(cx: &mut App) {
    let header: Rc<dyn HeaderProvider> = Rc::new(PluginHeader);
    code_editor::register(cx, move |doc, providers, cx| {
        contribute(doc, providers, &header, cx)
    });
    let hub = code_editor::hub(cx);
    cx.subscribe(&hub, |_, event: &DocumentEvent, cx| match event {
        DocumentEvent::Opened { doc, .. } => {
            // A matching file starts the plugin's worker, so the first
            // keystroke finds it running.
            let keys: Vec<String> = sources_for(&doc.path, None, cx)
                .into_iter()
                .map(|source| source.key)
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            for key in keys {
                crate::plugin_workers::ensure(key, cx, |_, _| {});
            }
            refresh_document(&doc.path, cx);
        }
        DocumentEvent::Saved { doc, .. } => refresh_document(&doc.path, cx),
        DocumentEvent::Closed { doc } => forget_document(&doc.path, cx),
        DocumentEvent::Changed { .. } => {}
    })
    .detach();
}

/// The providers for `path` in its project, of `kind` or of every kind.
fn sources_for(path: &Path, kind: Option<&str>, cx: &App) -> Vec<Source> {
    let Some(state) = cx.try_global::<PluginProviders>() else {
        return Vec::new();
    };
    let off = socode_core::plugin_scope::off_at(&path.to_string_lossy());
    (state.sources.iter())
        .filter(|source| !off.contains(&source.key))
        .filter(|source| kind.is_none_or(|kind| source.kind == kind))
        .filter(|source| matches(&source.languages, path))
        .cloned()
        .collect()
}

/// Whether a file is one of `languages`: extensions with the dot, or `*`.
fn matches(languages: &[String], path: &Path) -> bool {
    let name = (path.file_name())
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    languages.iter().any(|language| {
        language == "*" || (language.starts_with('.') && name.ends_with(&language.to_lowercase()))
    })
}

fn contribute(
    doc: &DocumentInfo,
    providers: &mut Providers,
    header: &Rc<dyn HeaderProvider>,
    cx: &mut App,
) {
    let all = sources_for(&doc.path, None, cx);
    if all.is_empty() {
        return;
    }
    let of = |kind: &str| -> Rc<[Source]> {
        (all.iter())
            .filter(|source| source.kind == kind)
            .cloned()
            .collect::<Vec<_>>()
            .into()
    };
    let completion = of("completion");
    if !completion.is_empty() {
        providers.completion = Some(Rc::new(PluginCompletion {
            inner: providers.completion.take(),
            sources: completion,
        }));
    }
    let hover = of("hover");
    if !hover.is_empty() {
        providers.hover = Some(Rc::new(PluginHover {
            inner: providers.hover.take(),
            sources: hover,
        }));
    }
    let signature = of("signature");
    if !signature.is_empty() {
        providers.signature = Some(Rc::new(PluginSignature {
            inner: providers.signature.take(),
            sources: signature,
        }));
    }
    let links = of("links");
    if !links.is_empty() {
        providers.links = Some(Rc::new(PluginLinks {
            inner: providers.links.take(),
            sources: links,
            cache: Rc::default(),
        }));
    }
    let actions = of("codeActions");
    if !actions.is_empty() {
        providers.actions = Some(Rc::new(PluginActions {
            inner: providers.actions.take(),
            sources: actions,
        }));
    }
    let rename = of("rename");
    if !rename.is_empty() {
        providers.rename = Some(Rc::new(PluginRename {
            inner: providers.rename.take(),
            sources: rename,
            plugin_chosen: Rc::default(),
        }));
    }
    if !of("header").is_empty() {
        providers.header.push(header.clone());
    }
}

/// Releases a place among a plugin's waiting requests, also when the
/// request is dropped before it ran.
struct InFlight(Arc<AtomicUsize>);
impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Asks one plugin, off the main thread. `None` when it cannot be asked now:
/// its worker is not running (a stopped one is started in the background
/// for the next question), does not serve the kind, or has too many
/// questions waiting. Dropping the task drops the answer.
fn ask(
    source: &Source,
    params: Value,
    deadline: Duration,
    cx: &mut App,
) -> Option<Task<Option<Value>>> {
    let Some(worker) = crate::plugin_workers::running_worker(&source.key, cx) else {
        if crate::plugin_workers::state(&source.key, cx).0 == "stopped" {
            crate::plugin_workers::ensure(source.key.clone(), cx, |_, _| {});
        }
        return None;
    };
    if !worker.handlers.serves("providers", &source.kind) {
        return None;
    }
    // Editing with the plugin's language keeps its worker from idling out.
    crate::plugin_workers::touch(&source.key, cx);
    let count = (cx.default_global::<PluginProviders>().in_flight)
        .entry(source.key.clone())
        .or_default()
        .clone();
    if count.fetch_add(1, Ordering::SeqCst) >= MAX_IN_FLIGHT {
        count.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    let guard = InFlight(count);
    let request = json!({ "kind": source.kind, "params": params });
    Some(cx.background_executor().spawn(async move {
        let _guard = guard;
        (worker.request("provider.request", request, deadline)).ok()
    }))
}

/// Asks every source; each task comes with its plugin's name.
fn ask_all(
    sources: &[Source],
    params: Option<Value>,
    deadline: Duration,
    cx: &mut App,
) -> Vec<(String, Task<Option<Value>>)> {
    let Some(params) = params else {
        return Vec::new();
    };
    (sources.iter())
        .filter_map(|source| {
            let task = ask(source, params.clone(), deadline, cx)?;
            Some((source.name.clone(), task))
        })
        .collect()
}

/// The language a plugin is told: the editor's grammar name, else the
/// file's extension.
fn language(doc: &DocumentInfo) -> String {
    doc.language.map(str::to_owned).unwrap_or_else(|| {
        (doc.path.extension())
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    })
}

/// `{ path, language, text }`; `None` for a document too big to send.
fn document_params(doc: &DocumentInfo, text: &str) -> Option<Value> {
    (text.len() <= MAX_TEXT).then(|| {
        json!({
            "path": doc.path,
            "language": language(doc),
            "text": text,
        })
    })
}

/// A one-based line and character column.
fn position_json(text: &str, offset: usize) -> Value {
    let at = Location::of(Path::new(""), text, offset);
    json!({ "line": at.line, "column": at.column })
}

/// [`document_params`] with the position of the request.
fn position_params(at: &Position) -> Option<Value> {
    let mut params = document_params(&at.doc, &at.text)?;
    params["position"] = position_json(&at.text, at.offset);
    Some(params)
}

// --- Checking answers ------------------------------------------------------

/// At most `max` characters, on one line.
fn clip(text: &str, max: usize) -> String {
    text.chars()
        .take(max)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// At most `max` characters, line breaks kept (Markdown, inserted text).
fn clip_lines(text: &str, max: usize) -> String {
    text.chars()
        .take(max)
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// The word before the caret a completion replaces.
fn prefix_range(text: &str, offset: usize) -> Range<usize> {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, c)| word(*c))
        .last()
        .map_or(offset, |(at, _)| at);
    start..offset
}

/// Marks a completion item as a plugin's, so the wrapped provider is not
/// asked to resolve it.
struct PluginItem;

fn completion_items(
    answer: &Value,
    text: &str,
    offset: usize,
    plugin: &str,
) -> Vec<CompletionItem> {
    let replace = prefix_range(text, offset);
    let Some(items) = answer.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    (items.iter().take(MAX_ITEMS))
        .filter_map(|item| {
            let label = clip(item.get("label")?.as_str()?, MAX_LABEL);
            if label.trim().is_empty() {
                return None;
            }
            let text = |name: &str| item.get(name).and_then(Value::as_str);
            let detail = match text("detail").map(|d| clip(d, MAX_LABEL)) {
                Some(detail) if !detail.trim().is_empty() => format!("{detail} ({plugin})"),
                _ => plugin.to_owned(),
            };
            Some(CompletionItem {
                insert: text("insertText")
                    .map_or_else(|| label.clone(), |t| clip_lines(t, MAX_INSERT)),
                kind: text("kind").map(|k| clip(k, 32)).unwrap_or_default(),
                documentation: text("documentation").map(|d| clip_lines(d, MAX_MARKDOWN)),
                // Behind the built-in items that match as well.
                sort: Some(format!("~{}", label.to_lowercase())),
                filter: Some(label.clone()),
                label,
                detail,
                replace: replace.clone(),
                data: Some(Arc::new(PluginItem)),
                ..CompletionItem::default()
            })
        })
        .collect()
}

fn markdown(answer: &Value) -> Option<String> {
    let markdown = clip_lines(answer.get("markdown")?.as_str()?, MAX_MARKDOWN);
    (!markdown.trim().is_empty()).then_some(markdown)
}

fn signature(answer: &Value) -> Option<Signature> {
    let label = clip(answer.get("label")?.as_str()?, MAX_LABEL * 5);
    if label.trim().is_empty() {
        return None;
    }
    Some(Signature {
        label,
        // Plugins name no parameter ranges, so none is marked active.
        parameters: Vec::new(),
        active: None,
        documentation: (answer.get("documentation").and_then(Value::as_str))
            .map(|d| clip_lines(d, MAX_MARKDOWN))
            .filter(|d| !d.trim().is_empty()),
    })
}

fn line_count(text: &str) -> usize {
    text.bytes().filter(|b| *b == b'\n').count() + 1
}

/// A one-based `{ line, column }` (or `character`) as a byte offset: `None`
/// when it is not a place in the text; a column past its line's end is
/// clamped to the end.
fn offset(value: &Value, text: &str) -> Option<usize> {
    let line = value.get("line")?.as_u64()? as usize;
    let column = (value.get("column").or_else(|| value.get("character")))?.as_u64()? as usize;
    if line == 0 || column == 0 || line > line_count(text) {
        return None;
    }
    Some(
        Location {
            path: PathBuf::new(),
            line,
            column,
        }
        .offset_in(text),
    )
}

/// A `{ start, end }` range as bytes of `text`.
fn text_range(value: &Value, text: &str) -> Option<Range<usize>> {
    let start = offset(value.get("start")?, text)?;
    let end = offset(value.get("end")?, text)?;
    (start <= end).then_some(start..end)
}

/// `[{ range, text }]` as edits in order; `None` when any is malformed or
/// they overlap.
fn edits(value: &Value, text: &str) -> Option<Vec<TextEdit>> {
    let list = value.as_array()?;
    if list.len() > MAX_ITEMS {
        return None;
    }
    let mut total = 0;
    let mut edits = Vec::with_capacity(list.len());
    for edit in list {
        let range = text_range(edit.get("range")?, text)?;
        let new = edit.get("text")?.as_str()?;
        total += new.len();
        if total > MAX_TEXT {
            return None;
        }
        edits.push(TextEdit {
            range,
            text: new.to_owned(),
        });
    }
    edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
    let overlap = edits
        .windows(2)
        .any(|pair| pair[1].range.start < pair[0].range.end);
    (!overlap).then_some(edits)
}

/// Where a link leads: a path (absolute, or relative to the file's folder;
/// `file://` accepted) with an optional `:line` or `:line:column`. Web
/// addresses are not followed.
fn link_target(target: &str, from: &Path) -> Option<LinkTarget> {
    let target = target.trim();
    if target.is_empty() || target.len() > 4096 {
        return None;
    }
    let target = target.strip_prefix("file://").unwrap_or(target);
    if target.contains("://") {
        return None;
    }
    let mut rest = target;
    let mut numbers = Vec::new();
    while numbers.len() < 2 {
        let Some((head, tail)) = rest.rsplit_once(':') else {
            break;
        };
        match tail.parse::<usize>() {
            Ok(n) if n > 0 => {
                numbers.insert(0, n);
                rest = head;
            }
            _ => break,
        }
    }
    if rest.is_empty() {
        return None;
    }
    let path = Path::new(rest);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        from.parent()?.join(path)
    };
    Some(LinkTarget {
        path,
        position: TargetPosition::LineColumn {
            line: numbers.first().copied().unwrap_or(1),
            column: numbers.get(1).copied().unwrap_or(1),
        },
    })
}

fn document_links(answer: &Value, text: &str, from: &Path) -> Vec<(Range<usize>, LinkTarget)> {
    let Some(links) = answer.get("links").and_then(Value::as_array) else {
        return Vec::new();
    };
    (links.iter().take(MAX_ITEMS))
        .filter_map(|link| {
            let range = text_range(link.get("range")?, text)?;
            let target = link_target(link.get("target")?.as_str()?, from)?;
            Some((range, target))
        })
        .collect()
}

/// Gutter marks as notes after their lines' ends.
fn gutter_notes(answer: &Value, text: &str) -> Vec<InlineNote> {
    let Some(marks) = answer.get("marks").and_then(Value::as_array) else {
        return Vec::new();
    };
    let lines = line_count(text);
    (marks.iter().take(MAX_ITEMS))
        .filter_map(|mark| {
            let line = mark.get("line")?.as_u64()? as usize;
            if line == 0 || line > lines {
                return None;
            }
            let words = (mark.get("tooltip").or_else(|| mark.get("icon")))
                .and_then(Value::as_str)
                .map(|t| clip(t, MAX_LABEL))
                .filter(|t| !t.trim().is_empty())?;
            let tone = match mark.get("tone").and_then(Value::as_str) {
                Some("success") => NoteTone::Ok,
                Some("warning" | "danger") => NoteTone::Error,
                _ => NoteTone::Dim,
            };
            Some(InlineNote {
                row: line - 1,
                text: words.into(),
                tone,
            })
        })
        .collect()
}

/// A header answer's text and tone.
fn header_text(answer: &Value) -> Option<(String, Option<String>)> {
    let text = clip(answer.get("text")?.as_str()?, MAX_LABEL);
    if text.trim().is_empty() {
        return None;
    }
    let tone = (answer.get("tone").and_then(Value::as_str))
        .filter(|tone| matches!(*tone, "info" | "success" | "warning" | "danger"))
        .map(str::to_owned);
    Some((text, tone))
}

// --- Providers -------------------------------------------------------------

struct PluginCompletion {
    inner: Option<Rc<dyn CompletionProvider>>,
    sources: Rc<[Source]>,
}
impl CompletionProvider for PluginCompletion {
    fn trigger_characters(&self, doc: &DocumentInfo) -> SharedString {
        (self.inner.as_ref())
            .map(|inner| inner.trigger_characters(doc))
            .unwrap_or_default()
    }
    fn complete(&self, request: CompletionRequest, cx: &mut App) -> Task<Completions> {
        let inner = (self.inner.as_ref()).map(|inner| inner.complete(request.clone(), cx));
        let at = &request.at;
        let params = position_params(at).map(|mut params| {
            let prefix = &at.text[prefix_range(&at.text, at.offset)];
            params["prefix"] = json!(prefix);
            params
        });
        let asks = ask_all(&self.sources, params, QUICK, cx);
        let (text, offset) = (at.text.clone(), at.offset);
        cx.spawn(async move |_| {
            let mut out = match inner {
                Some(task) => task.await,
                None => Completions::default(),
            };
            for (name, task) in asks {
                if let Some(answer) = task.await {
                    out.items
                        .extend(completion_items(&answer, &text, offset, &name));
                }
            }
            out
        })
    }
    fn resolve(
        &self,
        doc: &DocumentInfo,
        item: &CompletionItem,
        cx: &mut App,
    ) -> Option<Task<Option<String>>> {
        if (item.data.as_ref()).is_some_and(|data| data.is::<PluginItem>()) {
            return None;
        }
        self.inner.as_ref()?.resolve(doc, item, cx)
    }
}

struct PluginHover {
    inner: Option<Rc<dyn HoverProvider>>,
    sources: Rc<[Source]>,
}
impl HoverProvider for PluginHover {
    fn hover(&self, at: Position, cx: &mut App) -> Task<Option<Hover>> {
        let inner = (self.inner.as_ref()).map(|inner| inner.hover(at.clone(), cx));
        let asks = ask_all(&self.sources, position_params(&at), QUICK, cx);
        cx.spawn(async move |_| {
            let mut hover = match inner {
                Some(task) => task.await,
                None => None,
            };
            for (_, task) in asks {
                let Some(text) = task.await.as_ref().and_then(markdown) else {
                    continue;
                };
                match &mut hover {
                    Some(hover) => {
                        hover.markdown.push_str("\n\n---\n\n");
                        hover.markdown.push_str(&text);
                    }
                    None => {
                        hover = Some(Hover {
                            range: None,
                            markdown: text,
                        })
                    }
                }
            }
            hover
        })
    }
}

struct PluginSignature {
    inner: Option<Rc<dyn SignatureProvider>>,
    sources: Rc<[Source]>,
}
impl SignatureProvider for PluginSignature {
    fn trigger_characters(&self, doc: &DocumentInfo) -> SharedString {
        match &self.inner {
            Some(inner) => inner.trigger_characters(doc),
            None => "(,".into(),
        }
    }
    /// The built-in signature when there is one, else the first plugin's.
    fn signature(&self, at: Position, cx: &mut App) -> Task<Option<Signature>> {
        let inner = (self.inner.as_ref()).map(|inner| inner.signature(at.clone(), cx));
        let asks = ask_all(&self.sources, position_params(&at), QUICK, cx);
        cx.spawn(async move |_| {
            if let Some(task) = inner
                && let Some(found) = task.await
            {
                return Some(found);
            }
            for (_, task) in asks {
                if let Some(found) = task.await.as_ref().and_then(signature) {
                    return Some(found);
                }
            }
            None
        })
    }
}

type Links = Rc<Vec<(Range<usize>, LinkTarget)>>;

struct PluginLinks {
    inner: Option<Rc<dyn LinkProvider>>,
    sources: Rc<[Source]>,
    /// The plugins' links of the document at one version.
    cache: Rc<RefCell<Option<(u64, Links)>>>,
}
impl PluginLinks {
    fn links(&self, at: &Position, cx: &mut App) -> Task<Links> {
        if let Some((version, links)) = &*self.cache.borrow()
            && *version == at.version
        {
            return Task::ready(links.clone());
        }
        let params = document_params(&at.doc, &at.text);
        let asks = ask_all(&self.sources, params, SLOW, cx);
        let (cache, text, path, version) = (
            self.cache.clone(),
            at.text.clone(),
            at.doc.path.clone(),
            at.version,
        );
        cx.spawn(async move |_| {
            let mut all = Vec::new();
            for (_, task) in asks {
                if let Some(answer) = task.await {
                    all.extend(document_links(&answer, &text, &path));
                }
            }
            let links = Rc::new(all);
            *cache.borrow_mut() = Some((version, links.clone()));
            links
        })
    }
}
fn under(links: &Links, offset: usize) -> impl Iterator<Item = &LinkTarget> {
    (links.iter())
        .filter(move |(range, _)| range.start <= offset && offset < range.end.max(range.start + 1))
        .map(|(_, target)| target)
}
impl LinkProvider for PluginLinks {
    fn navigable(&self, at: Position, cx: &mut App) -> Task<bool> {
        let offset = at.offset;
        let inner = (self.inner.as_ref()).map(|inner| inner.navigable(at.clone(), cx));
        let links = self.links(&at, cx);
        cx.spawn(async move |_| {
            if under(&links.await, offset).next().is_some() {
                return true;
            }
            match inner {
                Some(task) => task.await,
                None => false,
            }
        })
    }
    fn targets(&self, at: Position, cx: &mut App) -> Task<Vec<LinkTarget>> {
        let offset = at.offset;
        let inner = (self.inner.as_ref()).map(|inner| inner.targets(at.clone(), cx));
        let links = self.links(&at, cx);
        cx.spawn(async move |_| {
            let mut targets = match inner {
                Some(task) => task.await,
                None => Vec::new(),
            };
            targets.extend(under(&links.await, offset).cloned());
            targets
        })
    }
}

/// A plugin's code action: its edits to the text it was offered for.
struct PluginAction {
    base: SharedString,
    edits: Vec<TextEdit>,
}

struct PluginActions {
    inner: Option<Rc<dyn CodeActionProvider>>,
    sources: Rc<[Source]>,
}
impl CodeActionProvider for PluginActions {
    fn actions(
        &self,
        at: Position,
        range: Range<usize>,
        only: Option<SharedString>,
        cx: &mut App,
    ) -> Task<Result<Vec<CodeActionItem>, String>> {
        let inner = (self.inner.as_ref())
            .map(|inner| inner.actions(at.clone(), range.clone(), only.clone(), cx));
        // Plugin actions have no kind, so a request for one kind skips them.
        let params = position_params(&at)
            .filter(|_| only.is_none())
            .map(|mut params| {
                let hub = code_editor::hub(cx);
                let diagnostics: Vec<String> = (hub.read(cx).diagnostics(&at.doc.path, None))
                    .into_iter()
                    .filter(|d| d.range.start <= range.end && range.start <= d.range.end)
                    .take(50)
                    .map(|d| clip(&d.message, 1000))
                    .collect();
                params["range"] = json!({
                    "start": position_json(&at.text, range.start),
                    "end": position_json(&at.text, range.end),
                });
                params["diagnostics"] = json!(diagnostics);
                params
            });
        let asks = ask_all(&self.sources, params, SLOW, cx);
        let text = at.text.clone();
        cx.spawn(async move |_| {
            let items = match inner {
                Some(task) => task.await,
                None => Ok(Vec::new()),
            };
            let mut found = Vec::new();
            for (_, task) in asks {
                let Some(answer) = task.await else {
                    continue;
                };
                let actions = answer.get("actions").and_then(Value::as_array);
                for action in actions.into_iter().flatten().take(MAX_ITEMS) {
                    let Some(title) = (action.get("title").and_then(Value::as_str))
                        .map(|t| clip(t, MAX_LABEL))
                        .filter(|t| !t.trim().is_empty())
                    else {
                        continue;
                    };
                    let Some(edits) = action.get("edits").and_then(|e| edits(e, &text)) else {
                        continue;
                    };
                    found.push(CodeActionItem {
                        title: title.into(),
                        kind: None,
                        preferred: false,
                        disabled: None,
                        data: Rc::new(PluginAction {
                            base: text.clone(),
                            edits,
                        }),
                    });
                }
            }
            match items {
                Ok(mut items) => {
                    items.extend(found);
                    Ok(items)
                }
                Err(_) if !found.is_empty() => Ok(found),
                Err(error) => Err(error),
            }
        })
    }
    fn edits(
        &self,
        at: Position,
        item: &CodeActionItem,
        cx: &mut App,
    ) -> Task<Result<ActionChange, String>> {
        let data: &dyn Any = &*item.data;
        if let Some(action) = data.downcast_ref::<PluginAction>() {
            return Task::ready(Ok(ActionChange {
                change: vec![FileChange::Edit(FileEdit {
                    path: at.doc.path.clone(),
                    base: action.base.clone(),
                    edits: action.edits.clone(),
                })],
                then: None,
            }));
        }
        match &self.inner {
            Some(inner) => inner.edits(at, item, cx),
            None => Task::ready(Err("This action is no longer offered.".into())),
        }
    }
}

struct PluginRename {
    inner: Option<Rc<dyn RenameProvider>>,
    sources: Rc<[Source]>,
    /// The last `prepare` fell to the plugins (the built-in provider had
    /// nothing to rename there).
    plugin_chosen: Rc<Cell<bool>>,
}
impl RenameProvider for PluginRename {
    fn prepare(&self, at: Position, cx: &mut App) -> Task<Result<Option<RenameRange>, String>> {
        let word = code_editor::links::word_at(&at.text, at.offset).map(|range| RenameRange {
            placeholder: at.text[range.clone()].to_owned(),
            range,
        });
        let chosen = self.plugin_chosen.clone();
        let Some(inner) = &self.inner else {
            chosen.set(true);
            return Task::ready(Ok(word));
        };
        let task = inner.prepare(at, cx);
        cx.spawn(async move |_| match task.await {
            Ok(Some(range)) => {
                chosen.set(false);
                Ok(Some(range))
            }
            _ if word.is_some() => {
                chosen.set(true);
                Ok(word)
            }
            other => other,
        })
    }
    fn rename(
        &self,
        at: Position,
        name: String,
        cx: &mut App,
    ) -> Task<Result<Vec<FileChange>, String>> {
        if let Some(inner) = &self.inner
            && !self.plugin_chosen.get()
        {
            return inner.rename(at, name, cx);
        }
        let params = position_params(&at).map(|mut params| {
            params["newName"] = json!(name);
            params
        });
        let asks = ask_all(&self.sources, params, SLOW, cx);
        if asks.is_empty() {
            return Task::ready(Err("No plugin can rename here right now.".into()));
        }
        cx.spawn(async move |_| {
            for (plugin, task) in asks {
                let Some(answer) = task.await else {
                    continue;
                };
                let Some(edits) = answer.get("edits").and_then(|e| edits(e, &at.text)) else {
                    return Err(format!("{plugin} answered edits that do not fit the file."));
                };
                if edits.is_empty() {
                    continue;
                }
                return Ok(vec![FileChange::Edit(FileEdit {
                    path: at.doc.path.clone(),
                    base: at.text.clone(),
                    edits,
                })]);
            }
            Err("No plugin renamed this.".into())
        })
    }
}

/// The header buttons of plugins that answered `header` for a file.
struct PluginHeader;
impl HeaderProvider for PluginHeader {
    fn actions(&self, doc: &DocumentInfo, cx: &App) -> Vec<HeaderAction> {
        let Some(state) = cx.try_global::<PluginProviders>() else {
            return Vec::new();
        };
        let notes = state.headers.get(&doc.path).into_iter().flatten();
        notes
            .map(|note| {
                let icon = match note.tone.as_deref() {
                    Some("success") => "check-circle",
                    Some("danger") => "circle-x",
                    _ => "alert-circle",
                };
                let action = HeaderAction::new(
                    format!("plugin-header-{}", note.key),
                    icon,
                    format!("{}: {}", note.name, note.text),
                    |_, _, _| {},
                );
                match note.tone.as_deref() {
                    Some("danger" | "warning") => action.tinted(crate::modal::danger(1.)),
                    _ => action,
                }
            })
            .collect()
    }
}

// --- Whole-file kinds ------------------------------------------------------

/// Asks the `gutter` and `header` providers about an open file again.
fn refresh_document(path: &Path, cx: &mut App) {
    let hub = code_editor::hub(cx);
    let Some((doc, text, version)) = (hub.read(cx).document(path))
        .map(|open| (open.doc.clone(), open.text.clone(), open.version))
    else {
        return;
    };
    let sources: Vec<Source> = sources_for(path, None, cx)
        .into_iter()
        .filter(|source| matches!(source.kind.as_str(), "gutter" | "header"))
        .collect();
    let Some(params) = document_params(&doc, &text).filter(|_| !sources.is_empty()) else {
        return;
    };
    for source in sources {
        let (params, text, path) = (params.clone(), text.clone(), path.to_owned());
        crate::plugin_workers::ensure(source.key.clone(), cx, move |worker, cx| {
            let Ok(worker) = worker else {
                return;
            };
            if !worker.handlers.serves("providers", &source.kind) {
                return;
            }
            let request = json!({ "kind": source.kind, "params": params });
            let task = cx
                .background_executor()
                .spawn(async move { (worker.request("provider.request", request, SLOW)).ok() });
            cx.spawn(async move |cx| {
                let Some(answer) = task.await else {
                    return;
                };
                cx.update(|cx| document_answer(&source, &path, &text, version, &answer, cx));
            })
            .detach();
        });
    }
}

/// Shows a `gutter` or `header` answer, unless the file changed since.
fn document_answer(
    source: &Source,
    path: &Path,
    text: &str,
    version: u64,
    answer: &Value,
    cx: &mut App,
) {
    let hub = code_editor::hub(cx);
    if hub
        .read(cx)
        .document(path)
        .is_none_or(|open| open.version != version)
    {
        return;
    }
    // The plugin may have turned off while it was asked.
    if !sources_for(path, Some(source.kind.as_str()), cx).contains(source) {
        return;
    }
    match source.kind.as_str() {
        "gutter" => {
            let notes = gutter_notes(answer, text);
            let state = cx.default_global::<PluginProviders>();
            state.noted.insert((path.to_owned(), source.key.clone()));
            hub.update(cx, |hub, cx| {
                hub.set_inline_notes(path, note_source(&source.key), notes, cx)
            });
        }
        "header" => {
            let state = cx.default_global::<PluginProviders>();
            let notes = state.headers.entry(path.to_owned()).or_default();
            notes.retain(|note| note.key != source.key);
            if let Some((text, tone)) = header_text(answer) {
                notes.push(HeaderNote {
                    key: source.key.clone(),
                    name: source.name.clone(),
                    text,
                    tone,
                });
            }
            cx.refresh_windows();
        }
        _ => {}
    }
}

fn note_source(key: &str) -> String {
    format!("plugin:{key}")
}

fn forget_document(path: &Path, cx: &mut App) {
    let Some(state) = cx.try_global::<PluginProviders>() else {
        return;
    };
    let keys: Vec<String> = (state.noted.iter())
        .filter(|(noted, _)| noted == path)
        .map(|(_, key)| key.clone())
        .collect();
    let state = cx.global_mut::<PluginProviders>();
    state.headers.remove(path);
    for key in &keys {
        state.noted.remove(&(path.to_owned(), key.clone()));
    }
    let hub = code_editor::hub(cx);
    for key in keys {
        hub.update(cx, |hub, cx| {
            hub.set_inline_notes(path, note_source(&key), Vec::new(), cx)
        });
    }
}

/// Clears what a plugin that turned off showed.
fn forget_plugin(key: &str, cx: &mut App) {
    let state = cx.default_global::<PluginProviders>();
    for notes in state.headers.values_mut() {
        notes.retain(|note| note.key != key);
    }
    state.headers.retain(|_, notes| !notes.is_empty());
    state.in_flight.remove(key);
    let paths: Vec<PathBuf> = (state.noted.iter())
        .filter(|(_, noted)| noted == key)
        .map(|(path, _)| path.clone())
        .collect();
    state.noted.retain(|(_, noted)| noted != key);
    let hub = code_editor::hub(cx);
    for path in paths {
        hub.update(cx, |hub, cx| {
            hub.set_inline_notes(&path, note_source(key), Vec::new(), cx)
        });
    }
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(line: u64, column: u64) -> Value {
        json!({ "line": line, "column": column })
    }

    #[test]
    fn languages_match_by_extension_or_star() {
        let yaml = vec![".yaml".to_owned(), ".yml".to_owned()];
        assert!(matches(&yaml, Path::new("/p/ci.YML")));
        assert!(matches(&yaml, Path::new("/p/a.yaml")));
        assert!(!matches(&yaml, Path::new("/p/yaml")));
        assert!(!matches(&yaml, Path::new("/p/a.json")));
        assert!(matches(&["*".to_owned()], Path::new("/p/Makefile")));
        assert!(matches(&[".d.ts".to_owned()], Path::new("/p/x.d.ts")));
    }

    #[test]
    fn a_server_command_is_a_path_in_the_plugin_or_a_program_name() {
        let root = Path::new("/plugins/acme");
        let data = Path::new("/data/acme");
        assert_eq!(server_command("helm_ls", root, data), "helm_ls");
        assert_eq!(
            server_command("./bin/helm_ls", root, data),
            "/plugins/acme/bin/helm_ls"
        );
        assert_eq!(
            server_command("bin/${target}/ls", root, data),
            format!(
                "/plugins/acme/bin/{}/ls",
                socode_core::plugins::socode_plugins::manifest::current_target()
            )
        );
        assert_eq!(
            server_command("${pluginRoot}/ls", root, data),
            "/plugins/acme/ls"
        );
        assert_eq!(
            substitute("--cache=${pluginData}", root, data),
            "--cache=/data/acme"
        );
    }

    #[test]
    fn positions_are_one_based_characters_and_must_be_in_the_text() {
        let text = "a: 1\nname: 'é'\n";
        assert_eq!(position_json(text, text.find('é').unwrap()), pos(2, 8));
        assert_eq!(offset(&pos(2, 8), text), text.find('é'));
        // Past the line's end clamps to it; past the last line is refused.
        assert_eq!(offset(&pos(1, 99), text), Some(4));
        assert_eq!(offset(&pos(3, 1), text), Some(text.len()));
        assert_eq!(offset(&pos(4, 1), text), None);
        assert_eq!(offset(&pos(0, 1), text), None);
        assert_eq!(offset(&json!({ "line": 1, "character": 2 }), text), Some(1));
        let range = json!({ "start": pos(1, 4), "end": pos(1, 1) });
        assert_eq!(text_range(&range, text), None);
    }

    #[test]
    fn completion_items_are_clipped_labelled_and_replace_the_word() {
        let text = "image: ngi";
        let answer = json!({ "items": [
            { "label": "nginx", "detail": "1.27", "kind": "keyword", "documentation": "Web" },
            { "label": "node", "insertText": "node:22" },
            { "label": "  " },
            { "insertText": "no label" },
            { "label": "x".repeat(500) },
        ] });
        let items = completion_items(&answer, text, text.len(), "Docker");
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].label, "nginx");
        assert_eq!(items[0].insert, "nginx");
        assert_eq!(items[0].detail, "1.27 (Docker)");
        assert_eq!(items[0].kind, "keyword");
        assert_eq!(items[0].documentation.as_deref(), Some("Web"));
        assert_eq!(items[0].replace, 7..10);
        assert_eq!(items[1].insert, "node:22");
        assert_eq!(items[1].detail, "Docker");
        assert_eq!(items[2].label.chars().count(), MAX_LABEL);
        assert!(
            items
                .iter()
                .all(|i| i.sort.as_deref().is_some_and(|s| s.starts_with('~')))
        );
        let list: Vec<Value> = (0..500)
            .map(|n| json!({ "label": format!("k{n}") }))
            .collect();
        let many = json!({ "items": list });
        assert_eq!(completion_items(&many, "", 0, "P").len(), MAX_ITEMS);
        assert!(completion_items(&json!({ "items": 3 }), "", 0, "P").is_empty());
        assert_eq!(prefix_range("a  my-key", 9), 3..9);
    }

    #[test]
    fn edits_are_ordered_and_refused_when_they_overlap() {
        let text = "one\ntwo\n";
        let edit = |l1, c1, l2, c2, t: &str| json!({ "range": { "start": pos(l1, c1), "end": pos(l2, c2) }, "text": t });
        let found = edits(&json!([edit(2, 1, 2, 4, "2"), edit(1, 1, 1, 4, "1")]), text).unwrap();
        assert_eq!(
            found,
            [
                TextEdit {
                    range: 0..3,
                    text: "1".into()
                },
                TextEdit {
                    range: 4..7,
                    text: "2".into()
                },
            ]
        );
        assert_eq!(
            edits(&json!([edit(1, 1, 1, 4, "a"), edit(1, 2, 1, 3, "b")]), text),
            None
        );
        assert_eq!(edits(&json!([edit(9, 1, 9, 1, "a")]), text), None);
        assert_eq!(edits(&json!([{ "range": {}, "text": "a" }]), text), None);
    }

    #[test]
    fn link_targets_are_files_with_an_optional_place() {
        let from = Path::new("/p/charts/values.yaml");
        assert_eq!(
            link_target("templates/a.yaml:3:5", from),
            Some(LinkTarget {
                path: PathBuf::from("/p/charts/templates/a.yaml"),
                position: TargetPosition::LineColumn { line: 3, column: 5 },
            })
        );
        assert_eq!(
            link_target("file:///etc/hosts:2", from),
            Some(LinkTarget {
                path: PathBuf::from("/etc/hosts"),
                position: TargetPosition::LineColumn { line: 2, column: 1 },
            })
        );
        assert_eq!(link_target("https://example.com", from), None);
        assert_eq!(link_target("", from), None);
        let text = "see: a.yaml\n";
        let answer = json!({ "links": [
            { "range": { "start": pos(1, 6), "end": pos(1, 12) }, "target": "a.yaml" },
            { "range": { "start": pos(7, 1), "end": pos(7, 2) }, "target": "b.yaml" },
        ] });
        let links = document_links(&answer, text, from);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, 5..11);
        let links: Links = Rc::new(links);
        assert_eq!(under(&links, 5).count(), 1);
        assert_eq!(under(&links, 11).count(), 0);
    }

    #[test]
    fn gutter_marks_become_notes_and_header_answers_are_checked() {
        let text = "a\nb\n";
        let answer = json!({ "marks": [
            { "line": 2, "tooltip": "Deprecated", "tone": "warning" },
            { "line": 1, "icon": "info" },
            { "line": 9, "tooltip": "far" },
            { "line": 1 },
        ] });
        let notes = gutter_notes(&answer, text);
        assert_eq!(notes.len(), 2);
        assert_eq!((notes[0].row, notes[0].tone), (1, NoteTone::Error));
        assert_eq!(&*notes[0].text, "Deprecated");
        assert_eq!((notes[1].row, notes[1].tone), (0, NoteTone::Dim));
        assert_eq!(
            header_text(&json!({ "text": "Chart v2", "tone": "success" })),
            Some(("Chart v2".into(), Some("success".into())))
        );
        assert_eq!(
            header_text(&json!({ "text": "x", "tone": "loud" })),
            Some(("x".into(), None))
        );
        assert_eq!(header_text(&json!({ "text": " " })), None);
        assert_eq!(
            markdown(&json!({ "markdown": "**a**" })).as_deref(),
            Some("**a**")
        );
        assert_eq!(markdown(&json!({})), None);
        let found = signature(&json!({ "label": "f(a, b)", "activeParameter": 1 })).unwrap();
        assert_eq!((found.label.as_str(), found.active), ("f(a, b)", None));
    }
}
