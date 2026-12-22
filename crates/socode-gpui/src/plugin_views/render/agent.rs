//! `AgentView` (ui.md §7.6): one of the user's agent conversations, live,
//! drawn as a compact card of its own: title, model and status, the latest
//! reply as it streams, the tool running, an approval waiting (answered
//! with the conversation's own decision method) and, with `composer`, a
//! line to send a follow-up the way `agents.send` does.
//!
//! The conversation entity comes from the shell
//! (`Shell::plugin_view_session`) once per session and is observed, with
//! its transcript, while any `AgentView` of the plugin view shows it; the
//! watch is dropped on the first frame no `AgentView` draws it. An observed
//! change redraws the view only when something the card shows changed, and
//! the reply is read again (its tail only, `MAX_REPLY`) only when the
//! transcript did, so several streaming cards stay cheap. The conversation
//! is never drawn here itself: one entity drawn in two places is not safe
//! in GPUI.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FontWeight, Hsla, IntoElement, MouseButton,
    ParentElement, Role, SharedString, Styled, Subscription, Window, div, prelude::*, px, rgb,
};
use serde_json::{Value, json};
use socode_core::agent::Decision;
use socode_plugins::ui::tree::{Node, find};

use super::style::{self, eid};
use crate::conversation::Conversation;
use crate::conversation::plugin_view::LatestTurn;
use crate::input::{self, Input};
use crate::markdown::{MarkdownRow, Part};
use crate::plugin_views::PluginView;
use crate::session_mark::{self, SessionMark};
use crate::theme::{content, icon, icon_button, shell_fill};

/// The reply's tail an `AgentView` keeps and draws, in bytes: more than a
/// tall card shows, far less than a long reply.
const MAX_REPLY: usize = 8 * 1024;
/// The longest follow-up, in bytes, as `agents.send` takes.
const MAX_PROMPT: usize = 32 * 1024;
/// The `PluginView::state` entry of the conversations the view watches.
const WATCHES: &str = "#agent-views";

pub(crate) fn render(
    view: &mut PluginView,
    node: &Node,
    path: &str,
    _window: &mut Window,
    cx: &mut Context<PluginView>,
) -> Option<AnyElement> {
    (node.kind == "AgentView").then(|| agent_view(view, node, path, cx))
}

// ---------------------------------------------------------------------------
// Status

/// A conversation's status as the card names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Running,
    Waiting,
    Idle,
    Archived,
    Failed,
}

impl Status {
    /// Archived first, then what needs the user, then what runs.
    pub(crate) fn of(archived: bool, waiting: bool, running: bool, failed: bool) -> Self {
        if archived {
            Status::Archived
        } else if waiting {
            Status::Waiting
        } else if running {
            Status::Running
        } else if failed {
            Status::Failed
        } else {
            Status::Idle
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Status::Running => "Running",
            Status::Waiting => "Waiting for approval",
            Status::Idle => "Idle",
            Status::Archived => "Archived",
            Status::Failed => "Failed",
        }
    }
}

/// `session` as a conversation id: a string of digits, or a number.
pub(crate) fn session_of(node: &Node) -> Option<i64> {
    match node.props.get("session")? {
        Value::String(id) => id.trim().parse().ok(),
        Value::Number(id) => id.as_i64(),
        _ => None,
    }
}

fn may_read_agents(key: &str, cx: &App) -> bool {
    use socode_core::plugins::socode_plugins::capabilities::Kind;
    cx.try_global::<crate::plugins::Plugins>()
        .and_then(|plugins| plugins.list.iter().find(|p| p.key() == key))
        .filter(|plugin| plugin.active())
        .and_then(|plugin| plugin.manifest())
        .is_some_and(|manifest| {
            manifest
                .capabilities
                .iter()
                .any(|c| c.kind == Kind::AgentRead)
        })
}

// ---------------------------------------------------------------------------
// Watching conversations

enum Lookup {
    /// Not asked for yet (or the shell was not there to ask).
    Idle,
    Pending,
    Found(Entity<Conversation>),
    Missing,
}

/// What the card shows, compared on each observed change: the view redraws
/// only when it differs.
#[derive(Clone, PartialEq)]
struct Key {
    mark: (usize, usize, bool),
    approval: Option<String>,
    question: bool,
    archived: bool,
    history_missing: bool,
    title: String,
}

