//! `/mcp`: the MCP servers of this project, the way Claude Code's `/mcp`
//! shows them in its terminal. A searchable list grouped by where each
//! server comes from opens a server's details, and from there its tools,
//! a reconnect, signing in, turning it off for this project, or mentioning
//! it in the message.
use crate::{
    everywhere::{hint, keycap},
    input::{self, Input},
    modal,
    theme::*,
};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, Role,
    ScrollHandle, Subscription, Task, Window, div, prelude::*, px, rgb,
};
use socode_core::mcp::{Health, McpConnection, ServerStatus};
use socode_core::provider::Kind;
use std::time::Duration;

pub(crate) enum McpPanelEvent {
    Close,
    /// Mention the server in the message being written.
    Mention(McpConnection),
    /// Sign in to the server; the panel has closed.
    SignIn(McpConnection),
}

#[derive(Clone, Debug)]
pub(crate) struct Server {
    pub(crate) connection: McpConnection,
    pub(crate) status: Option<ServerStatus>,
    group: (u8, String),
    /// Turned off for this project in `~/.claude.json`.
    pub(crate) disabled_here: bool,
}

impl Server {
    fn key(&self) -> (String, String) {
        (
            self.connection.provider.clone(),
            self.connection.name.clone(),
        )
    }
    fn needs_sign_in(&self) -> bool {
        self.status.as_ref().is_some_and(|status| {
            status.health == Health::NeedsAuthentication && status.can_sign_in()
        })
    }
    fn connected(&self) -> bool {
        !self.disabled_here
            && self
                .status
                .as_ref()
                .is_some_and(|status| status.health == Health::Connected)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    ViewTools,
    SignIn,
    Reconnect,
    Disable,
    Enable,
    Mention,
    Back,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Action::ViewTools => "View tools",
            Action::SignIn => "Sign in",
            Action::Reconnect => "Reconnect",
            Action::Disable => "Disable in this project",
            Action::Enable => "Enable in this project",
            Action::Mention => "Mention in message",
            Action::Back => "Back",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Screen {
    List,
    Detail((String, String)),
    Tools((String, String)),
}

pub(crate) struct McpPanel {
    cwd: String,
    provider: Kind,
    search: Entity<Input>,
    focus: FocusHandle,
    configured: Vec<McpConnection>,
    status: Vec<ServerStatus>,
    disabled: Vec<String>,
    pub(crate) servers: Vec<Server>,
    /// Indexes into `servers` that match the search, in display order.
    pub(crate) visible: Vec<usize>,
    pub(crate) screen: Screen,
    pub(crate) active: usize,
    discovering: bool,
    checking: bool,
    busy: Option<&'static str>,
    notice: Option<(String, bool)>,
    generation: usize,
    scroll: ScrollHandle,
    _tasks: Vec<Task<()>>,
    _changed: Subscription,
}

impl EventEmitter<McpPanelEvent> for McpPanel {}
impl Focusable for McpPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.screen {
            Screen::List => self.search.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

fn green() -> Hsla {
    rgb(0x4ade80).into()
}
fn amber() -> Hsla {
    rgb(0xfbbf24).into()
}
fn red() -> Hsla {
    rgb(0xf87171).into()
}

impl McpPanel {
    pub(crate) fn new(
        cwd: String,
        provider: Kind,
        configured: Option<Vec<McpConnection>>,
        status: Vec<ServerStatus>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| Input::command_field("Search MCP servers", "Search servers…", cx));
        let changed = cx.subscribe(&search, |this, _, _: &input::Changed, cx| {
            this.active = 0;
            this.filter(cx);
            cx.notify();
        });
        let mut this = Self {
            disabled: if provider == Kind::Claude {
                socode_core::mcp::claude_disabled_servers(&cwd)
            } else {
                Vec::new()
            },
            cwd,
            provider,
            search,
            focus: cx.focus_handle(),
            discovering: configured.is_none(),
            configured: configured.unwrap_or_default(),
            status,
            checking: false,
            servers: Vec::new(),
            visible: Vec::new(),
            screen: Screen::List,
            active: 0,
            busy: None,
            notice: None,
            generation: 0,
            scroll: ScrollHandle::new(),
            _tasks: Vec::new(),
            _changed: changed,
        };
        this.rebuild(cx);
        if this.discovering {
            this.discover(cx);
        }
        if this.status.is_empty() {
            this.check(false, cx);
        }
        this
    }

    /// For tests: the panel without reading configuration or running
    /// `claude mcp list`.
    #[cfg(test)]
    pub(crate) fn offline(
        provider: Kind,
        configured: Vec<McpConnection>,
        status: Vec<ServerStatus>,
        disabled: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| Input::command_field("Search MCP servers", "Search servers…", cx));
        let changed = cx.subscribe(&search, |this, _, _: &input::Changed, cx| {
            this.active = 0;
            this.filter(cx);
            cx.notify();
        });
        let mut this = Self {
            cwd: "/not-a-real-project".into(),
            provider,
            search,
            focus: cx.focus_handle(),
            configured,
            status,
            disabled,
            servers: Vec::new(),
            visible: Vec::new(),
            screen: Screen::List,
            active: 0,
            discovering: false,
            checking: false,
            busy: None,
            notice: None,
            generation: 0,
            scroll: ScrollHandle::new(),
            _tasks: Vec::new(),
            _changed: changed,
        };
        this.rebuild(cx);
        this
    }

    fn discover(&mut self, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        let work = cx
            .background_executor()
            .spawn(async move { socode_core::mcp::mcp_discover(cwd).unwrap_or_default() });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.discovering = false;
                this.configured = found;
                this.rebuild(cx);
                cx.notify();
            });
        }));
    }

    /// Reads Claude Code's view of its servers; `fresh` skips the cache,
    /// after a reconnect or a change of what is enabled.
    fn check(&mut self, fresh: bool, cx: &mut Context<Self>) {
        if self.provider != Kind::Claude {
            return;
        }
        if !fresh
            && let Some(status) =
                socode_core::mcp::cached_claude_status(&self.cwd, Duration::from_secs(300))
        {
            self.status = status;
            self.rebuild(cx);
            return;
        }
        self.checking = true;
        self.generation += 1;
        let generation = self.generation;
        let cwd = self.cwd.clone();
        let work = cx
            .background_executor()
            .spawn(async move { socode_core::mcp::claude_status(&cwd) });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.checking = false;
                match result {
                    Ok(status) => {
                        this.status = status;
                        if this.busy.take() == Some("reconnect") {
                            this.notice = Some(("Reconnected.".into(), false));
                        }
                    }
                    Err(error) => {
                        this.busy = None;
                        this.notice = Some((error, true));
                    }
                }
                this.rebuild(cx);
                cx.notify();
            });
        }));
    }

    /// The servers of this provider: its configuration files, plus what
    /// only Claude Code's status names (claude.ai connectors, plugins).
    fn rebuild(&mut self, cx: &App) {
        let provider = self.provider.id();
        let mut servers: Vec<Server> = self
            .configured
            .iter()
            .filter(|connection| connection.provider == provider)
            .map(|connection| Server {
                connection: connection.clone(),
                status: (provider == "claude")
                    .then(|| self.status.iter().find(|s| s.name == connection.name))
                    .flatten()
                    .cloned(),
                group: group_of(&connection.scope, ""),
                disabled_here: self.disabled.contains(&connection.name),
            })
            .collect();
        if provider == "claude" {
            for status in &self.status {
                if servers.iter().any(|s| s.connection.name == status.name) {
                    continue;
                }
                servers.push(Server {
                    connection: McpConnection {
                        provider: "claude".into(),
                        name: status.name.clone(),
                        scope: if status.source.is_empty() {
                            "local".into()
                        } else {
                            status.source.clone()
                        },
                        config_path: String::new(),
                        transport: status.transport.clone(),
                        enabled: status.health != Health::Disabled,
                    },
                    status: Some(status.clone()),
                    group: group_of("", &status.source),
                    disabled_here: self.disabled.contains(&status.name),
                });
            }
        }
        servers.sort_by(|a, b| {
            a.group.0.cmp(&b.group.0).then_with(|| {
                a.connection
                    .name
                    .to_lowercase()
                    .cmp(&b.connection.name.to_lowercase())
            })
        });
        self.servers = servers;
        self.filter(cx);
    }

    fn filter(&mut self, cx: &App) {
        let query = self.search.read(cx).content.trim().to_owned();
        let mut ranked: Vec<(i64, usize)> = self
            .servers
            .iter()
            .enumerate()
            .filter_map(|(ix, server)| {
                if query.is_empty() {
                    return Some((0, ix));
                }
                socode_core::composer::score(&query, &server.connection.name).map(|s| (s, ix))
            })
            .collect();
        if !query.is_empty() {
            ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        self.visible = ranked.into_iter().map(|(_, ix)| ix).collect();
        self.active = self.active.min(self.visible.len().saturating_sub(1));
    }

    fn grouped(&self, cx: &App) -> bool {
        self.search.read(cx).content.trim().is_empty()
    }

    pub(crate) fn server(&self, key: &(String, String)) -> Option<&Server> {
        self.servers.iter().find(|server| &server.key() == key)
    }

    fn current(&self) -> Option<&Server> {
        match &self.screen {
            Screen::Detail(key) | Screen::Tools(key) => self.server(key),
            Screen::List => None,
        }
    }

    pub(crate) fn actions(&self, server: &Server) -> Vec<Action> {
        if self.provider != Kind::Claude || server.connection.provider != "claude" {
            return vec![Action::Mention, Action::Back];
        }
        if server.disabled_here {
            return vec![Action::Enable, Action::Back];
        }
        if server.needs_sign_in() {
            return vec![Action::SignIn, Action::Disable, Action::Back];
        }
        if server.connected() {
            return vec![
                Action::ViewTools,
                Action::Reconnect,
                Action::Disable,
                Action::Mention,
                Action::Back,
            ];
        }
        vec![
            Action::Reconnect,
            Action::Disable,
            Action::Mention,
            Action::Back,
        ]
    }

    /// The tools `server` offered the last Claude Code session here.
    fn tools(&self, server: &Server) -> Option<Vec<String>> {
        if server.connection.provider != "claude" {
            return None;
        }
        socode_core::mcp::session_tools(&self.cwd, &server.connection.name)
    }

    fn state(&self, server: &Server) -> (&'static str, String, Hsla) {
        if server.disabled_here {
            return ("○", "disabled".into(), content(0.4));
        }
        if !server.connection.enabled {
            return ("○", "disabled in configuration".into(), content(0.4));
        }
        match &server.status {
            Some(status) => match status.health {
                Health::Connected => ("✔", "connected".into(), green()),
                Health::NeedsAuthentication => ("⚠", "needs sign-in".into(), amber()),
                Health::Failed => ("✘", "failed".into(), red()),
                Health::PendingApproval => ("⏸", "pending approval".into(), amber()),
                Health::Disabled => ("○", "disabled".into(), content(0.4)),
                Health::Unknown => ("·", "configured".into(), content(0.5)),
            },
            None if self.checking => ("…", "checking".into(), content(0.4)),
            None => ("·", "configured".into(), content(0.5)),
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = match &self.screen {
            Screen::List => self.visible.len(),
            Screen::Detail(_) => self.current().map_or(0, |s| self.actions(s).len()),
            Screen::Tools(_) => return,
        };
        if len > 0 {
            self.active = (self.active as isize + delta).rem_euclid(len as isize) as usize;
            if self.screen == Screen::List {
                self.scroll.scroll_to_item(self.row_child(self.active, cx));
            }
            cx.notify();
        }
    }

    /// The scroll child of visible row `ix`, counting the group headings.
    fn row_child(&self, ix: usize, cx: &App) -> usize {
        if !self.grouped(cx) {
            return ix;
        }
        let headings = (0..=ix.min(self.visible.len().saturating_sub(1)))
            .filter(|&i| {
                i == 0
                    || self.servers[self.visible[i - 1]].group
                        != self.servers[self.visible[i]].group
            })
            .count();
        ix + headings
    }

    pub(crate) fn open(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.visible.get(ix).map(|&i| &self.servers[i]) else {
            return;
        };
        self.screen = Screen::Detail(server.key());
        self.active = 0;
        self.notice = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.screen.clone() {
            Screen::List => cx.emit(McpPanelEvent::Close),
            Screen::Detail(key) => {
                self.screen = Screen::List;
                self.notice = None;
                self.active = self
                    .visible
                    .iter()
                    .position(|&i| self.servers[i].key() == key)
                    .unwrap_or(0);
                window.focus(&self.search.focus_handle(cx), cx);
            }
            Screen::Tools(key) => {
                self.screen = Screen::Detail(key);
                self.active = 0;
            }
        }
        cx.notify();
    }

    pub(crate) fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.current().cloned() else {
            return;
        };
        if self.busy.is_some() && action != Action::Back {
            return;
        }
        match action {
            Action::Back => self.back(window, cx),
            Action::ViewTools => {
                self.screen = Screen::Tools(server.key());
                self.active = 0;
            }
            Action::Mention => cx.emit(McpPanelEvent::Mention(server.connection)),
            Action::SignIn => cx.emit(McpPanelEvent::SignIn(server.connection)),
            Action::Reconnect => {
                self.busy = Some("reconnect");
                self.notice = None;
                socode_core::mcp::forget_status();
                socode_core::provider::reload_mcp_servers(Kind::Claude);
                self.check(true, cx);
            }
            Action::Disable | Action::Enable => {
                let disable = action == Action::Disable;
                self.busy = Some("toggle");
                self.notice = None;
                let cwd = self.cwd.clone();
                let name = server.connection.name.clone();
                let work = cx.background_executor().spawn(async move {
                    socode_core::mcp::set_claude_server_disabled(&cwd, &name, disable)
                });
                self._tasks.push(cx.spawn(async move |this, cx| {
                    let result = work.await;
                    let _ = this.update(cx, |this, cx| {
                        this.busy = None;
                        match result {
                            Ok(()) => {
                                this.disabled.retain(|n| n != &server.connection.name);
                                if disable {
                                    this.disabled.push(server.connection.name.clone());
                                }
                                this.notice = Some((
                                    if disable {
                                        "Disabled in this project. New turns start without it."
                                    } else {
                                        "Enabled in this project. New turns connect to it."
                                    }
                                    .into(),
                                    false,
                                ));
                                this.active = 0;
                                socode_core::mcp::forget_status();
                                socode_core::provider::reload_mcp_servers(Kind::Claude);
                                this.rebuild(cx);
                                this.check(true, cx);
                            }
                            Err(error) => this.notice = Some((error, true)),
                        }
                        cx.notify();
                    });
                }));
            }
        }
        cx.notify();
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.screen {
            Screen::List => self.open(self.active, window, cx),
            Screen::Detail(_) => {
                if let Some(action) = self
                    .current()
                    .and_then(|server| self.actions(server).get(self.active).copied())
                {
                    self.run(action, window, cx);
                }
            }
            Screen::Tools(_) => {}
        }
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let grouped = self.grouped(cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        for (ix, &server_ix) in self.visible.iter().enumerate() {
            let server = &self.servers[server_ix];
            if grouped && (ix == 0 || self.servers[self.visible[ix - 1]].group != server.group) {
                rows.push(
                    div()
                        .px(px(10.))
                        .pt(px(if ix == 0 { 4. } else { 12. }))
                        .pb(px(4.))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(content(0.42))
                        .child(server.group.1.clone())
                        .into_any_element(),
                );
            }
            let (mark, state, color) = self.state(server);
            let tools = server
                .connected()
                .then(|| self.tools(server))
                .flatten()
                .filter(|tools| !tools.is_empty())
                .map(|tools| tool_count(tools.len()));
            let selected = ix == self.active;
            rows.push(
                div()
                    .id(("mcp-panel-row", ix))
                    .role(Role::ListItem)
                    .aria_label(server.connection.name.clone())
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .bg(if selected { content(0.1) } else { content(0.) })
                    .hover(|s| s.bg(content(0.07)))
                    .child(
                        div()
                            .w(px(14.))
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(color)
                            .child(mark),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(content(0.92))
                            .child(server.connection.name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(if server.connected() {
                                content(0.5)
                            } else {
                                color
                            })
                            .child(tools.unwrap_or(state)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.open(ix, window, cx)))
                    .into_any_element(),
            );
        }
        let loading = self.loading();
        let empty = if loading {
            None
        } else if self.servers.is_empty() {
            Some(format!(
                "No MCP servers are configured for {}.",
                self.provider.label()
            ))
        } else if self.visible.is_empty() {
            Some("No server matches.".to_owned())
        } else {
            None
        };
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .h(px(54.))
                    .flex_shrink_0()
                    .px(px(18.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(content(0.07))
                    .child(icon("search", 16.).text_color(content(0.45)))
                    .child(div().flex_1().min_w_0().child(self.search.clone()))
                    .when(self.checking || self.discovering, |d| {
                        d.child(
                            div()
                                .text_color(content(0.45))
                                .child(crate::right_panel::spinner(
                                    "mcp-panel-checking",
                                    "loader",
                                    13.,
                                )),
                        )
                    })
                    .child(keycap("esc")),
            )
            .child(
                div()
                    .px(px(18.))
                    .pt(px(10.))
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("MCP servers"),
                    )
                    .child(div().text_size(px(12.)).text_color(content(0.45)).child(
                        match self.servers.len() {
                            _ if loading => "Loading…".to_owned(),
                            1 => "1 server".to_owned(),
                            n => format!("{n} servers"),
                        },
                    )),
            )
            .child(
                div()
                    .id("mcp-panel-list")
                    .debug_selector(|| "mcp-panel-list".into())
                    .role(Role::ListBox)
                    .aria_label("MCP servers")
                    .max_h(px(380.))
                    .px(px(8.))
                    .py(px(6.))
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows)
                    .when(loading, |d| d.child(self.loading_view()))
                    .when_some(empty, |d, text| {
                        d.child(
                            div()
                                .px(px(10.))
                                .py(px(18.))
                                .text_size(px(13.))
                                .text_color(content(0.5))
                                .child(text),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Whether the list is still waiting for its first servers: the
    /// configuration is being read, or Claude Code is being asked and
    /// nothing is known yet.
    pub(crate) fn loading(&self) -> bool {
        self.discovering || (self.checking && self.servers.is_empty())
    }

    /// What the list shows until its servers arrive: a spinner with what is
    /// happening, over pulsing placeholder rows shaped like the real ones.
    fn loading_view(&self) -> AnyElement {
        let detail = if self.discovering {
            "Reading the project's MCP configuration."
        } else {
            "Asking Claude Code for each server's status. This can take a few seconds."
        };
        let placeholders = [(118., 64.), (152., 52.), (96., 70.), (134., 58.)];
        div()
            .id("mcp-panel-loading")
            .debug_selector(|| "mcp-panel-loading".into())
            .role(Role::Status)
            .aria_label("Loading MCP servers")
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(10.))
                    .pt(px(10.))
                    .pb(px(12.))
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .child(div().pt(px(1.)).text_color(content(0.55)).child(
                        crate::right_panel::spinner("mcp-panel-loading-spinner", "loader", 15.),
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(content(0.85))
                                    .child("Loading MCP servers…"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(content(0.45))
                                    .child(detail),
                            ),
                    ),
            )
            .child(crate::pulse::looping(
                "mcp-panel-loading-rows",
                Duration::from_millis(1400),
                crate::pulse::Rate::Half,
                move |phase| {
                    // A soft breath between faint and a little brighter.
                    let wave = 0.5 - 0.5 * (phase * std::f32::consts::TAU).cos();
                    let fill = content(0.05 + 0.04 * wave);
                    div()
                        .flex()
                        .flex_col()
                        .children(placeholders.into_iter().map(move |(name, state)| {
                            div()
                                .px(px(10.))
                                .py(px(9.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(div().size(px(10.)).rounded_full().bg(fill))
                                .child(div().w(px(name)).h(px(10.)).rounded(px(4.)).bg(fill))
                                .child(div().flex_1())
                                .child(div().w(px(state)).h(px(10.)).rounded(px(4.)).bg(fill))
                        }))
                },
            ))
            .into_any_element()
    }

    fn detail(&self, server: &Server, cx: &mut Context<Self>) -> AnyElement {
        let (mark, state, color) = self.state(server);
        let status = server.status.as_ref();
        let tools = self.tools(server);
        let mut facts: Vec<(&'static str, String)> = vec![(
            "Status",
            match status.filter(|s| !s.detail.is_empty()) {
                Some(s) => format!("{mark} {state} — {}", s.detail),
                None => format!("{mark} {state}"),
            },
        )];
        if let Some(target) = status.map(|s| s.target.clone()).filter(|t| !t.is_empty()) {
            facts.push(("Command", target));
        }
        let transport = status
            .map(|s| s.transport.clone())
            .unwrap_or_else(|| server.connection.transport.clone());
        if !transport.is_empty() {
            facts.push(("Transport", transport));
        }
        facts.push(("Scope", server.group.1.clone()));
        if !server.connection.config_path.is_empty() {
            facts.push(("Config location", server.connection.config_path.clone()));
        }
        if server.connected() {
            facts.push((
                "Capabilities",
                match &tools {
                    Some(tools) => tool_count(tools.len()),
                    None => "Listed after this project's next Claude turn".into(),
                },
            ));
        }
        let actions = self.actions(server);
        div()
            .flex()
            .flex_col()
            .px(px(20.))
            .py(px(18.))
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(modal::title(server.connection.name.clone()))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(content(0.45))
                            .child("MCP server"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .children(facts.into_iter().map(|(label, value)| {
                        div()
                            .flex()
                            .gap(px(12.))
                            .text_size(px(12.5))
                            .child(
                                div()
                                    .w(px(120.))
                                    .flex_shrink_0()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.55))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(if label == "Status" {
                                        color
                                    } else {
                                        content(0.85)
                                    })
                                    .when(label == "Command" || label == "Config location", |d| {
                                        d.font_family(crate::fonts::mono()).text_size(px(11.5))
                                    })
                                    .child(value),
                            )
                    })),
            )
            .child(
                div()
                    .id("mcp-panel-actions")
                    .role(Role::List)
                    .aria_label("Actions")
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .children(actions.into_iter().enumerate().map(|(ix, action)| {
                        let selected = ix == self.active;
                        div()
                            .id(("mcp-panel-action", ix))
                            .role(Role::Button)
                            .aria_label(action.label())
                            .px(px(10.))
                            .py(px(5.))
                            .rounded(px(7.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .text_size(px(13.))
                            .bg(if selected { content(0.1) } else { content(0.) })
                            .hover(|s| s.bg(content(0.07)))
                            .text_color(if action == Action::Disable {
                                modal::danger(1.)
                            } else {
                                content(if selected { 1. } else { 0.75 })
                            })
                            .child(
                                div()
                                    .w(px(10.))
                                    .text_color(accent_color())
                                    .child(if selected { "›" } else { "" }),
                            )
                            .child(action.label())
                            .on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.run(action, window, cx)
                                }),
                            )
                    })),
            )
            .when_some(self.busy, |d, busy| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(content(0.55))
                        .child(icon("loader", 13.))
                        .child(if busy == "reconnect" {
                            "Reconnecting…"
                        } else {
                            "Saving…"
                        }),
                )
            })
            .when_some(self.notice.clone(), |d, (text, error)| {
                d.child(
                    div()
                        .id("mcp-panel-notice")
                        .role(if error { Role::Alert } else { Role::Status })
                        .text_size(px(12.))
                        .text_color(if error { red() } else { green() })
                        .child(text),
                )
            })
            .into_any_element()
    }

    fn tools_screen(&self, server: &Server) -> AnyElement {
        let tools = self.tools(server).unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .px(px(20.))
            .py(px(18.))
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(modal::title(format!("{} · tools", server.connection.name)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(content(0.45))
                            .child(tool_count(tools.len())),
                    ),
            )
            .child(
                div()
                    .id("mcp-panel-tools")
                    .role(Role::List)
                    .aria_label("Tools")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(tools.into_iter().map(|tool| {
                        div()
                            .px(px(10.))
                            .py(px(3.))
                            .font_family(crate::fonts::mono())
                            .text_size(px(12.))
                            .text_color(content(0.85))
                            .child(tool)
                    }))
                    .when(
                        self.tools(server).is_some_and(|tools| tools.is_empty()),
                        |d| {
                            d.child(
                                div()
                                    .px(px(10.))
                                    .text_size(px(12.))
                                    .text_color(content(0.5))
                                    .child("The last session here listed no tools for it."),
                            )
                        },
                    ),
            )
            .into_any_element()
    }
}

fn tool_count(n: usize) -> String {
    match n {
        1 => "1 tool".into(),
        n => format!("{n} tools"),
    }
}

/// Claude Code's `/mcp` sections, in its order.
fn group_of(scope: &str, source: &str) -> (u8, String) {
    match (scope, source) {
        (_, "claude.ai") => (3, "claude.ai".into()),
        (_, "plugin") => (4, "Plugin MCPs".into()),
        ("local", _) => (0, "Local MCPs (this project, private)".into()),
        ("project", _) => (1, "Project MCPs (.mcp.json)".into()),
        ("user", _) => (2, "User MCPs (~/.claude.json)".into()),
        ("", _) => (5, "Other MCPs".into()),
        (scope, _) => (5, format!("{} MCPs", capitalize(scope))),
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

impl Render for McpPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.current().cloned() {
            Some(server) if matches!(self.screen, Screen::Tools(_)) => self.tools_screen(&server),
            Some(server) => self.detail(&server, cx),
            None => self.list(cx),
        };
        let footer: Vec<gpui::Div> = match self.screen {
            Screen::List => vec![
                hint(&["↑", "↓"], "Navigate"),
                hint(&["↵"], "Open"),
                hint(&["esc"], "Close"),
            ],
            Screen::Detail(_) => vec![
                hint(&["↑", "↓"], "Navigate"),
                hint(&["↵"], "Select"),
                hint(&["esc"], "Back"),
            ],
            Screen::Tools(_) => vec![hint(&["esc"], "Back")],
        };
        let card = modal::card().w(px(640.)).child(
            div().relative().flex().flex_col().child(body).child(
                div()
                    .h(px(34.))
                    .flex_shrink_0()
                    .px(px(14.))
                    .border_t_1()
                    .border_color(content(0.07))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .text_size(px(11.))
                    .text_color(content(0.45))
                    .children(footer),
            ),
        );
        let entity = cx.weak_entity();
        div()
            .id("mcp-panel")
            .debug_selector(|| "mcp-panel".into())
            .role(Role::Dialog)
            .aria_label("MCP servers")
            .absolute()
            .inset_0()
            .track_focus(&self.focus)
            .key_context("McpPanel")
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let composing = this.screen == Screen::List && this.search.read(cx).is_composing();
                if composing {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "escape" => this.back(window, cx),
                    "up" => this.step(-1, cx),
                    "down" => this.step(1, cx),
                    "enter" => this.enter(window, cx),
                    "backspace" if this.screen != Screen::List => this.back(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            // The search field's own bindings match before key listeners.
            .capture_action(cx.listener(|this, _: &input::Up, _, cx| {
                this.step(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Down, _, cx| {
                this.step(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Submit, window, cx| {
                this.enter(window, cx);
                cx.stop_propagation();
            }))
            .on_action(
                cx.listener(|this, _: &crate::shell::DismissMenu, window, cx| {
                    this.back(window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_action(cx.listener(|this, _: &crate::popover::Cancel, window, cx| {
                this.back(window, cx);
                cx.stop_propagation();
            }))
            // Tab would leave the field for the window behind.
            .on_action(cx.listener(|_, _: &crate::shell::FocusNext, _, cx| cx.stop_propagation()))
            .on_action(
                cx.listener(|_, _: &crate::shell::FocusPrevious, _, cx| cx.stop_propagation()),
            )
            .child(modal::overlay("mcp-panel", card, move |_, cx| {
                let _ = entity.update(cx, |_, cx| cx.emit(McpPanelEvent::Close));
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    fn status(name: &str, source: &str, health: Health) -> ServerStatus {
        ServerStatus {
            name: name.into(),
            transport: if source == "claude.ai" {
                "claude.ai".into()
            } else {
                "http".into()
            },
            source: source.into(),
            health,
            detail: String::new(),
            target: format!("https://{}.example/mcp", name.replace(' ', "-")),
        }
    }

    fn panel(cx: &mut TestAppContext) -> (Entity<McpPanel>, &mut VisualTestContext) {
        cx.update(|cx| {
            input::bind(cx);
            crate::popover::bind(cx);
        });
        let (panel, cx) = cx.add_window_view(|_, cx| {
            McpPanel::offline(
                Kind::Claude,
                vec![McpConnection {
                    provider: "claude".into(),
                    name: "recraft".into(),
                    scope: "user".into(),
                    config_path: "/home/.claude.json".into(),
                    transport: "stdio".into(),
                    enabled: true,
                }],
                vec![
                    status("recraft", "", Health::Connected),
                    status("claude.ai Canva", "claude.ai", Health::NeedsAuthentication),
                    status(
                        "plugin:stripe:stripe",
                        "plugin",
                        Health::NeedsAuthentication,
                    ),
                    status("claude.ai Notion", "claude.ai", Health::Connected),
                ],
                vec!["claude.ai Notion".into()],
                cx,
            )
        });
        panel.update_in(cx, |panel, window, cx| {
            window.focus(&panel.search.focus_handle(cx), cx)
        });
        (panel, cx)
    }

    fn names(panel: &McpPanel) -> Vec<&str> {
        panel
            .visible
            .iter()
            .map(|&i| panel.servers[i].connection.name.as_str())
            .collect()
    }

    #[gpui::test]
    fn lists_servers_by_source_and_filters_as_you_type(cx: &mut TestAppContext) {
        let (panel, cx) = panel(cx);
        panel.update(cx, |panel, _| {
            assert_eq!(
                names(panel),
                [
                    "recraft",
                    "claude.ai Canva",
                    "claude.ai Notion",
                    "plugin:stripe:stripe"
                ]
            );
            assert_eq!(panel.servers[0].group.1, "User MCPs (~/.claude.json)");
            assert!(panel.servers[2].disabled_here);
        });
        cx.simulate_input("rec");
        panel.update(cx, |panel, _| {
            assert_eq!(names(panel), ["recraft"]);
            assert_eq!(panel.screen, Screen::List);
        });
    }

    #[gpui::test]
    fn shows_a_loading_view_until_the_servers_arrive(cx: &mut TestAppContext) {
        let (panel, cx) = panel(cx);
        cx.refresh().unwrap();
        assert!(cx.debug_bounds("mcp-panel-loading").is_none());
        // As when /mcp opens before the configuration has been read.
        panel.update(cx, |panel, cx| {
            panel.discovering = true;
            panel.servers.clear();
            panel.visible.clear();
            cx.notify();
        });
        cx.refresh().unwrap();
        panel.update(cx, |panel, _| assert!(panel.loading()));
        assert!(cx.debug_bounds("mcp-panel-loading").is_some());
        // Claude Code still being asked, with nothing configured known yet.
        panel.update(cx, |panel, cx| {
            panel.discovering = false;
            panel.checking = true;
            cx.notify();
        });
        cx.refresh().unwrap();
        assert!(cx.debug_bounds("mcp-panel-loading").is_some());
        // Its answer replaces the loading view with the list.
        panel.update(cx, |panel, cx| {
            panel.checking = false;
            panel.rebuild(cx);
            cx.notify();
        });
        cx.refresh().unwrap();
        panel.update(cx, |panel, _| {
            assert!(!panel.loading());
            assert!(!panel.servers.is_empty());
        });
        assert!(cx.debug_bounds("mcp-panel-loading").is_none());
    }

    #[gpui::test]
    fn enter_opens_details_and_escape_steps_back(cx: &mut TestAppContext) {
        let (panel, cx) = panel(cx);
        cx.simulate_keystrokes("enter");
        let key = ("claude".to_owned(), "recraft".to_owned());
        panel.update(cx, |panel, _| {
            assert_eq!(panel.screen, Screen::Detail(key.clone()));
            let server = panel.server(&key).unwrap();
            assert_eq!(
                panel.actions(server),
                [
                    Action::ViewTools,
                    Action::Reconnect,
                    Action::Disable,
                    Action::Mention,
                    Action::Back
                ]
            );
        });
        cx.simulate_keystrokes("enter");
        panel.update(cx, |panel, _| {
            assert_eq!(panel.screen, Screen::Tools(key.clone()))
        });
        cx.simulate_keystrokes("escape escape");
        panel.update(cx, |panel, _| assert_eq!(panel.screen, Screen::List));
    }

    #[gpui::test]
    fn a_server_needing_sign_in_offers_sign_in_and_mention_emits(cx: &mut TestAppContext) {
        let (panel, cx) = panel(cx);
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&panel, move |_, event: &McpPanelEvent, _| {
                seen.borrow_mut().push(match event {
                    McpPanelEvent::Close => "close".to_owned(),
                    McpPanelEvent::Mention(server) => format!("mention {}", server.name),
                    McpPanelEvent::SignIn(server) => format!("sign in {}", server.name),
                });
            })
            .detach();
        });
        cx.simulate_keystrokes("down enter");
        panel.update(cx, |panel, _| {
            let server = panel.current().unwrap();
            assert_eq!(server.connection.name, "claude.ai Canva");
            assert_eq!(
                panel.actions(server),
                [Action::SignIn, Action::Disable, Action::Back]
            );
        });
        cx.simulate_keystrokes("enter");
        // Back to recraft: View tools, Reconnect, Disable, Mention.
        cx.simulate_keystrokes("escape up enter down down down enter");
        // A disabled server only offers to turn it back on.
        panel.update(cx, |panel, _| {
            let notion = panel
                .server(&("claude".into(), "claude.ai Notion".into()))
                .unwrap();
            assert_eq!(panel.actions(notion), [Action::Enable, Action::Back]);
        });
        assert_eq!(
            *events.borrow(),
            ["sign in claude.ai Canva", "mention recraft"]
        );
    }
}