fn key_of(conversation: &Conversation, cx: &App) -> Key {
    Key {
        mark: conversation.plugin_view_mark(cx),
        approval: conversation
            .plugin_view_approval()
            .map(|approval| approval.id.clone()),
        question: conversation.plugin_view_question(),
        archived: conversation.summary.archived,
        history_missing: conversation.plugin_view_history_missing(),
        title: conversation.summary.title.clone(),
    }
}

/// One watched conversation, shared by the view's cards that show it.
struct Watch {
    /// The frame that last drew it.
    seen: u64,
    lookup: Lookup,
    key: Option<Key>,
    /// The transcript mark the turn was read at.
    turn_mark: Option<(usize, usize, bool)>,
    turn: LatestTurn,
    /// The reply as Markdown rows, parsed once per change.
    rows: Vec<MarkdownRow>,
    /// The history was asked to load (once per watch).
    load_asked: bool,
    /// The status mark, its own small view so its spinner repaints alone.
    mark: Option<Entity<SessionMark>>,
    _observers: Vec<Subscription>,
}

impl Watch {
    fn new() -> Self {
        Self {
            seen: 0,
            lookup: Lookup::Idle,
            key: None,
            turn_mark: None,
            turn: LatestTurn::default(),
            rows: Vec::new(),
            load_asked: false,
            mark: None,
            _observers: Vec::new(),
        }
    }
}

#[derive(Default)]
struct Watches {
    frame: u64,
    sessions: HashMap<i64, Watch>,
}

fn watches(view: &mut PluginView) -> &mut Watches {
    view.node_state::<Watches>(WATCHES, Watches::default)
}

fn watch_of(view: &mut PluginView, id: i64) -> Option<&mut Watch> {
    view.state
        .get_mut(WATCHES)?
        .downcast_mut::<Watches>()?
        .sessions
        .get_mut(&id)
}

fn found(view: &mut PluginView, id: i64) -> Option<Entity<Conversation>> {
    match &watch_of(view, id)?.lookup {
        Lookup::Found(conversation) => Some(conversation.clone()),
        _ => None,
    }
}

/// Called before the view draws its tree: a new frame for [`end_frame`].
pub(crate) fn begin_frame(view: &mut PluginView) {
    if let Some(watches) = view
        .state
        .get_mut(WATCHES)
        .and_then(|s| s.downcast_mut::<Watches>())
    {
        watches.frame += 1;
    }
}

/// Called after the view drew its tree: conversations no `AgentView` drew
/// this frame are no longer watched.
pub(crate) fn end_frame(view: &mut PluginView) {
    let Some(watches) = view
        .state
        .get_mut(WATCHES)
        .and_then(|s| s.downcast_mut::<Watches>())
    else {
        return;
    };
    let frame = watches.frame;
    watches.sessions.retain(|_, watch| watch.seen == frame);
    if watches.sessions.is_empty() {
        view.state.remove(WATCHES);
    }
}

/// The conversation `id`, or what to say while there is none: asked of the
/// shell once, after this frame.
fn conversation(
    view: &mut PluginView,
    id: i64,
    cx: &mut Context<PluginView>,
) -> Result<Entity<Conversation>, &'static str> {
    let watches = watches(view);
    let frame = watches.frame;
    let watch = watches.sessions.entry(id).or_insert_with(Watch::new);
    watch.seen = frame;
    if matches!(watch.lookup, Lookup::Idle) {
        watch.lookup = Lookup::Pending;
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let found = crate::code_shell::in_window(cx, |window, cx| {
                crate::code_shell::with_shell(window, cx, |shell, _, cx| {
                    shell.plugin_view_session(id, cx)
                })
            })
            .flatten();
            let _ = weak.update(cx, |view, cx| looked_up(view, id, found, cx));
        });
    }
    match &watch.lookup {
        Lookup::Found(conversation) => Ok(conversation.clone()),
        Lookup::Missing => Err("Conversation not found"),
        Lookup::Idle | Lookup::Pending => Err("Opening the conversation…"),
    }
}

/// The shell answered: `None` when it was not there to ask (asked again on
/// the next draw), `Some(None)` for a session plugins do not see.
fn looked_up(
    view: &mut PluginView,
    id: i64,
    found: Option<Option<Entity<Conversation>>>,
    cx: &mut Context<PluginView>,
) {
    let Some(watch) = watch_of(view, id) else {
        return;
    };
    match found {
        // Not redrawn for it: the next draw asks again.
        None => {
            watch.lookup = Lookup::Idle;
            return;
        }
        Some(None) => watch.lookup = Lookup::Missing,
        Some(Some(conversation)) => {
            let transcript = conversation.read(cx).transcript.clone();
            watch._observers = vec![
                cx.observe(&conversation, move |view, _, cx| changed(view, id, cx)),
                cx.observe(&transcript, move |view, _, cx| changed(view, id, cx)),
            ];
            watch.lookup = Lookup::Found(conversation);
        }
    }
    cx.notify();
}

/// The conversation or its transcript changed: redraw if the card would.
fn changed(view: &mut PluginView, id: i64, cx: &mut Context<PluginView>) {
    let Some(watch) = watch_of(view, id) else {
        return;
    };
    let Lookup::Found(conversation) = &watch.lookup else {
        return;
    };
    let key = key_of(conversation.read(cx), cx);
    if watch.key.as_ref() != Some(&key) {
        watch.key = Some(key);
        cx.notify();
    }
}

// ---------------------------------------------------------------------------
// The card

/// A snapshot of what the card draws, read once per draw.
struct Shown {
    title: String,
    provider: String,
    model: SharedString,
    status: Status,
    running: bool,
    approval: Option<socode_core::agent::Approval>,
    question: bool,
    history_missing: bool,
}

fn agent_view(
    view: &mut PluginView,
    node: &Node,
    path: &str,
    cx: &mut Context<PluginView>,
) -> AnyElement {
    let frame = div()
        .id(eid(path, ""))
        .w_full()
        .h_full()
        .min_h(px(120.))
        .min_w_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(6.))
        .border_1()
        .border_color(content(0.08))
        .bg(content(0.02));
    let body = if !may_read_agents(&view.key, cx) {
        empty("Needs the agent:read capability", style::danger())
    } else {
        match session_of(node) {
            None => empty("Conversation not found", content(0.45)),
            Some(id) => match conversation(view, id, cx) {
                Ok(conversation) => card(view, node, path, id, conversation, cx),
                Err(text) => empty(text, content(0.45)),
            },
        }
    };
    style::apply_size(frame.child(body), node).into_any_element()
}

fn empty(text: &'static str, color: Hsla) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(12.))
        .text_center()
        .text_size(px(12.))
        .text_color(color)
        .child(text)
        .into_any_element()
}

fn card(
    view: &mut PluginView,
    node: &Node,
    path: &str,
    id: i64,
    conversation: Entity<Conversation>,
    cx: &mut Context<PluginView>,
) -> AnyElement {
    // Read the conversation once; the turn only when its transcript moved.
    let shown = {
        let chat = conversation.read(cx);
        let key = key_of(chat, cx);
        let history_missing = key.history_missing;
        let Some(watch) = watch_of(view, id) else {
            return empty("Conversation not found", content(0.45));
        };
        if !history_missing && watch.turn_mark != Some(key.mark) {
            watch.turn_mark = Some(key.mark);
            let turn = chat.plugin_view_turn(MAX_REPLY, cx);
            if turn.reply != watch.turn.reply {
                watch.rows = markdown_rows(&turn.reply);
            }
            watch.turn = turn;
        }
        let running = key.mark.2;
        let shown = Shown {
            title: socode_core::session_title::display_title(
                &chat.summary.title,
                &chat.summary.provider,
            )
            .replace('\n', " "),
            provider: chat.summary.provider.clone(),
            model: chat.plugin_view_model(),
            status: Status::of(
                key.archived,
                key.approval.is_some() || key.question,
                running,
                watch.turn.failed,
            ),
            running,
            approval: chat.plugin_view_approval().cloned(),
            question: key.question,
            history_missing,
        };
        watch.key = Some(key);
        shown
    };
    if shown.history_missing
        && let Some(watch) = watch_of(view, id)
        && !watch.load_asked
    {
        watch.load_asked = true;
        let conversation = conversation.clone();
        cx.defer(move |cx| conversation.update(cx, |chat, cx| chat.load(cx)));
    }
    let dot = status_dot(view, path, id, &shown, cx);
    let header = header(path, id, &shown, dot, cx);
    let reply = reply(view, path, id, &shown);
    let composer =
        (node.bool("composer") == Some(true)).then(|| composer(view, path, id, &shown, cx));
    let tool = watch_of(view, id).and_then(|watch| watch.turn.tool.clone());
    div()
        .size_full()
        .min_h_0()
        .flex()
        .flex_col()
        .child(header)
        .child(reply)
        .children(tool.filter(|_| shown.running).map(tool_line))
        .children(
            shown
                .approval
                .as_ref()
                .map(|approval| approval_card(path, id, approval, cx)),
        )
        .children(
            (shown.approval.is_none() && shown.question)
                .then(|| note("A question is waiting: open the conversation to answer it.")),
        )
        .children(composer)
        .into_any_element()
}

/// The status mark: the app's session mark (spinner, attention, provider)
/// or a failed or archived glyph.
fn status_dot(
    view: &mut PluginView,
    path: &str,
    id: i64,
    shown: &Shown,
    cx: &mut Context<PluginView>,
) -> AnyElement {
    let frame = div()
        .id(eid(path, "status"))
        .size(px(14.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .role(Role::Image)
        .aria_label(shown.status.label());
    let state = match shown.status {
        Status::Failed => {
            return frame
                .child(icon("circle-x", 13.).text_color(rgb(0xf87171)))
                .into_any_element();
        }
        Status::Archived => {
            return frame
                .child(icon("archive", 13.).text_color(content(0.45)))
                .into_any_element();
        }
        Status::Running => session_mark::State::Working,
        Status::Waiting => session_mark::State::Attention,
        Status::Idle => session_mark::State::Idle,
    };
    let Some(watch) = watch_of(view, id) else {
        return frame.into_any_element();
    };
    let mark = watch
        .mark
        .get_or_insert_with(|| {
            let mark = cx.new(|_| SessionMark::tab(shown.provider.clone()));
            mark.update(cx, |mark, cx| mark.set_size(14., cx));
            mark
        })
        .clone();
    let provider = shown.provider.clone();
    mark.update(cx, |mark, cx| mark.set(&provider, state, cx));
    frame.child(mark).into_any_element()
}

fn header(
    path: &str,
    id: i64,
    shown: &Shown,
    dot: AnyElement,
    cx: &mut Context<PluginView>,
) -> AnyElement {
    let open_path = path.to_owned();
    let subtitle = if shown.model.is_empty() {
        shown.status.label().to_owned()
    } else {
        format!("{} · {}", shown.model, shown.status.label())
    };
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(10.))
        .py(px(6.))
        .border_b_1()
        .border_color(content(0.06))
        .child(dot)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(content(0.9))
                        .child(shown.title.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(match shown.status {
                            Status::Waiting => style::warning(),
                            Status::Failed => style::danger(),
                            _ => content(0.5),
                        })
                        .child(subtitle),
                ),
        )
        .child(
            icon_button("agent-view-open", "Open conversation", "external-link").on_click(
                cx.listener(move |view, _: &ClickEvent, _, cx| {
                    open(view, &open_path, id, cx);
                }),
            ),
        )
        .into_any_element()
}

/// Fires `onOpen` and opens the conversation in the main view, once the
/// current update is over.
fn open(view: &mut PluginView, path: &str, id: i64, cx: &mut Context<PluginView>) {
    let cb = view
        .root
        .as_ref()
        .and_then(|root| find(root, path))
        .and_then(|node| node.callback("onOpen"))
        .map(str::to_owned);
    if let Some(cb) = cb {
        view.fire(&cb, json!([]), None, cx);
    }
    cx.defer(move |cx| {
        crate::code_shell::in_window(cx, |window, cx| {
            crate::code_shell::with_shell(window, cx, |shell, window, cx| {
                shell.open(id, window, cx)
            })
        });
    });
}

/// The reply as Markdown rows, with only web and mail links kept.
fn markdown_rows(reply: &str) -> Vec<MarkdownRow> {
    crate::markdown_model::parse_full(reply)
        .blocks
        .iter()
        .flat_map(|b| crate::markdown::rows(&b.block))
        .filter(|row| !matches!(row.part, Part::Visual { .. }))
        .map(|mut row| {
            super::content::web_links_only(&mut row);
            row
        })
        .collect()
}

/// The latest reply, its end in sight: the column is pinned to the bottom
/// and what does not fit leaves at the top.
fn reply(view: &mut PluginView, path: &str, id: i64, shown: &Shown) -> AnyElement {
    let frame = div()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .px(px(10.))
        .py(px(6.))
        .flex()
        .flex_col()
        .justify_end();
    let Some(watch) = watch_of(view, id) else {
        return frame.into_any_element();
    };
    if watch.rows.is_empty() {
        let text = if shown.history_missing && watch.turn_mark.is_none() {
            "Loading…"
        } else if shown.running {
            "Working…"
        } else {
            "No reply yet"
        };
        return frame
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(content(0.45))
                    .child(text),
            )
            .into_any_element();
    }
    let now = Instant::now();
    frame
        .children(watch.rows.iter().enumerate().map(|(ix, row)| {
            div()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .child(crate::markdown::body(
                    row,
                    SharedString::from(format!("{path}#agent-md-{ix}")),
                    crate::markdown::Tone::Normal,
                    None,
                    now,
                ))
        }))
        .into_any_element()
}

fn tool_line((name, summary): (String, String)) -> AnyElement {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(10.))
        .py(px(4.))
        .border_t_1()
        .border_color(content(0.06))
        .text_size(px(11.))
        .child(session_mark::spinner_at(0.3))
        .child(
            div()
                .flex_shrink_0()
                .font_family(crate::fonts::mono())
                .text_color(content(0.75))
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(content(0.5))
                .child(summary),
        )
        .into_any_element()
}

fn note(text: &'static str) -> AnyElement {
    div()
        .flex_shrink_0()
        .px(px(10.))
        .py(px(5.))
        .border_t_1()
        .border_color(content(0.06))
        .text_size(px(11.))
        .text_color(style::warning())
        .child(text)
        .into_any_element()
}

/// The approval the conversation waits on, with the buttons its own shelf
/// has; each answers through `Conversation::decide_notification_request`,
/// as the shelf does.
fn approval_card(
    path: &str,
    id: i64,
    approval: &socode_core::agent::Approval,
    cx: &mut Context<PluginView>,
) -> AnyElement {
    let decide = |decision: Decision| {
        let request = approval.id.clone();
        cx.listener(move |view: &mut PluginView, _: &ClickEvent, _, cx| {
            if let Some(conversation) = found(view, id) {
                let decision = decision.clone();
                conversation.update(cx, |chat, cx| {
                    chat.decide_notification_request(&request, decision, cx);
                });
            }
        })
    };
    let mut ink = shell_fill();
    ink.a = 1.;
    let actions = div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(
            approval_button(path, "deny", "Deny")
                .text_color(content(0.5))
                .hover(|s| s.bg(content(0.08)).text_color(content(0.9)))
                .on_click(decide(Decision::Deny)),
        )
        .when(approval.can_remember, |d| {
            d.child(
                approval_button(path, "session", "Allow for this session")
                    .bg(content(0.06))
                    .hover(|s| s.bg(content(0.1)))
                    .on_click(decide(Decision::Session)),
            )
        })
        .child(
            approval_button(path, "allow", "Allow once")
                .bg(content(1.))
                .text_color(ink)
                .font_weight(FontWeight::MEDIUM)
                .hover(move |s| s.bg(content(0.85)).text_color(ink))
                .on_click(decide(Decision::Allow)),
        );
    div()
        .id(eid(path, "approval"))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(10.))
        .py(px(6.))
        .border_t_1()
        .border_color(content(0.06))
        .role(Role::Group)
        .aria_label(approval.title.clone())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon("square-lock", 13.).text_color(rgb(0xfbbf24)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(content(0.8))
                        .child(approval.title.clone()),
                ),
        )
        .when(!approval.detail.is_empty(), |d| {
            d.child(
                div()
                    .max_h(px(54.))
                    .overflow_hidden()
                    .font_family(crate::fonts::mono())
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(content(0.6))
                    .child(approval.detail.clone()),
            )
        })
        .child(div().flex().justify_end().child(actions))
        .into_any_element()
}

/// The conversation shelf's approval button (`conversation/approvals.rs`).
fn approval_button(path: &str, part: &str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(eid(path, part))
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex_shrink_0()
        .h(px(24.))
        .px(px(9.))
        .rounded_md()
        .flex()
        .items_center()
        .text_size(px(12.))
        .child(label)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

// ---------------------------------------------------------------------------
// Composer

/// The card's follow-up line, per node.
struct Composer {
    session: i64,
    input: Entity<Input>,
    error: Option<String>,
    read_only: bool,
    _submit: Subscription,
}

fn composer_key(path: &str) -> String {
    format!("{path}#composer")
}

fn composer(
    view: &mut PluginView,
    path: &str,
    id: i64,
    shown: &Shown,
    cx: &mut Context<PluginView>,
) -> AnyElement {
    let key = composer_key(path);
    let fresh = view
        .state
        .get(&key)
        .and_then(|s| s.downcast_ref::<Composer>())
        .is_none_or(|c| c.session != id);
    if fresh {
        let input = cx.new(|cx| {
            let mut input = Input::field("Follow-up", "Send a follow-up…", content(0.35), cx);
            input.set_font_size(12.);
            input
        });
        let submit_path = path.to_owned();
        let submit = cx.subscribe(&input, move |view, input, _: &input::Submitted, cx| {
            send(view, &submit_path, &input, cx)
        });
        view.state.insert(
            key.clone(),
            Box::new(Composer {
                session: id,
                input,
                error: None,
                read_only: false,
                _submit: submit,
            }),
        );
    }
    let Some(state) = view
        .state
        .get_mut(&key)
        .and_then(|s| s.downcast_mut::<Composer>())
    else {
        return div().into_any_element();
    };
    // Off while the agent runs, and for an archived conversation.
    let disabled = shown.running || shown.status == Status::Archived;
    if state.read_only != disabled {
        state.read_only = disabled;
        state
            .input
            .update(cx, |input, _| input.set_read_only(disabled));
    }
    let input = state.input.clone();
    let error = state.error.clone();
    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(10.))
        .py(px(6.))
        .border_t_1()
        .border_color(content(0.06))
        .child(
            div()
                .id(eid(path, "composer"))
                .role(Role::TextInput)
                .aria_label("Follow-up")
                .h(px(28.))
                .flex()
                .items_center()
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(content(0.1))
                .bg(content(0.05))
                .when(disabled, |d| d.opacity(0.5))
                .child(div().min_w_0().flex_1().child(input)),
        )
        .children(error.map(|error| {
            div()
                .text_size(px(11.))
                .text_color(style::danger())
                .child(error)
        }))
        .into_any_element()
}

/// Enter in the composer: the text goes to the conversation as `agents.send`
/// sends a prompt, and the line clears; or the reason it cannot shows.
fn send(view: &mut PluginView, path: &str, input: &Entity<Input>, cx: &mut Context<PluginView>) {
    let key = composer_key(path);
    let Some(session) = view
        .state
        .get(&key)
        .and_then(|s| s.downcast_ref::<Composer>())
        .map(|c| c.session)
    else {
        return;
    };
    let text = input.read(cx).content.trim().to_owned();
    if text.is_empty() {
        return;
    }
    let Some(conversation) = found(view, session) else {
        return;
    };
    if conversation.read(cx).responding() {
        return;
    }
    let result = if text.len() > MAX_PROMPT {
        Err(format!("A follow-up is at most {} KiB", MAX_PROMPT / 1024))
    } else {
        socode_core::app_access::prompt(&json!({ "prompt": text }))
    }
    .and_then(|prompt| conversation.update(cx, |chat, cx| chat.plugin_view_send(prompt, cx)));
    if result.is_ok() {
        input.update(cx, |input, cx| input.set_text(String::new(), cx));
    }
    if let Some(state) = view
        .state
        .get_mut(&key)
        .and_then(|s| s.downcast_mut::<Composer>())
    {
        state.error = result.err();
    }
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_put_archived_and_waiting_first() {
        assert_eq!(Status::of(true, true, true, true), Status::Archived);
        assert_eq!(Status::of(false, true, true, false), Status::Waiting);
        assert_eq!(Status::of(false, false, true, true), Status::Running);
        assert_eq!(Status::of(false, false, false, true), Status::Failed);
        assert_eq!(Status::of(false, false, false, false), Status::Idle);
        assert_eq!(Status::Waiting.label(), "Waiting for approval");
        assert_eq!(Status::Idle.label(), "Idle");
    }

    #[test]
    fn sessions_are_strings_or_numbers() {
        let node = |session: Value| Node {
            kind: "AgentView".into(),
            key: "a".into(),
            props: [("session".to_owned(), session)].into_iter().collect(),
            children: Vec::new(),
        };
        assert_eq!(session_of(&node(json!("12"))), Some(12));
        assert_eq!(session_of(&node(json!(7))), Some(7));
        assert_eq!(session_of(&node(json!("chat"))), None);
    }
}
