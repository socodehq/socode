//! Where the sidebar, tool views, and corner buttons sit, and drag-and-drop to
//! arrange them.
//!
//! `PanelPlaces` and `WindowColumns` are plain types without GPUI so the
//! placement, fallback, persistence and column geometry can be tested on their
//! own. The shell asks them; nothing else decides where a tool or button lives.
//!
//! There are three hosts for tools and the sidebar's sections:
//! `ToolHost::Sidebar` (inside the project rail on whichever side of the window
//! the sidebar sits), `ToolHost::Panel` (the right-hand tool panel) and
//! `ToolHost::Column` (a column at the workspace's left, there only while it
//! holds something, without an icon bar of its own).
//!
//! A section (Sessions, Chats, Pinned, Groups, Projects) is in the panel or
//! the column when its key is in that host's order, and otherwise in the
//! sidebar, where its place is fixed: the Sessions button of the compact rail,
//! and the headings of the open one's list. The sidebar's apps (Inbox, Notes,
//! Database, …) are placed the same way. Callers pass the sections that have rows with the registered
//! feature tabs (`active_extras`), so one without rows has no tab but keeps
//! its place.
use crate::right_panel::{ExtraTab, RightTab, WIDTH_DEFAULT, WIDTH_MAX, WIDTH_MIN};
use crate::workspace::AppView;
use serde::{Deserialize, Serialize};

pub(crate) const TOOL_FILES: &str = "files";
pub(crate) const TOOL_GRAPH: &str = "graph";
pub(crate) const TOOL_WORKTREES: &str = "worktrees";
pub(crate) const TOOL_CHANGES: &str = "changes";
const BUILTIN_TOOLS: [&str; 4] = [TOOL_FILES, TOOL_GRAPH, TOOL_WORKTREES, TOOL_CHANGES];

/// One part of the sidebar which can move to the tool panel or the left column
/// on its own: a heading of its list with its rows, or the session list that
/// the compact rail's Sessions button stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RailSection {
    Sessions,
    Chats,
    Pinned,
    Groups,
    Projects,
}

impl RailSection {
    pub(crate) const ALL: [Self; 5] = [
        Self::Sessions,
        Self::Chats,
        Self::Pinned,
        Self::Groups,
        Self::Projects,
    ];
    /// Those with a heading in the sidebar's list, in its order.
    pub(crate) const LISTED: [Self; 4] = [Self::Chats, Self::Pinned, Self::Groups, Self::Projects];

    /// The saved key. The prefix keeps it apart from tools and feature tabs.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Sessions => "section:sessions",
            Self::Chats => "section:chats",
            Self::Pinned => "section:pinned",
            Self::Groups => "section:groups",
            Self::Projects => "section:projects",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|section| section.key() == key)
    }

    pub(crate) fn from_tab(tab: RightTab) -> Option<Self> {
        Self::from_key(tab.key())
    }

    /// The section as a tab of the panel or the column.
    #[cfg(test)]
    pub(crate) fn tab(self) -> RightTab {
        RightTab::Extra(ExtraTab(self.key()))
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Sessions => "Sessions",
            Self::Chats => crate::chats::NAME,
            Self::Pinned => "Pinned",
            Self::Groups => "Groups",
            Self::Projects => "Projects",
        }
    }

    pub(crate) fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|section| section.label() == label)
    }

    pub(crate) fn icon(self) -> &'static str {
        match self {
            Self::Sessions => "chatting",
            Self::Chats => "chat",
            Self::Pinned => "pin",
            Self::Groups => "folder-tree",
            Self::Projects => "folder",
        }
    }

    /// The id of its tab in the panel's header.
    pub(crate) fn tab_id(self) -> &'static str {
        match self {
            Self::Sessions => "right-panel-section-sessions",
            Self::Chats => "right-panel-section-chats",
            Self::Pinned => "right-panel-section-pinned",
            Self::Groups => "right-panel-section-groups",
            Self::Projects => "right-panel-section-projects",
        }
    }
}

/// Whether `key` names a sidebar section, not a tool.
pub(crate) fn is_section(key: &str) -> bool {
    RailSection::from_key(key).is_some()
}

/// The sidebar's apps as items that move like its sections: their key here,
/// in place of the id `Preferences::sidebar_apps` has for them.
const APPS: [(&str, &str); 6] = [
    ("app:inbox", "inbox"),
    ("app:notes", "notes"),
    ("app:automations", "automations"),
    ("app:database", "database"),
    ("app:api", "api"),
    ("app:redis", "redis"),
];

/// The key of the app with this id in `Preferences::sidebar_apps`.
pub(crate) fn app_key(id: &str) -> Option<&'static str> {
    APPS.iter().find(|(_, app)| *app == id).map(|(key, _)| *key)
}

/// The app's key, for one the sidebar has.
pub(crate) fn view_key(view: AppView) -> Option<&'static str> {
    APPS.iter()
        .find(|(_, app)| AppView::from_app_id(app) == Some(view))
        .map(|(key, _)| *key)
}

/// The app a key names.
pub(crate) fn app_from_key(key: &str) -> Option<AppView> {
    let (_, app) = APPS.iter().find(|(app, _)| *app == key)?;
    AppView::from_app_id(app)
}

/// An app's icon in the rail, the bar and its tab.
pub(crate) fn app_icon(view: AppView) -> &'static str {
    match view {
        AppView::Notes => "sticky-note",
        view => view.icon(),
    }
}

/// Whether the item's own place is in the sidebar: a section or an app. It is
/// there while no host's order has it, and needs no Git, unlike the tools.
pub(crate) fn home_is_sidebar(key: &str) -> bool {
    is_section(key) || app_from_key(key).is_some()
}

/// The compact rail's Search button, which only moves within the rail.
pub(crate) const RAIL_SEARCH: &str = "search";

/// Which edge of the window holds the sidebar or a corner button cluster.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PanelSide {
    Left,
    #[default]
    Right,
}

impl PanelSide {
    pub(crate) fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// Which of the hosts currently holds a tool or a sidebar section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ToolHost {
    Sidebar,
    #[default]
    Panel,
    /// The column at the workspace's left.
    Column,
}

impl ToolHost {
    pub(crate) const ALL: [Self; 3] = [Self::Sidebar, Self::Column, Self::Panel];

    /// The menu action that moves an item here, with its label and icon.
    pub(crate) fn move_action(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Sidebar => ("move-to-sidebar", "Move to Sidebar", "sidebar"),
            Self::Column => ("move-to-column", "Move to Left Column", "panel-left"),
            Self::Panel => ("move-to-panel", "Move to Panel", "panel-right"),
        }
    }

    pub(crate) fn from_move_action(action: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|host| host.move_action().0 == action)
    }
}

/// The three buttons that start in the window's top-right corner and can each
/// be moved to either end of the title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum CornerButton {
    DiffStat,
    Search,
    PanelToggle,
}

impl CornerButton {
    pub(crate) const ALL: [Self; 3] = [Self::DiffStat, Self::Search, Self::PanelToggle];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::DiffStat => "diff-stat",
            Self::Search => "search",
            Self::PanelToggle => "panel-toggle",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        match key {
            "diff-stat" => Some(Self::DiffStat),
            "search" => Some(Self::Search),
            "panel-toggle" => Some(Self::PanelToggle),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::DiffStat => "Changes",
            Self::Search => "Search",
            Self::PanelToggle => "Toggle Panel",
        }
    }

    pub(crate) fn icon(self) -> &'static str {
        match self {
            Self::DiffStat => "git-branch",
            Self::Search => "search",
            Self::PanelToggle => "sidebar-right",
        }
    }
}

fn default_sidebar_side() -> PanelSide {
    PanelSide::Left
}

fn default_panel_width() -> f32 {
    WIDTH_DEFAULT
}

fn default_panel_tab() -> Option<String> {
    Some(TOOL_FILES.to_owned())
}

fn default_panel_order() -> Vec<String> {
    BUILTIN_TOOLS.iter().map(|s| (*s).to_owned()).collect()
}

fn default_right_buttons() -> Vec<String> {
    CornerButton::ALL
        .iter()
        .map(|b| b.key().to_owned())
        .collect()
}

/// Complete, serializable placement of the window's sidebar, tool hosts
/// (`Sidebar` and `Panel`), and title-bar corner buttons.
///
/// Unknown fields from earlier development builds (`left_*`, `terminal_bar`)
/// are ignored on load; `right_*` aliases keep prior development saves intact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PanelPlaces {
    #[serde(default = "default_sidebar_side")]
    pub sidebar: PanelSide,
    #[serde(default, alias = "right_open")]
    pub panel_open: bool,
    #[serde(default = "default_panel_width", alias = "right_width")]
    pub panel_width: f32,
    /// Selected tool key in the sidebar, or `None` when the sidebar's own
    /// Projects list is in front.
    #[serde(default)]
    pub sidebar_tab: Option<String>,
    #[serde(default = "default_panel_tab", alias = "right_tab")]
    pub panel_tab: Option<String>,
    #[serde(default)]
    pub sidebar_order: Vec<String>,
    #[serde(default = "default_panel_order", alias = "right_order")]
    pub panel_order: Vec<String>,
    /// The left column. It is drawn while it holds something that can show in
    /// the project in front.
    #[serde(default = "default_panel_width")]
    pub column_width: f32,
    #[serde(default)]
    pub column_tab: Option<String>,
    #[serde(default)]
    pub column_order: Vec<String>,
    #[serde(default)]
    pub left_buttons: Vec<String>,
    #[serde(default = "default_right_buttons")]
    pub right_buttons: Vec<String>,
    /// The compact rail's icons in the user's order. Empty until one is moved.
    #[serde(default)]
    pub rail_order: Vec<String>,
    /// Tools the user moved to the panel, so the compact rail has no second
    /// icon for them. Explorer and Changes start with one.
    #[serde(default)]
    pub rail_away: Vec<String>,
}

impl Default for PanelPlaces {
    fn default() -> Self {
        Self {
            sidebar: default_sidebar_side(),
            panel_open: false,
            panel_width: default_panel_width(),
            sidebar_tab: None,
            panel_tab: default_panel_tab(),
            sidebar_order: Vec::new(),
            panel_order: default_panel_order(),
            column_width: default_panel_width(),
            column_tab: None,
            column_order: Vec::new(),
            left_buttons: Vec::new(),
            right_buttons: default_right_buttons(),
            rail_order: Vec::new(),
            rail_away: Vec::new(),
        }
    }
}

/// Whether `key` is a built-in tool key.
pub(crate) fn is_builtin_tool(key: &str) -> bool {
    BUILTIN_TOOLS.contains(&key)
}

/// Whether `key` is a built-in tool or currently registered feature tab.
pub(crate) fn is_available_tool(key: &str, active_extras: &[&str]) -> bool {
    is_builtin_tool(key) || active_extras.contains(&key)
}

/// Whether `key` is available and not hidden by the panel strip menu (Changes
/// has no strip-menu hide toggle so it always counts as visible).
pub(crate) fn is_visible_tool(key: &str, active_extras: &[&str], hidden: &[&str]) -> bool {
    is_available_tool(key, active_extras) && (key == TOOL_CHANGES || !hidden.contains(&key))
}

/// Converts a tool key into a `RightTab` when it is built-in or matches one of
/// the currently registered feature tabs.
pub(crate) fn tab_from_key(key: &str, active_extras: &[&'static str]) -> Option<RightTab> {
    match key {
        TOOL_FILES => Some(RightTab::Files),
        TOOL_CHANGES => Some(RightTab::Changes),
        TOOL_GRAPH => Some(RightTab::Graph),
        TOOL_WORKTREES => Some(RightTab::Worktrees),
        other => active_extras
            .iter()
            .copied()
            .find(|id| *id == other)
            .map(|id| RightTab::Extra(ExtraTab(id))),
    }
}

impl PanelPlaces {
    /// Builds default placement while keeping an older saved workspace's
    /// right-panel state intact.
    pub(crate) fn from_legacy(
        panel_open: bool,
        panel_tab: RightTab,
        panel_width: f32,
        panel_tabs: &[RightTab],
        panel_strip: &[String],
    ) -> Self {
        let mut panel_order = Vec::new();
        for key in panel_strip {
            if !panel_order.contains(key) {
                panel_order.push(key.clone());
            }
        }
        for tab in RightTab::normalize(panel_tabs) {
            let key = tab.key().to_owned();
            if !panel_order.contains(&key) {
                panel_order.push(key);
            }
        }
        for builtin in BUILTIN_TOOLS {
            let key = builtin.to_owned();
            if !panel_order.contains(&key) {
                panel_order.push(key);
            }
        }
        let mut places = Self {
            panel_open,
            panel_width,
            panel_tab: Some(panel_tab.key().to_owned()),
            panel_order,
            ..Self::default()
        };
        places.normalize();
        places
    }

    /// Cleans up widths, duplicates and missing built-in entries while keeping
    /// unknown tool and button keys intact.
    pub(crate) fn normalize(&mut self) {
        self.panel_width = clamp_panel_width(self.panel_width);
        self.column_width = clamp_panel_width(self.column_width);

        // A section or an app in the sidebar has its own place there, never
        // one among the tool tabs.
        self.sidebar_order.retain(|key| !home_is_sidebar(key));

        // Deduplicate tools across the hosts; every item lives in one host.
        let mut seen_tools = Vec::new();
        for host in ToolHost::ALL {
            self.raw_order_mut(host).retain(|key| {
                if seen_tools.contains(key) {
                    false
                } else {
                    seen_tools.push(key.clone());
                    true
                }
            });
        }
        for builtin in BUILTIN_TOOLS {
            if !seen_tools.iter().any(|k| k == builtin) {
                self.panel_order.push(builtin.to_owned());
                seen_tools.push(builtin.to_owned());
            }
        }

        // Deduplicate corner buttons across both ends; keep unknown keys.
        let mut seen_buttons = Vec::new();
        self.left_buttons.retain(|key| {
            if seen_buttons.contains(key) {
                false
            } else {
                seen_buttons.push(key.clone());
                true
            }
        });
        self.right_buttons.retain(|key| {
            if seen_buttons.contains(key) {
                false
            } else {
                seen_buttons.push(key.clone());
                true
            }
        });
        for button in CornerButton::ALL {
            let key = button.key();
            if !seen_buttons.iter().any(|k| k == key) {
                self.right_buttons.push(key.to_owned());
                seen_buttons.push(key.to_owned());
            }
        }

        // Keep each host's selected key pointing at a tool that belongs to it.
        if let Some(tab) = &self.sidebar_tab
            && !self.sidebar_order.contains(tab)
        {
            self.sidebar_tab = None;
        }
        if let Some(tab) = &self.panel_tab
            && !self.panel_order.contains(tab)
        {
            self.panel_tab = None;
        }
        if let Some(tab) = &self.column_tab
            && !self.column_order.contains(tab)
        {
            self.column_tab = None;
        }
    }

    pub(crate) fn sidebar_side(&self) -> PanelSide {
        self.sidebar
    }

    /// Moves the sidebar to `side`. Returns whether its side changed.
    pub(crate) fn set_sidebar_side(&mut self, side: PanelSide) -> bool {
        if self.sidebar == side {
            return false;
        }
        self.sidebar = side;
        true
    }

    pub(crate) fn is_panel_open(&self) -> bool {
        self.panel_open
    }

    pub(crate) fn set_panel_open_raw(&mut self, open: bool) {
        self.panel_open = open;
    }

    /// Opens or closes the tool panel, refusing to open when it has no visible
    /// tools and ensuring a valid tool is selected when opening.
    pub(crate) fn set_panel_open(
        &mut self,
        open: bool,
        active_extras: &[&str],
        hidden: &[&str],
    ) -> bool {
        if open && !self.has_visible_tools(ToolHost::Panel, active_extras, hidden) {
            self.panel_open = false;
            return false;
        }
        if open {
            self.ensure_panel_selection(active_extras, hidden);
        }
        let was = self.panel_open;
        self.panel_open = open;
        was != open
    }

    pub(crate) fn panel_width(&self) -> f32 {
        self.panel_width
    }

    pub(crate) fn set_panel_width(&mut self, width: f32) {
        self.panel_width = clamp_panel_width(width);
    }

    pub(crate) fn raw_order(&self, host: ToolHost) -> &[String] {
        match host {
            ToolHost::Sidebar => &self.sidebar_order,
            ToolHost::Panel => &self.panel_order,
            ToolHost::Column => &self.column_order,
        }
    }

    fn raw_order_mut(&mut self, host: ToolHost) -> &mut Vec<String> {
        match host {
            ToolHost::Sidebar => &mut self.sidebar_order,
            ToolHost::Panel => &mut self.panel_order,
            ToolHost::Column => &mut self.column_order,
        }
    }

    pub(crate) fn selected(&self, host: ToolHost) -> Option<&str> {
        match host {
            ToolHost::Sidebar => self.sidebar_tab.as_deref(),
            ToolHost::Panel => self.panel_tab.as_deref(),
            ToolHost::Column => self.column_tab.as_deref(),
        }
    }

    fn set_selected_raw(&mut self, host: ToolHost, key: Option<String>) {
        match host {
            ToolHost::Sidebar => self.sidebar_tab = key,
            ToolHost::Panel => self.panel_tab = key,
            ToolHost::Column => self.column_tab = key,
        }
    }

    /// Closes the panel, once it is empty. The sidebar has its own list to
    /// show, and the column is there only while it holds something.
    fn close(&mut self, host: ToolHost) {
        match host {
            ToolHost::Sidebar | ToolHost::Column => {}
            ToolHost::Panel => self.panel_open = false,
        }
    }

    pub(crate) fn column_width(&self) -> f32 {
        self.column_width
    }

    pub(crate) fn set_column_width(&mut self, width: f32) {
        self.column_width = clamp_panel_width(width);
    }

    /// Returns the sidebar to its own Projects list without closing it.
    pub(crate) fn select_sidebar_list(&mut self) -> bool {
        self.sidebar_tab.take().is_some()
    }

    /// Which host currently holds `key`. A section or an app is in the sidebar
    /// until it is moved; unknown tools default to Panel.
    pub(crate) fn host_of(&self, key: &str) -> ToolHost {
        ToolHost::ALL
            .into_iter()
            .find(|host| self.raw_order(*host).iter().any(|k| k == key))
            .unwrap_or(if home_is_sidebar(key) {
                ToolHost::Sidebar
            } else {
                ToolHost::Panel
            })
    }

    /// All currently registered tools placed in `host`, in order (including
    /// Changes and hidden tabs). Used for icon bar menus and lookup.
    pub(crate) fn tools_in<'a>(&'a self, host: ToolHost, active_extras: &[&str]) -> Vec<&'a str> {
        self.raw_order(host)
            .iter()
            .map(String::as_str)
            .filter(|key| is_available_tool(key, active_extras))
            .collect()
    }

    /// Whether `host` currently has at least one visible tool (Changes counts;
    /// hidden built-in tabs do not).
    pub(crate) fn has_visible_tools(
        &self,
        host: ToolHost,
        active_extras: &[&str],
        hidden: &[&str],
    ) -> bool {
        self.raw_order(host)
            .iter()
            .any(|key| is_visible_tool(key, active_extras, hidden))
    }

    /// Visible header tabs for `host`, in order.
    ///
    /// In the panel header Changes has no tab (the diff stat opens it). In the
    /// sidebar's and the column's tab row it has one, so the user can switch
    /// back and drag it out.
    pub(crate) fn visible_tabs<'a>(
        &'a self,
        host: ToolHost,
        active_extras: &[&str],
        hidden: &[&str],
    ) -> Vec<&'a str> {
        self.raw_order(host)
            .iter()
            .map(String::as_str)
            .filter(|key| {
                let allowed_in_header = host != ToolHost::Panel || *key != TOOL_CHANGES;
                allowed_in_header && is_visible_tool(key, active_extras, hidden)
            })
            .collect()
    }

    /// The items of the panel or the column that show in the current project,
    /// in order. Where the project has no tools (`tools_usable` is false:
    /// Chats, a folder without Git) only the sections and apps are left.
    pub(crate) fn items_here<'a>(
        &'a self,
        host: ToolHost,
        tools_usable: bool,
        active_extras: &[&str],
        hidden: &[&str],
    ) -> Vec<&'a str> {
        self.raw_order(host)
            .iter()
            .map(String::as_str)
            .filter(|key| is_visible_tool(key, active_extras, hidden))
            .filter(|key| tools_usable || home_is_sidebar(key))
            .collect()
    }

    /// The item the host shows in the current project: the selected one, or
    /// the first section or app while the selected one cannot show here. The saved
    /// selection stays, so the tool is back in a project that has tools.
    pub(crate) fn item_here(
        &self,
        host: ToolHost,
        tools_usable: bool,
        active_extras: &[&str],
        hidden: &[&str],
    ) -> Option<&str> {
        let items = self.items_here(host, tools_usable, active_extras, hidden);
        let selected = self.selected(host);
        match items.iter().copied().find(|key| Some(*key) == selected) {
            Some(key) => Some(key),
            None => items.into_iter().find(|key| home_is_sidebar(key)),
        }
    }

    /// The panel's order without the sections and apps, for the legacy strip field.
    pub(crate) fn legacy_panel_strip(&self) -> Vec<String> {
        self.panel_order
            .iter()
            .filter(|key| !home_is_sidebar(key))
            .cloned()
            .collect()
    }

    /// Built-in tabs in the panel for the legacy `right_panel_tabs` field.
    pub(crate) fn legacy_panel_tabs(&self) -> Vec<RightTab> {
        let tabs: Vec<RightTab> = self
            .panel_order
            .iter()
            .filter_map(|key| match key.as_str() {
                TOOL_FILES => Some(RightTab::Files),
                TOOL_GRAPH => Some(RightTab::Graph),
                TOOL_WORKTREES => Some(RightTab::Worktrees),
                _ => None,
            })
            .collect();
        RightTab::normalize(&tabs)
    }

    /// Legacy `right_panel_tab` built-in value.
    pub(crate) fn legacy_panel_tab(&self) -> RightTab {
        match self.panel_tab.as_deref() {
            Some(TOOL_CHANGES) => RightTab::Changes,
            Some(TOOL_GRAPH) => RightTab::Graph,
            Some(TOOL_WORKTREES) => RightTab::Worktrees,
            _ => RightTab::Files,
        }
    }

    /// Selects `key` in `host` when `key` belongs to `host` and is available.
    pub(crate) fn select(&mut self, host: ToolHost, key: &str, active_extras: &[&str]) -> bool {
        if !is_available_tool(key, active_extras) || !self.raw_order(host).iter().any(|k| k == key)
        {
            return false;
        }
        self.set_selected_raw(host, Some(key.to_owned()));
        true
    }

    /// Ensures the tool panel has a valid selected tool if it has visible tools.
    fn ensure_panel_selection(&mut self, active_extras: &[&str], hidden: &[&str]) {
        let current_ok = self.panel_tab.as_deref().is_some_and(|key| {
            self.panel_order.iter().any(|k| k == key) && is_visible_tool(key, active_extras, hidden)
        });
        if current_ok {
            return;
        }
        let next = self
            .visible_tabs(ToolHost::Panel, active_extras, hidden)
            .first()
            .copied()
            .or_else(|| {
                self.panel_order
                    .iter()
                    .map(String::as_str)
                    .find(|k| is_visible_tool(k, active_extras, hidden))
            })
            .map(str::to_owned);
        self.panel_tab = next;
    }

    /// Synchronizes with currently registered feature tabs:
    /// - a new feature tab joins the tool panel (before Changes if Changes is
    ///   last, matching the default order);
    /// - a returning feature tab keeps its saved host and position;
    /// - if a host's selected tab left, the next visible tab in its order is
    ///   selected; if none is left, the panel closes and the sidebar returns
    ///   to its Projects list.
    pub(crate) fn sync_extras(&mut self, active_extras: &[&str], hidden: &[&str]) {
        for &extra in active_extras.iter().filter(|key| !home_is_sidebar(key)) {
            let known = ToolHost::ALL
                .into_iter()
                .any(|host| self.raw_order(host).iter().any(|k| k == extra));
            if !known {
                if self.panel_order.last().map(String::as_str) == Some(TOOL_CHANGES) {
                    let at = self.panel_order.len() - 1;
                    self.panel_order.insert(at, extra.to_owned());
                } else {
                    self.panel_order.push(extra.to_owned());
                }
            }
        }
        self.reconcile_selections(active_extras, hidden);
    }

    /// Reconciles every host after hidden tabs or registered extras change.
    pub(crate) fn reconcile_selections(&mut self, active_extras: &[&str], hidden: &[&str]) {
        for host in ToolHost::ALL {
            if !self.has_visible_tools(host, active_extras, hidden) {
                self.set_selected_raw(host, None);
                self.close(host);
                continue;
            }
            let selected = self.selected(host);
            // No selection in the sidebar is its Projects list.
            if host == ToolHost::Sidebar && selected.is_none() {
                continue;
            }
            let valid = selected.is_some_and(|key| {
                self.raw_order(host).iter().any(|k| k == key)
                    && is_visible_tool(key, active_extras, hidden)
            });
            if !valid {
                let next = self.next_visible_after_raw(host, selected, active_extras, hidden);
                if next.is_none() {
                    self.close(host);
                }
                self.set_selected_raw(host, next);
            }
        }
    }

    /// Picks the next visible tool in `host`'s order relative to `leaving_key`,
    /// preferring visible header tabs and falling back to Changes if Changes is
    /// the only visible tool left in `Panel`.
    fn next_visible_after_raw(
        &self,
        host: ToolHost,
        leaving_key: Option<&str>,
        active_extras: &[&str],
        hidden: &[&str],
    ) -> Option<String> {
        let visible = self.visible_tabs(host, active_extras, hidden);
        if !visible.is_empty() {
            let Some(leaving) = leaving_key else {
                return Some(visible[0].to_owned());
            };
            let order = self.raw_order(host);
            let leaving_pos = order.iter().position(|k| k == leaving).unwrap_or(0);
            let after = order[leaving_pos..]
                .iter()
                .map(String::as_str)
                .find(|k| *k != leaving && visible.contains(k));
            let first = visible.iter().copied().find(|k| *k != leaving);
            if let Some(found) = after.or(first) {
                return Some(found.to_owned());
            }
        }
        // In the panel, Changes has no header tab but still counts as a tool.
        if host == ToolHost::Panel {
            let leaving = leaving_key.unwrap_or("");
            return self
                .panel_order
                .iter()
                .map(String::as_str)
                .find(|k| *k != leaving && is_visible_tool(k, active_extras, hidden))
                .map(str::to_owned);
        }
        None
    }

    /// Moves tool `key` to `to_host`.
    ///
    /// When `visible_index` is `Some(ix)`, `key` is inserted before the `ix`-th
    /// item of `target_visible` (the exact list rendered in the target header,
    /// sidebar tab row, or icon bar). When `None`, `key` is appended last.
    ///
    /// If `key` was selected in `from_host` and leaves it, the next visible
    /// tool in `from_host`'s order is selected; if none is left, `Panel` and
    /// `Column` close and `Sidebar` returns to its Projects list.
    pub(crate) fn move_tool(
        &mut self,
        key: &str,
        to_host: ToolHost,
        visible_index: Option<usize>,
        target_visible: &[&str],
        active_extras: &[&str],
        hidden: &[&str],
    ) {
        let from_host = self.host_of(key);

        let before_key: Option<String> = visible_index.and_then(|ix| {
            if from_host == to_host {
                let without: Vec<&str> = target_visible
                    .iter()
                    .copied()
                    .filter(|k| *k != key)
                    .collect();
                let current_ix = target_visible.iter().position(|k| *k == key);
                let adjusted = match current_ix {
                    Some(cur) if ix > cur => ix - 1,
                    _ => ix,
                };
                without.get(adjusted).map(|k| (*k).to_owned())
            } else {
                target_visible.get(ix).map(|k| (*k).to_owned())
            }
        });

        let fallback_on_from = if from_host != to_host && self.selected(from_host) == Some(key) {
            Some(self.next_visible_after_raw(from_host, Some(key), active_extras, hidden))
        } else {
            None
        };

        // Remove `key` from every order (guarantees uniqueness).
        for host in ToolHost::ALL {
            self.raw_order_mut(host).retain(|k| k != key);
        }

        // A tool the user moved is only where they put it.
        if to_host == ToolHost::Sidebar {
            self.rail_away.retain(|k| k != key);
        } else if from_host != to_host {
            self.leave_rail(key);
        }

        // Insert `key` into `to_host`. A section or an app has its own place
        // in the sidebar, so there it needs no entry.
        let to_list = to_host == ToolHost::Sidebar && home_is_sidebar(key);
        let order = self.raw_order_mut(to_host);
        let insert_at = before_key
            .as_deref()
            .and_then(|anchor| order.iter().position(|k| k == anchor))
            .unwrap_or(order.len());
        if !to_list {
            order.insert(insert_at, key.to_owned());
        }

        // Apply fallback / close on `from_host`.
        if from_host != to_host {
            if let Some(fallback) = fallback_on_from {
                match fallback {
                    Some(next) => self.set_selected_raw(from_host, Some(next)),
                    None => {
                        self.close(from_host);
                        self.set_selected_raw(from_host, None);
                    }
                }
            }
            if !self.has_visible_tools(from_host, active_extras, hidden) {
                self.close(from_host);
                self.set_selected_raw(from_host, None);
            }
        }

        // Select `key` in `to_host`; a section back in the sidebar is in its
        // list, so the list comes to the front.
        if !to_list || is_section(key) {
            self.set_selected_raw(to_host, (!to_list).then(|| key.to_owned()));
        }
    }

    /// Takes a tool's icon out of the compact rail while the panel has it.
    pub(crate) fn leave_rail(&mut self, key: &str) {
        if !home_is_sidebar(key) && !self.rail_away.iter().any(|k| k == key) {
            self.rail_away.push(key.to_owned());
        }
    }

    /// The compact rail's icons `keys` (in their default order) as the user
    /// arranged them. One they never placed follows its default neighbour.
    pub(crate) fn rail_icons_in_order(&self, keys: &[&'static str]) -> Vec<&'static str> {
        let mut icons: Vec<&'static str> = (self.rail_order.iter())
            .filter_map(|saved| keys.iter().copied().find(|key| key == saved))
            .collect();
        for (ix, key) in keys.iter().enumerate() {
            if !icons.contains(key) {
                let after = (ix.checked_sub(1))
                    .and_then(|ix| icons.iter().position(|icon| *icon == keys[ix]))
                    .map_or(0, |at| at + 1);
                icons.insert(after, key);
            }
        }
        icons
    }

    /// Puts `key` before the `index`-th of the rail's `visible` icons. Saved
    /// icons that are not drawn now stay behind the one they followed.
    pub(crate) fn place_in_rail(&mut self, key: &str, index: usize, visible: &[&str]) {
        let index = index.min(visible.len());
        let mut order: Vec<String> = Vec::new();
        for icon in visible[..index].iter().filter(|icon| **icon != key) {
            order.push((*icon).to_owned());
        }
        order.push(key.to_owned());
        for icon in visible[index..].iter().filter(|icon| **icon != key) {
            order.push((*icon).to_owned());
        }
        for (ix, saved) in self.rail_order.iter().enumerate() {
            if !order.contains(saved) {
                let after = (ix.checked_sub(1))
                    .and_then(|ix| order.iter().position(|k| *k == self.rail_order[ix]))
                    .map_or(0, |at| at + 1);
                order.insert(after, saved.clone());
            }
        }
        self.rail_order = order;
    }

    /// Gives a host that is narrower room for an app's page.
    pub(crate) fn widen_for_app(&mut self, host: ToolHost) {
        match host {
            ToolHost::Sidebar => {}
            ToolHost::Panel => self.panel_width = self.panel_width.max(APP_WIDTH),
            ToolHost::Column => self.column_width = self.column_width.max(APP_WIDTH),
        }
    }

    /// Which end of the title bar currently holds `button`.
    pub(crate) fn button_side(&self, button: CornerButton) -> PanelSide {
        let key = button.key();
        if self.left_buttons.iter().any(|k| k == key) {
            PanelSide::Left
        } else {
            PanelSide::Right
        }
    }

    /// Known corner buttons on `side`, in order.
    pub(crate) fn buttons_on(&self, side: PanelSide) -> Vec<CornerButton> {
        let raw = match side {
            PanelSide::Left => &self.left_buttons,
            PanelSide::Right => &self.right_buttons,
        };
        raw.iter()
            .filter_map(|k| CornerButton::from_key(k))
            .collect()
    }

    /// Moves `button` to `to_side`, optionally before the `visible_index`-th
    /// button of `to_side` (among `visible_on_target`).
    pub(crate) fn move_button(
        &mut self,
        button: CornerButton,
        to_side: PanelSide,
        visible_index: Option<usize>,
        visible_on_target: &[CornerButton],
    ) {
        let key = button.key();
        let from_side = self.button_side(button);
        let before_key: Option<&'static str> = visible_index.and_then(|ix| {
            if from_side == to_side {
                let without: Vec<CornerButton> = visible_on_target
                    .iter()
                    .copied()
                    .filter(|b| *b != button)
                    .collect();
                let current_ix = visible_on_target.iter().position(|b| *b == button);
                let adjusted = match current_ix {
                    Some(cur) if ix > cur => ix - 1,
                    _ => ix,
                };
                without.get(adjusted).map(|b| b.key())
            } else {
                visible_on_target.get(ix).map(|b| b.key())
            }
        });

        self.left_buttons.retain(|k| k != key);
        self.right_buttons.retain(|k| k != key);

        let list = match to_side {
            PanelSide::Left => &mut self.left_buttons,
            PanelSide::Right => &mut self.right_buttons,
        };
        let insert_at = before_key
            .and_then(|anchor| list.iter().position(|k| k == anchor))
            .unwrap_or(list.len());
        list.insert(insert_at, key.to_owned());
    }

    /// Returns the sidebar, its sections, every tool and every corner button to their default
    /// places and order, returning the sidebar to its Projects list. Widths are
    /// kept as the user set them.
    pub(crate) fn reset(&mut self, active_extras: &[&str], hidden: &[&str]) {
        let panel_width = self.panel_width;
        let panel_open = self.panel_open;
        let mut panel_tab = self.panel_tab.clone();

        let mut unknown_tools = Vec::new();
        for key in (self.sidebar_order.iter())
            .chain(&self.panel_order)
            .chain(&self.column_order)
        {
            if !home_is_sidebar(key)
                && !is_available_tool(key, active_extras)
                && !unknown_tools.contains(key)
            {
                unknown_tools.push(key.clone());
            }
        }
        let mut unknown_buttons = Vec::new();
        for key in self.left_buttons.iter().chain(&self.right_buttons) {
            if CornerButton::from_key(key).is_none() && !unknown_buttons.contains(key) {
                unknown_buttons.push(key.clone());
            }
        }

        let mut panel_order: Vec<String> = vec![
            TOOL_FILES.to_owned(),
            TOOL_GRAPH.to_owned(),
            TOOL_WORKTREES.to_owned(),
        ];
        for &extra in active_extras.iter().filter(|key| !home_is_sidebar(key)) {
            if !panel_order.iter().any(|k| k == extra) {
                panel_order.push(extra.to_owned());
            }
        }
        panel_order.push(TOOL_CHANGES.to_owned());
        panel_order.extend(unknown_tools);

        let mut right_buttons = default_right_buttons();
        right_buttons.extend(unknown_buttons);

        self.sidebar = PanelSide::Left;
        self.panel_open = panel_open;
        self.panel_width = panel_width;
        self.sidebar_tab = None;
        if panel_tab.as_deref().is_none_or(home_is_sidebar) {
            panel_tab = Some(TOOL_FILES.to_owned());
        }
        self.panel_tab = panel_tab;
        self.sidebar_order.clear();
        self.panel_order = panel_order;
        self.column_tab = None;
        self.column_order.clear();
        self.rail_order.clear();
        self.rail_away.clear();
        self.left_buttons.clear();
        self.right_buttons = right_buttons;
        self.reconcile_selections(active_extras, hidden);
    }
}

/// The least width a panel or column gets when an app is moved into it: its
/// list and the page beside it. The user can make it narrower again.
const APP_WIDTH: f32 = 560.;

fn clamp_panel_width(width: f32) -> f32 {
    if !width.is_finite() {
        return WIDTH_DEFAULT;
    }
    width.clamp(WIDTH_MIN, WIDTH_MAX).round()
}

/// One horizontal column in the window: `[left, left + width]`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Column {
    pub left: f32,
    pub width: f32,
}

impl Column {
    pub(crate) fn right(self) -> f32 {
        self.left + self.width
    }

    pub(crate) fn contains(self, x: f32) -> bool {
        self.width > 0. && x >= self.left && x <= self.right()
    }
}

/// Inputs for computing every column and title-bar inset in one place.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ColumnsInput {
    pub window_width: f32,
    pub sidebar_side: PanelSide,
    pub sidebar_width: f32,
    pub session_sidebar_width: f32,
    pub left_column_width: f32,
    pub right_panel_width: f32,
    pub right_bar_width: f32,
    /// Right edge of the top-left chrome (traffic lights + sidebar toggle +
    /// arrows + left corner buttons).
    pub left_chrome_end: f32,
    /// Width of the top-right chrome (right corner buttons + client window
    /// controls) measured inward from the window's right edge.
    pub right_chrome_width: f32,
    /// Extra room kept right of the right chrome (Linux client controls).
    pub linux_controls_room: f32,
}

/// Exact horizontal edges of all columns from left to right:
/// `[left_sidebar, left_column, workspace, right_panel, right_bar, right_sidebar]`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct WindowColumns {
    pub window_width: f32,
    pub left_sidebar: Column,
    pub left_column: Column,
    pub workspace: Column,
    pub right_panel: Column,
    pub right_bar: Column,
    pub right_sidebar: Column,
    /// Overhang of right chrome past the right panel's right edge.
    pub right_panel_overhang: f32,
    /// Lead inset the workspace's top-left tab strip must leave.
    pub strip_lead: f32,
    /// Trail inset the workspace's top-right tab strip must leave.
    pub strip_trail: f32,
}

impl WindowColumns {
    pub(crate) fn compute(i: ColumnsInput) -> Self {
        let left_sb_w = match i.sidebar_side {
            PanelSide::Left => i.sidebar_width + i.session_sidebar_width,
            PanelSide::Right => i.session_sidebar_width,
        };
        let right_sb_w = match i.sidebar_side {
            PanelSide::Left => 0.,
            PanelSide::Right => i.sidebar_width,
        };

        let left_sidebar = Column {
            left: 0.,
            width: left_sb_w,
        };
        let right_sidebar = Column {
            left: (i.window_width - right_sb_w).max(0.),
            width: right_sb_w,
        };
        let right_bar = Column {
            left: (right_sidebar.left - i.right_bar_width).max(0.),
            width: i.right_bar_width,
        };
        let right_panel = Column {
            left: (right_bar.left - i.right_panel_width).max(0.),
            width: i.right_panel_width,
        };

        let left_column = Column {
            left: left_sidebar.right(),
            width: i.left_column_width,
        };
        let workspace_left = left_column.right();
        let workspace_width = (right_panel.left - workspace_left).max(0.);
        let workspace = Column {
            left: workspace_left,
            width: workspace_width,
        };

        let right_chrome_total = i.right_chrome_width + i.linux_controls_room;
        let right_outer = right_sidebar.width + right_bar.width;
        let right_panel_overhang = (right_chrome_total - right_outer).max(0.);

        let strip_lead = (i.left_chrome_end - workspace.left).max(0.);
        let strip_trail = (right_chrome_total - (right_outer + right_panel.width)).max(0.);

        Self {
            window_width: i.window_width,
            left_sidebar,
            left_column,
            workspace,
            right_panel,
            right_bar,
            right_sidebar,
            right_panel_overhang,
            strip_lead,
            strip_trail,
        }
    }

    pub(crate) fn sidebar(&self, side: PanelSide) -> Column {
        match side {
            PanelSide::Left => self.left_sidebar,
            PanelSide::Right => self.right_sidebar,
        }
    }
}

/// Width of the edge strip shown during a tool drag at the workspace's panel
/// end when the tool panel is closed.
pub(crate) const EDGE_STRIP_WIDTH: f32 = 120.;

/// What a window-layout drag is carrying.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DragKind {
    Sidebar,
    Tool {
        key: String,
    },
    /// One section of the sidebar's list.
    Section(RailSection),
    /// One icon of the sidebar, a tool's, an app's, the session list's or
    /// Search. Within the compact rail it changes its place there.
    RailIcon {
        key: &'static str,
    },
    CornerButton(CornerButton),
}

/// One GPUI drag payload for dragging the sidebar, a tool tab/icon, or a
/// corner button.
#[derive(Clone, Debug)]
pub(crate) struct DraggedLayoutItem {
    pub(crate) kind: DragKind,
    pub(crate) label: gpui::SharedString,
    pub(crate) icon: &'static str,
}

impl DraggedLayoutItem {
    pub(crate) fn sidebar() -> Self {
        Self {
            kind: DragKind::Sidebar,
            label: "Sidebar".into(),
            icon: "sidebar",
        }
    }

    pub(crate) fn tool(
        key: impl Into<String>,
        label: impl Into<gpui::SharedString>,
        icon: &'static str,
    ) -> Self {
        Self {
            kind: DragKind::Tool { key: key.into() },
            label: label.into(),
            icon,
        }
    }

    pub(crate) fn section(section: RailSection) -> Self {
        Self {
            kind: DragKind::Section(section),
            label: section.label().into(),
            icon: section.icon(),
        }
    }

    pub(crate) fn rail_icon(
        key: &'static str,
        label: impl Into<gpui::SharedString>,
        icon: &'static str,
    ) -> Self {
        Self {
            kind: DragKind::RailIcon { key },
            label: label.into(),
            icon,
        }
    }

    /// The payload of a tab or icon in the panel: a tool or a section.
    pub(crate) fn panel_item(
        tab: RightTab,
        label: impl Into<gpui::SharedString>,
        icon: &'static str,
    ) -> Self {
        match RailSection::from_tab(tab) {
            Some(section) => Self::section(section),
            None => Self::tool(tab.key(), label, icon),
        }
    }

    pub(crate) fn corner_button(button: CornerButton) -> Self {
        Self {
            kind: DragKind::CornerButton(button),
            label: button.label().into(),
            icon: button.icon(),
        }
    }
}

impl gpui::Render for DraggedLayoutItem {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use crate::theme::{content, floating_fill, icon};
        use gpui::{FontWeight, div, prelude::*, px};
        div()
            .id("layout-drag-label")
            .debug_selector(|| "layout-drag-label".into())
            .max_w(px(200.))
            .h(px(28.))
            .px_2p5()
            .rounded(px(7.))
            .bg(floating_fill())
            .border_1()
            .border_color(content(0.15))
            .shadow_md()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(content(0.95))
            .child(icon(self.icon, 14.).text_color(content(0.75)))
            .child(div().truncate().child(self.label.clone()))
    }
}

/// Active drop destination under the pointer during a layout drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LayoutDropTarget {
    /// Left or right 25% of the window for the whole sidebar.
    Sidebar(PanelSide),
    /// The sidebar's tool tab row, with insertion index and x line.
    SidebarTabs { index: usize, line_x: f32 },
    /// Elsewhere on the sidebar (open or closed); appends the tool last.
    SidebarBody,
    /// Among the compact rail's icons, with insertion index and y line.
    RailIcons { index: usize, line_y: f32 },
    /// The open tool panel's header tab bar, with insertion index and x line.
    PanelHeader { index: usize, line_x: f32 },
    /// The open tool panel's body (appends the tool last).
    PanelBody,
    /// A 120px strip at the workspace's right end when the panel is closed.
    PanelEdgeStrip,
    /// The left column's tab row, with insertion index and x line.
    ColumnTabs { index: usize, line_x: f32 },
    /// The left column's body (appends the item last).
    ColumnBody,
    /// A 120px strip at the workspace's left end when the column is closed.
    ColumnEdgeStrip,
    /// The icon bar, with insertion index and y line.
    IconBar { index: usize, line_y: f32 },
    /// Left or right half of the title bar for a corner button.
    CornerEnd {
        side: PanelSide,
        index: usize,
        line_x: f32,
    },
}

/// Live drag tracking and measured item slots for insertion lines.
#[derive(Default)]
pub(crate) struct LayoutDragState {
    pub(crate) kind: Option<DragKind>,
    pub(crate) target: Option<LayoutDropTarget>,
    pub(crate) sidebar_tabs_bar: crate::popover::AnchorSlot,
    pub(crate) column_tabs_bar: crate::popover::AnchorSlot,
    pub(crate) tab_bounds: std::cell::RefCell<
        std::collections::HashMap<(ToolHost, String), crate::popover::AnchorSlot>,
    >,
    pub(crate) bar_icon_bounds:
        std::cell::RefCell<std::collections::HashMap<String, crate::popover::AnchorSlot>>,
    pub(crate) rail_icon_bounds:
        std::cell::RefCell<std::collections::HashMap<String, crate::popover::AnchorSlot>>,
    pub(crate) button_bounds: std::cell::RefCell<
        std::collections::HashMap<(PanelSide, CornerButton), crate::popover::AnchorSlot>,
    >,
}

impl LayoutDragState {
    pub(crate) fn clear(&mut self) {
        self.kind = None;
        self.target = None;
    }

    pub(crate) fn active(&self) -> bool {
        self.kind.is_some()
    }

    pub(crate) fn tab_slot(&self, host: ToolHost, key: &str) -> crate::popover::AnchorSlot {
        self.tab_bounds
            .borrow_mut()
            .entry((host, key.to_owned()))
            .or_default()
            .clone()
    }

    pub(crate) fn bar_icon_slot(&self, key: &str) -> crate::popover::AnchorSlot {
        self.bar_icon_bounds
            .borrow_mut()
            .entry(key.to_owned())
            .or_default()
            .clone()
    }

    pub(crate) fn rail_icon_slot(&self, key: &str) -> crate::popover::AnchorSlot {
        self.rail_icon_bounds
            .borrow_mut()
            .entry(key.to_owned())
            .or_default()
            .clone()
    }

    pub(crate) fn button_slot(
        &self,
        side: PanelSide,
        button: CornerButton,
    ) -> crate::popover::AnchorSlot {
        self.button_bounds
            .borrow_mut()
            .entry((side, button))
            .or_default()
            .clone()
    }
}

impl super::Shell {
    /// Single condition shared by `hit_test_layout_drag` and
    /// `layout_drag_overlay` so drop areas are never drawn where drops are
    /// refused (Settings, Chats, a Mono, or a project without Git).
    pub(super) fn can_drop_layout_item(&self, kind: &DragKind, cx: &gpui::App) -> bool {
        match kind {
            DragKind::Sidebar | DragKind::CornerButton(_) => !self.settings_in_front(),
            DragKind::Section(_) => !self.settings_in_front() && self.sections_movable(cx),
            DragKind::RailIcon { key: RAIL_SEARCH } => !self.settings_in_front(),
            DragKind::Tool { .. } | DragKind::RailIcon { .. } => {
                !self.settings_in_front()
                    && !self.mono_active(cx)
                    && (self.tools_usable(cx)
                        || Self::dragged_key(kind).is_some_and(home_is_sidebar))
            }
        }
    }

    /// The key a drag moves between the hosts, for tools and sections.
    fn dragged_key(kind: &DragKind) -> Option<&str> {
        match kind {
            DragKind::Tool { key } => Some(key),
            DragKind::Section(section) => Some(section.key()),
            DragKind::RailIcon { key } => (*key != RAIL_SEARCH).then_some(*key),
            DragKind::Sidebar | DragKind::CornerButton(_) => None,
        }
    }

    /// Updates the highlighted drop area as a `DraggedLayoutItem` moves across
    /// the window.
    pub(super) fn update_layout_drag(
        &mut self,
        event: &gpui::DragMoveEvent<DraggedLayoutItem>,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let kind = event.drag(cx).kind.clone();
        let pos = event.event.position;
        let viewport = window.viewport_size();
        let target = self.hit_test_layout_drag(&kind, pos, viewport, cx);
        if self.layout_drag.kind.as_ref() != Some(&kind) || self.layout_drag.target != target {
            self.layout_drag.kind = Some(kind);
            self.layout_drag.target = target;
            cx.notify();
        }
    }

    fn hit_test_layout_drag(
        &self,
        kind: &DragKind,
        pos: gpui::Point<gpui::Pixels>,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &gpui::App,
    ) -> Option<LayoutDropTarget> {
        if !self.can_drop_layout_item(kind, cx) {
            return None;
        }
        let x = pos.x.as_f32();
        let y = pos.y.as_f32();
        let vw = viewport.width.as_f32();
        let vh = viewport.height.as_f32();
        if x < 0. || x > vw || y < 0. || y > vh {
            return None;
        }
        let cols = self.window_columns(cx);
        match kind {
            DragKind::Sidebar => {
                if x <= vw * 0.25 {
                    Some(LayoutDropTarget::Sidebar(PanelSide::Left))
                } else if x >= vw * 0.75 {
                    Some(LayoutDropTarget::Sidebar(PanelSide::Right))
                } else {
                    None
                }
            }
            DragKind::CornerButton(_) => {
                if y > crate::theme::TITLE_BAR_HEIGHT {
                    return None;
                }
                let side = if x < vw * 0.5 {
                    PanelSide::Left
                } else {
                    PanelSide::Right
                };
                let buttons = self.visible_corner_buttons(side, cx);
                let (index, line_x) = self.corner_button_insert_point(side, &buttons, x, vw, cx);
                Some(LayoutDropTarget::CornerEnd {
                    side,
                    index,
                    line_x,
                })
            }
            DragKind::Tool { .. } | DragKind::Section(_) | DragKind::RailIcon { .. } => {
                // 0. The compact rail, where each icon has its own place.
                let sb_col = cols.sidebar(self.sidebar_side());
                let has_icon = !matches!(kind, DragKind::Section(s) if *s != RailSection::Sessions);
                if sb_col.contains(x) && has_icon && self.compact_rail_icons_shown() {
                    let (index, line_y) = self.rail_icon_insert_point(y, cx);
                    return Some(LayoutDropTarget::RailIcons { index, line_y });
                }
                if matches!(kind, DragKind::RailIcon { key: RAIL_SEARCH }) {
                    return None;
                }
                // 1. The single icon bar.
                if self.tool_bar_shown(cx) && cols.right_bar.contains(x) {
                    let (index, line_y) = self.icon_bar_insert_point(y, cx);
                    return Some(LayoutDropTarget::IconBar { index, line_y });
                }
                // 2. Open tool panel header and body.
                if cols.right_panel.contains(x) {
                    if y <= crate::theme::TITLE_BAR_HEIGHT && !self.tool_bar_shown(cx) {
                        let (index, line_x) = self.panel_tab_insert_point(x, &cols, cx);
                        return Some(LayoutDropTarget::PanelHeader { index, line_x });
                    }
                    return Some(LayoutDropTarget::PanelBody);
                }
                // 3. The left column's tab row and body.
                if cols.left_column.contains(x) {
                    if let Some(bar) =
                        (self.layout_drag.column_tabs_bar.get()).filter(|bar| bar.contains(&pos))
                    {
                        let keys = self.column_items_here(cx);
                        let (index, line_x) = self.tab_insert_point(
                            ToolHost::Column,
                            &keys,
                            x,
                            bar.left().as_f32() + 6.,
                        );
                        return Some(LayoutDropTarget::ColumnTabs { index, line_x });
                    }
                    return Some(LayoutDropTarget::ColumnBody);
                }
                // 4. The sidebar (open or closed), with insertion line on its
                //    tab row when drawn.
                if sb_col.contains(x) {
                    if let Some(key) = Self::dragged_key(kind).filter(|key| home_is_sidebar(key)) {
                        // Its place in the open sidebar is fixed, so one that
                        // is already there has nowhere to go.
                        return (self.workspace.panel_places.host_of(key) != ToolHost::Sidebar)
                            .then_some(LayoutDropTarget::SidebarBody);
                    }
                    if self.sidebar_tool_tabs_shown(cx)
                        && let Some(bar_bounds) = self.layout_drag.sidebar_tabs_bar.get()
                        && bar_bounds.contains(&pos)
                    {
                        let (index, line_x) = self.sidebar_tab_insert_point(x, bar_bounds, cx);
                        return Some(LayoutDropTarget::SidebarTabs { index, line_x });
                    }
                    return Some(LayoutDropTarget::SidebarBody);
                }
                // 5. A 120px edge strip at each end of the workspace that has
                //    no panel or column open.
                if self.column_edge_strip_shown(&cols, cx)
                    && x >= cols.workspace.left
                    && x <= cols.workspace.left + EDGE_STRIP_WIDTH
                {
                    return Some(LayoutDropTarget::ColumnEdgeStrip);
                }
                if cols.right_panel.width <= 0.
                    && x >= cols.workspace.right() - EDGE_STRIP_WIDTH
                    && x <= cols.workspace.right()
                {
                    return Some(LayoutDropTarget::PanelEdgeStrip);
                }
                None
            }
        }
    }

    /// Whether a drag can open the left column with a drop at the workspace's
    /// left end.
    fn column_edge_strip_shown(&self, cols: &WindowColumns, cx: &gpui::App) -> bool {
        cols.left_column.width <= 0. && self.column_usable(cx)
    }

    /// Where a drop at `x` lands among the tabs `keys` of `host`: the index and
    /// the insertion line. `start` is where the line is without tabs.
    fn tab_insert_point(
        &self,
        host: ToolHost,
        keys: &[String],
        x: f32,
        start: f32,
    ) -> (usize, f32) {
        let mut last_right = start;
        for (ix, key) in keys.iter().enumerate() {
            if let Some(bounds) = self
                .layout_drag
                .tab_bounds
                .borrow()
                .get(&(host, key.clone()))
                .and_then(|s| s.get())
            {
                if x < bounds.center().x.as_f32() {
                    return (ix, bounds.left().as_f32() - 1.);
                }
                last_right = bounds.right().as_f32() + 1.;
            }
        }
        (keys.len(), last_right)
    }

    fn panel_tab_insert_point(&self, x: f32, cols: &WindowColumns, cx: &gpui::App) -> (usize, f32) {
        let keys = self.panel_header_keys(cx);
        self.tab_insert_point(ToolHost::Panel, &keys, x, cols.right_panel.left + 6.)
    }

    fn sidebar_tab_insert_point(
        &self,
        x: f32,
        bar_bounds: gpui::Bounds<gpui::Pixels>,
        cx: &gpui::App,
    ) -> (usize, f32) {
        let extras = self.active_extra_keys(cx);
        let hidden = self.hidden_tab_keys();
        let keys: Vec<String> = self
            .workspace
            .panel_places
            .visible_tabs(ToolHost::Sidebar, &extras, &hidden)
            .into_iter()
            .map(str::to_owned)
            .collect();
        // Tool tabs sit after the non-draggable "Projects" tab.
        let start = bar_bounds.left().as_f32() + 34.;
        self.tab_insert_point(ToolHost::Sidebar, &keys, x, start)
    }

    fn icon_bar_insert_point(&self, y: f32, cx: &gpui::App) -> (usize, f32) {
        let tools = self.visible_bar_tool_keys(cx);
        let mut last_bottom = crate::theme::TITLE_BAR_HEIGHT + 6.;
        for (ix, key) in tools.iter().enumerate() {
            if let Some(bounds) = self
                .layout_drag
                .bar_icon_bounds
                .borrow()
                .get(*key)
                .and_then(|s| s.get())
            {
                if y < bounds.center().y.as_f32() {
                    return (ix, bounds.top().as_f32() - 2.);
                }
                last_bottom = bounds.bottom().as_f32() + 2.;
            }
        }
        (tools.len(), last_bottom)
    }

    fn rail_icon_insert_point(&self, y: f32, cx: &gpui::App) -> (usize, f32) {
        let icons = self.rail_icons(cx);
        let mut line = crate::theme::TITLE_BAR_HEIGHT;
        for (ix, key) in icons.iter().enumerate() {
            let bounds = self.layout_drag.rail_icon_bounds.borrow();
            if let Some(bounds) = bounds.get(*key).and_then(|s| s.get()) {
                if y < bounds.center().y.as_f32() {
                    return (ix, bounds.top().as_f32() - 3.);
                }
                line = bounds.bottom().as_f32() + 3.;
            }
        }
        (icons.len(), line)
    }

    fn corner_button_insert_point(
        &self,
        side: PanelSide,
        buttons: &[CornerButton],
        x: f32,
        vw: f32,
        cx: &gpui::App,
    ) -> (usize, f32) {
        let mut fallback = match side {
            PanelSide::Left => self.left_chrome_end(cx),
            PanelSide::Right => (vw - 12. - self.window_controls).max(0.),
        };
        for (ix, button) in buttons.iter().enumerate() {
            if let Some(bounds) = self
                .layout_drag
                .button_bounds
                .borrow()
                .get(&(side, *button))
                .and_then(|s| s.get())
            {
                if x < bounds.center().x.as_f32() {
                    return (ix, bounds.left().as_f32() - 2.);
                }
                fallback = bounds.right().as_f32() + 2.;
            }
        }
        (buttons.len(), fallback)
    }

    /// Commits a dropped `DraggedLayoutItem` into its highlighted target.
    pub(super) fn drop_layout_item(
        &mut self,
        item: &DraggedLayoutItem,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let target = self.layout_drag.target.take();
        self.layout_drag.kind = None;
        let Some(target) = target else {
            cx.notify();
            return;
        };
        if let LayoutDropTarget::RailIcons { index, .. } = target {
            self.drop_in_rail(&item.kind, index, window, cx);
            return;
        }
        if let Some(key) = Self::dragged_key(&item.kind) {
            if matches!(item.kind, DragKind::RailIcon { .. }) {
                // Also where the panel already had it beside this icon.
                self.workspace.panel_places.leave_rail(key);
            }
            let (host, index, visible) = match target {
                LayoutDropTarget::SidebarTabs { index, .. } => {
                    let extras = self.active_extra_keys(cx);
                    let hidden = self.hidden_tab_keys();
                    let visible = self
                        .workspace
                        .panel_places
                        .visible_tabs(ToolHost::Sidebar, &extras, &hidden)
                        .into_iter()
                        .map(str::to_owned)
                        .collect();
                    (ToolHost::Sidebar, Some(index), visible)
                }
                LayoutDropTarget::SidebarBody => (ToolHost::Sidebar, None, Vec::new()),
                LayoutDropTarget::PanelHeader { index, .. } => {
                    (ToolHost::Panel, Some(index), self.panel_header_keys(cx))
                }
                LayoutDropTarget::IconBar { index, .. } => {
                    let visible = self.visible_bar_tool_keys(cx);
                    let visible = visible.into_iter().map(str::to_owned).collect();
                    (ToolHost::Panel, Some(index), visible)
                }
                LayoutDropTarget::PanelBody | LayoutDropTarget::PanelEdgeStrip => {
                    (ToolHost::Panel, None, Vec::new())
                }
                LayoutDropTarget::ColumnTabs { index, .. } => {
                    (ToolHost::Column, Some(index), self.column_items_here(cx))
                }
                LayoutDropTarget::ColumnBody | LayoutDropTarget::ColumnEdgeStrip => {
                    (ToolHost::Column, None, Vec::new())
                }
                LayoutDropTarget::Sidebar(_)
                | LayoutDropTarget::RailIcons { .. }
                | LayoutDropTarget::CornerEnd { .. } => {
                    cx.notify();
                    return;
                }
            };
            let visible: Vec<&str> = visible.iter().map(String::as_str).collect();
            self.move_tool_to_host(key, host, index, &visible, window, cx);
            return;
        }
        match (&item.kind, target) {
            (DragKind::Sidebar, LayoutDropTarget::Sidebar(side)) => {
                self.set_sidebar_side(side, cx);
            }
            (DragKind::CornerButton(button), LayoutDropTarget::CornerEnd { side, index, .. }) => {
                self.move_corner_button(*button, side, Some(index), cx);
            }
            _ => {
                cx.notify();
            }
        }
    }

    /// Puts an icon at `index` of the compact rail, bringing it back from the
    /// panel or the column first.
    fn drop_in_rail(
        &mut self,
        kind: &DragKind,
        index: usize,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let icons = self.rail_icons(cx);
        let key = match kind {
            DragKind::RailIcon { key } => *key,
            kind => match Self::dragged_key(kind) {
                Some(key) => key,
                None => return,
            },
        };
        if !matches!(kind, DragKind::RailIcon { .. }) {
            self.move_tool_to_host(key, ToolHost::Sidebar, None, &[], window, cx);
        }
        self.workspace
            .panel_places
            .place_in_rail(key, index, &icons);
        self.projects_frame.update(cx, |_, cx| cx.notify());
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn cancel_layout_drag(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        if self.layout_drag.active() {
            self.layout_drag.clear();
            cx.stop_active_drag(window);
            cx.notify();
            true
        } else {
            false
        }
    }

    /// Deferred overlay drawing drop areas, active target highlights and
    /// insertion lines during a layout drag. Covers browser pages so the
    /// highlight stays visible over Chromium views.
    pub(super) fn layout_drag_overlay(&self, cx: &gpui::App) -> Option<gpui::AnyElement> {
        use crate::theme::{TITLE_BAR_HEIGHT, accent_color};
        use gpui::{div, prelude::*, px};
        let kind = self.layout_drag.kind.as_ref()?;
        if !self.can_drop_layout_item(kind, cx) {
            return None;
        }
        let target = self.layout_drag.target;
        let cols = self.window_columns(cx);
        let accent = accent_color();
        let mut wash = accent;
        wash.a = 0.14;
        let mut subtle = accent;
        subtle.a = 0.06;
        let mut edge = accent;
        edge.a = 0.7;
        let mut subtle_edge = accent;
        subtle_edge.a = 0.25;

        let mut layers: Vec<gpui::AnyElement> = Vec::new();

        // While dragging a tool or section, show the 120px edge strips at the
        // ends of the workspace without an open panel or column.
        if Self::dragged_key(kind).is_some() && self.column_edge_strip_shown(&cols, cx) {
            let hot = matches!(target, Some(LayoutDropTarget::ColumnEdgeStrip));
            layers.push(
                div()
                    .debug_selector(|| "layout-drop-strip-left".into())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(cols.workspace.left))
                    .w(px(EDGE_STRIP_WIDTH))
                    .bg(if hot { wash } else { subtle })
                    .border_r_2()
                    .border_color(if hot { edge } else { subtle_edge })
                    .into_any_element(),
            );
        }
        if Self::dragged_key(kind).is_some() && cols.right_panel.width <= 0. {
            let hot = matches!(target, Some(LayoutDropTarget::PanelEdgeStrip));
            layers.push(
                div()
                    .debug_selector(|| "layout-drop-strip-right".into())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px((cols.workspace.right() - EDGE_STRIP_WIDTH).max(0.)))
                    .w(px(EDGE_STRIP_WIDTH))
                    .bg(if hot { wash } else { subtle })
                    .border_l_2()
                    .border_color(if hot { edge } else { subtle_edge })
                    .into_any_element(),
            );
        }

        // Active target highlight and insertion line.
        if let Some(target) = target {
            match target {
                LayoutDropTarget::Sidebar(side) => {
                    let w = self.project_rail_drawn_width();
                    let left = match side {
                        PanelSide::Left => 0.,
                        PanelSide::Right => (cols.window_width - w).max(0.),
                    };
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-highlight".into())
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(left))
                            .w(px(w))
                            .bg(wash)
                            .border_2()
                            .border_color(edge)
                            .into_any_element(),
                    );
                }
                LayoutDropTarget::SidebarTabs { line_x, .. }
                | LayoutDropTarget::ColumnTabs { line_x, .. } => {
                    let (col, bar) = if matches!(target, LayoutDropTarget::ColumnTabs { .. }) {
                        (cols.left_column, &self.layout_drag.column_tabs_bar)
                    } else {
                        (
                            cols.sidebar(self.sidebar_side()),
                            &self.layout_drag.sidebar_tabs_bar,
                        )
                    };
                    let (top, h) = bar
                        .get()
                        .map(|b| (b.top().as_f32(), b.size.height.as_f32()))
                        .unwrap_or((TITLE_BAR_HEIGHT, 32.));
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-highlight".into())
                            .absolute()
                            .top(px(top))
                            .left(px(col.left))
                            .w(px(col.width))
                            .h(px(h))
                            .bg(wash)
                            .border_b_2()
                            .border_color(edge)
                            .into_any_element(),
                    );
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-line".into())
                            .absolute()
                            .top(px(top + 4.))
                            .left(px(line_x - 1.))
                            .w(px(2.))
                            .h(px((h - 8.).max(8.)))
                            .rounded_full()
                            .bg(accent)
                            .into_any_element(),
                    );
                }
                LayoutDropTarget::SidebarBody
                | LayoutDropTarget::ColumnBody
                | LayoutDropTarget::ColumnEdgeStrip => {
                    let col = match target {
                        LayoutDropTarget::ColumnBody => cols.left_column,
                        LayoutDropTarget::ColumnEdgeStrip => Column {
                            left: cols.workspace.left,
                            width: EDGE_STRIP_WIDTH,
                        },
                        _ => cols.sidebar(self.sidebar_side()),
                    };
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-highlight".into())
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(col.left))
                            .w(px(col.width))
                            .bg(wash)
                            .border_2()
                            .border_color(edge)
                            .into_any_element(),
                    );
                }
                LayoutDropTarget::PanelHeader { line_x, .. } => {
                    let col = cols.right_panel;
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-highlight".into())
                            .absolute()
                            .top_0()
                            .left(px(col.left))
                            .w(px(col.width))
                            .h(px(TITLE_BAR_HEIGHT))
                            .bg(wash)
                            .border_b_2()
                            .border_color(edge)
                            .into_any_element(),
                    );
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-line".into())
                            .absolute()
                            .top(px(6.))
                            .left(px(line_x - 1.))
                            .w(px(2.))
                            .h(px(TITLE_BAR_HEIGHT - 12.))
                            .rounded_full()
                            .bg(accent)
                            .into_any_element(),
                    );
                }
                LayoutDropTarget::PanelBody => {
                    let col = cols.right_panel;
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-highlight".into())
                            .absolute()
                            .top(px(TITLE_BAR_HEIGHT))
                            .bottom_0()
                            .left(px(col.left))
                            .w(px(col.width))
                            .bg(wash)
                            .border_2()
                            .border_color(edge)
                            .into_any_element(),
                    );
                }
                LayoutDropTarget::PanelEdgeStrip => {
                    let left = (cols.workspace.right() - EDGE_STRIP_WIDTH).max(0.);
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-highlight".into())
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(left))
                            .w(px(EDGE_STRIP_WIDTH))
                            .bg(wash)
                            .border_2()
                            .border_color(edge)
                            .into_any_element(),
                    );
                }
                LayoutDropTarget::IconBar { line_y, .. }
                | LayoutDropTarget::RailIcons { line_y, .. } => {
                    let col = match target {
                        LayoutDropTarget::IconBar { .. } => cols.right_bar,
                        _ => cols.sidebar(self.sidebar_side()),
                    };
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-highlight".into())
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(col.left))
                            .w(px(col.width))
                            .bg(wash)
                            .border_2()
                            .border_color(edge)
                            .into_any_element(),
                    );
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-line".into())
                            .absolute()
                            .top(px(line_y - 1.))
                            .left(px(col.left + 4.))
                            .w(px((col.width - 8.).max(4.)))
                            .h(px(2.))
                            .rounded_full()
                            .bg(accent)
                            .into_any_element(),
                    );
                }
                LayoutDropTarget::CornerEnd { side, line_x, .. } => {
                    let (left, w) = match side {
                        PanelSide::Left => {
                            let start = self.navigation_width();
                            let end = (self.left_chrome_end(cx) + 40.).min(cols.window_width * 0.5);
                            (start, (end - start).max(48.))
                        }
                        PanelSide::Right => {
                            let w = (self.right_chrome_width(cx) + 40.)
                                .max(64.)
                                .min(cols.window_width * 0.5);
                            ((cols.window_width - w).max(0.), w)
                        }
                    };
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-highlight".into())
                            .absolute()
                            .top_0()
                            .left(px(left))
                            .w(px(w))
                            .h(px(TITLE_BAR_HEIGHT))
                            .bg(wash)
                            .border_b_2()
                            .border_color(edge)
                            .into_any_element(),
                    );
                    layers.push(
                        div()
                            .debug_selector(|| "layout-drop-line".into())
                            .absolute()
                            .top(px(6.))
                            .left(px(line_x - 1.))
                            .w(px(2.))
                            .h(px(TITLE_BAR_HEIGHT - 12.))
                            .rounded_full()
                            .bg(accent)
                            .into_any_element(),
                    );
                }
            }
        }

        Some(
            gpui::deferred(
                div()
                    .id("layout-drag-overlay")
                    .debug_selector(|| "layout-drag-overlay".into())
                    .absolute()
                    .inset_0()
                    // Hide native Chromium views behind their last frame while
                    // dragging so the highlight stays visible over web pages.
                    .child(crate::browser::cover_element())
                    .children(layers),
            )
            .with_priority(35)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::shell::{
        Anchor, AnchorSlot, MenuTarget, SearchFiles, SessionPreview, Shell, ToggleRightPanel,
        tests::window,
    };
    use crate::workspace::Workspace;
    use gpui::{
        AppContext, Bounds, MouseButton, Pixels, Point, TestAppContext, VisualTestContext,
        WindowHandle, point, px, size,
    };

    #[test]
    fn defaults_match_existing_layout() {
        let p = PanelPlaces::default();
        assert_eq!(p.sidebar_side(), PanelSide::Left);
        assert!(!p.is_panel_open());
        assert!(!p.has_visible_tools(ToolHost::Sidebar, &[], &[]));
        assert!(p.has_visible_tools(ToolHost::Panel, &[], &[]));
        assert_eq!(p.selected(ToolHost::Sidebar), None);
        assert_eq!(p.selected(ToolHost::Panel), Some(TOOL_FILES));
        assert_eq!(
            p.visible_tabs(ToolHost::Panel, &[], &[]),
            ["files", "graph", "worktrees"]
        );
        assert_eq!(
            p.tools_in(ToolHost::Panel, &[]),
            ["files", "graph", "worktrees", "changes"]
        );
        assert_eq!(p.buttons_on(PanelSide::Left), []);
        assert_eq!(
            p.buttons_on(PanelSide::Right),
            [
                CornerButton::DiffStat,
                CornerButton::Search,
                CornerButton::PanelToggle
            ]
        );
    }

    #[test]
    fn sidebar_side_toggles_and_reports_changes() {
        let mut p = PanelPlaces::default();
        assert!(!p.set_sidebar_side(PanelSide::Left));
        assert!(p.set_sidebar_side(PanelSide::Right));
        assert_eq!(p.sidebar_side(), PanelSide::Right);
        assert!(!p.set_sidebar_side(PanelSide::Right));
        assert!(p.set_sidebar_side(PanelSide::Left));
        assert_eq!(p.sidebar_side(), PanelSide::Left);
    }

    #[test]
    fn moving_tools_between_hosts_orders_selects_and_falls_back() {
        let mut p = PanelPlaces::default();
        p.set_panel_open(true, &[], &[]);
        p.select(ToolHost::Panel, TOOL_FILES, &[]);

        // Move Explorer to Sidebar: Panel falls back to History (next visible tab).
        p.move_tool(TOOL_FILES, ToolHost::Sidebar, None, &[], &[], &[]);
        assert_eq!(p.host_of(TOOL_FILES), ToolHost::Sidebar);
        assert_eq!(p.selected(ToolHost::Sidebar), Some(TOOL_FILES));
        assert_eq!(p.selected(ToolHost::Panel), Some(TOOL_GRAPH));
        assert!(p.is_panel_open());
        assert_eq!(p.visible_tabs(ToolHost::Sidebar, &[], &[]), ["files"]);
        assert_eq!(
            p.visible_tabs(ToolHost::Panel, &[], &[]),
            ["graph", "worktrees"]
        );

        // Move History to Sidebar before Explorer.
        p.move_tool(
            TOOL_GRAPH,
            ToolHost::Sidebar,
            Some(0),
            &[TOOL_FILES],
            &[],
            &[],
        );
        assert_eq!(
            p.visible_tabs(ToolHost::Sidebar, &[], &[]),
            ["graph", "files"]
        );
        assert_eq!(p.selected(ToolHost::Panel), Some(TOOL_WORKTREES));

        // Reorder within Sidebar: move Explorer before History.
        p.move_tool(
            TOOL_FILES,
            ToolHost::Sidebar,
            Some(0),
            &[TOOL_GRAPH, TOOL_FILES],
            &[],
            &[],
        );
        assert_eq!(
            p.visible_tabs(ToolHost::Sidebar, &[], &[]),
            ["files", "graph"]
        );

        // Move Worktrees to Sidebar -> Panel still has Changes so it falls back
        // to Changes and stays usable.
        p.move_tool(TOOL_WORKTREES, ToolHost::Sidebar, None, &[], &[], &[]);
        assert!(p.has_visible_tools(ToolHost::Panel, &[], &[]));
        assert_eq!(p.selected(ToolHost::Panel), Some(TOOL_CHANGES));

        // Move Changes off Panel too -> Panel has no visible tools, closes, and
        // refuses to open.
        p.move_tool(TOOL_CHANGES, ToolHost::Sidebar, None, &[], &[], &[]);
        assert!(!p.has_visible_tools(ToolHost::Panel, &[], &[]));
        assert!(!p.is_panel_open());
        assert!(!p.set_panel_open(true, &[], &[]));
        assert!(!p.is_panel_open());

        // Move every tool back to Panel -> Sidebar returns to Projects (`None`).
        for key in [TOOL_FILES, TOOL_GRAPH, TOOL_WORKTREES, TOOL_CHANGES] {
            p.move_tool(key, ToolHost::Panel, None, &[], &[], &[]);
        }
        assert_eq!(p.selected(ToolHost::Sidebar), None);
        assert!(!p.has_visible_tools(ToolHost::Sidebar, &[], &[]));
    }

    #[test]
    fn a_section_moves_between_the_list_and_the_panel_and_falls_back() {
        let chats = RailSection::Chats.key();
        let projects = RailSection::Projects.key();
        let shown = [chats, projects];
        let mut p = PanelPlaces::default();
        // Without saved keys, or with one among the sidebar's tools, every
        // section is in the sidebar's list.
        for section in RailSection::ALL {
            assert_eq!(p.host_of(section.key()), ToolHost::Sidebar);
        }
        p.sync_extras(&shown, &[]);
        assert_eq!(p, PanelPlaces::default());
        p.sidebar_order.push(chats.into());
        p.normalize();
        assert_eq!(p, PanelPlaces::default());

        p.move_tool(chats, ToolHost::Panel, Some(0), &[TOOL_FILES], &shown, &[]);
        assert_eq!(p.host_of(chats), ToolHost::Panel);
        assert_eq!(p.host_of(projects), ToolHost::Sidebar);
        assert_eq!(p.selected(ToolHost::Panel), Some(chats));
        assert_eq!(
            p.visible_tabs(ToolHost::Panel, &shown, &[]),
            [chats, "files", "graph", "worktrees"]
        );
        // It is no tool of the sidebar's, and no part of the legacy strip.
        assert!(!p.has_visible_tools(ToolHost::Sidebar, &shown, &[]));
        assert!(!p.legacy_panel_strip().iter().any(|key| is_section(key)));
        let saved = serde_json::to_string(&p).unwrap();
        let mut loaded: PanelPlaces = serde_json::from_str(&saved).unwrap();
        loaded.normalize();
        assert_eq!(loaded, p);

        // Where there are no tools only the sections show, and the selected
        // tool is kept for where it shows again.
        p.select(ToolHost::Panel, TOOL_GRAPH, &shown);
        assert_eq!(p.items_here(ToolHost::Panel, false, &shown, &[]), [chats]);
        assert_eq!(
            p.item_here(ToolHost::Panel, false, &shown, &[]),
            Some(chats)
        );
        assert_eq!(
            p.item_here(ToolHost::Panel, true, &shown, &[]),
            Some(TOOL_GRAPH)
        );
        assert_eq!(p.selected(ToolHost::Panel), Some(TOOL_GRAPH));

        // Without rows it has no tab, but keeps its place.
        p.select(ToolHost::Panel, chats, &shown);
        p.reconcile_selections(&[projects], &[]);
        assert_eq!(p.selected(ToolHost::Panel), Some(TOOL_FILES));
        assert_eq!(p.host_of(chats), ToolHost::Panel);
        assert_eq!(
            p.items_here(ToolHost::Panel, false, &[projects], &[]),
            [""; 0]
        );

        // Back in the sidebar it leaves no tab there.
        p.select(ToolHost::Panel, chats, &shown);
        p.move_tool(chats, ToolHost::Sidebar, None, &[], &shown, &[]);
        assert_eq!(p.host_of(chats), ToolHost::Sidebar);
        assert_eq!(p.selected(ToolHost::Sidebar), None);
        assert_eq!(p.selected(ToolHost::Panel), Some(TOOL_FILES));
        assert_eq!(p, PanelPlaces::default());

        p.move_tool(projects, ToolHost::Panel, None, &[], &shown, &[]);
        p.reset(&shown, &[]);
        assert_eq!(p, PanelPlaces::default());
    }

    #[test]
    fn hidden_only_host_counts_as_having_no_tools_while_changes_still_counts() {
        let mut p = PanelPlaces::default();
        p.set_panel_open(true, &[], &[]);
        // Move Explorer and Changes to Sidebar, leaving only History & Worktrees in Panel.
        p.move_tool(TOOL_FILES, ToolHost::Sidebar, None, &[], &[], &[]);
        p.move_tool(TOOL_CHANGES, ToolHost::Sidebar, None, &[], &[], &[]);
        assert!(p.is_panel_open());
        assert!(p.has_visible_tools(ToolHost::Panel, &[], &[]));

        // Hiding History and Worktrees leaves Panel with ONLY hidden tabs:
        // Panel counts as having no tools, closes, and cannot open.
        let hidden = [TOOL_GRAPH, TOOL_WORKTREES];
        p.reconcile_selections(&[], &hidden);
        assert!(!p.has_visible_tools(ToolHost::Panel, &[], &hidden));
        assert!(!p.is_panel_open());
        assert_eq!(p.selected(ToolHost::Panel), None);
        assert!(!p.set_panel_open(true, &[], &hidden));

        // Moving Changes back to Panel makes Panel have a visible tool again
        // even while History and Worktrees remain hidden.
        p.move_tool(TOOL_CHANGES, ToolHost::Panel, None, &[], &[], &hidden);
        assert!(p.has_visible_tools(ToolHost::Panel, &[], &hidden));
        assert!(p.set_panel_open(true, &[], &hidden));
        assert_eq!(p.selected(ToolHost::Panel), Some(TOOL_CHANGES));
    }

    #[test]
    fn feature_tab_goes_and_returns_at_its_remembered_host_and_slot() {
        let mut p = PanelPlaces::default();
        p.sync_extras(&["scratches"], &[]);
        assert_eq!(p.host_of("scratches"), ToolHost::Panel);
        assert_eq!(
            p.visible_tabs(ToolHost::Panel, &["scratches"], &[]),
            ["files", "graph", "worktrees", "scratches"]
        );

        // Move Scratches to Sidebar and select it.
        p.move_tool(
            "scratches",
            ToolHost::Sidebar,
            None,
            &[],
            &["scratches"],
            &[],
        );
        assert_eq!(p.host_of("scratches"), ToolHost::Sidebar);
        assert_eq!(p.selected(ToolHost::Sidebar), Some("scratches"));

        // Feature tab unregisters: Sidebar returns to Projects (`None`), key stays saved.
        p.sync_extras(&[], &[]);
        assert_eq!(p.selected(ToolHost::Sidebar), None);
        assert!(!p.has_visible_tools(ToolHost::Sidebar, &[], &[]));
        assert!(
            p.raw_order(ToolHost::Sidebar)
                .iter()
                .any(|k| k == "scratches")
        );

        // Feature tab returns in its remembered host (Sidebar).
        p.sync_extras(&["scratches"], &[]);
        assert_eq!(p.host_of("scratches"), ToolHost::Sidebar);
        assert_eq!(
            p.visible_tabs(ToolHost::Sidebar, &["scratches"], &[]),
            ["scratches"]
        );
    }

    #[test]
    fn unknown_tool_and_button_keys_survive_normalize_save_and_load() {
        let mut p = PanelPlaces::default();
        p.sidebar_order.push("future-plugin-tab".into());
        p.left_buttons.push("future-corner-btn".into());
        p.normalize();
        let json = serde_json::to_string(&p).unwrap();
        let mut loaded: PanelPlaces = serde_json::from_str(&json).unwrap();
        loaded.normalize();
        assert!(
            loaded
                .raw_order(ToolHost::Sidebar)
                .iter()
                .any(|k| k == "future-plugin-tab")
        );
        assert!(loaded.left_buttons.iter().any(|k| k == "future-corner-btn"));
    }

    #[test]
    fn reset_restores_defaults_and_keeps_widths() {
        let mut p = PanelPlaces::default();
        p.set_sidebar_side(PanelSide::Right);
        p.set_panel_width(420.);
        p.move_tool(TOOL_FILES, ToolHost::Sidebar, None, &[], &[], &[]);
        p.move_button(CornerButton::Search, PanelSide::Left, None, &[]);
        p.reset(&[], &[]);

        assert_eq!(p.sidebar_side(), PanelSide::Left);
        assert_eq!(p.panel_width(), 420.);
        assert_eq!(p.selected(ToolHost::Sidebar), None);
        assert!(!p.has_visible_tools(ToolHost::Sidebar, &[], &[]));
        assert_eq!(
            p.visible_tabs(ToolHost::Panel, &[], &[]),
            ["files", "graph", "worktrees"]
        );
        assert_eq!(p.buttons_on(PanelSide::Left), []);
        assert_eq!(
            p.buttons_on(PanelSide::Right),
            [
                CornerButton::DiffStat,
                CornerButton::Search,
                CornerButton::PanelToggle
            ]
        );
    }

    #[test]
    fn legacy_workspace_loads_with_existing_tab_order_and_width() {
        let p = PanelPlaces::from_legacy(
            true,
            RightTab::Graph,
            380.,
            &[RightTab::Worktrees, RightTab::Files, RightTab::Graph],
            &[
                "worktrees".into(),
                "scratches".into(),
                "files".into(),
                "graph".into(),
            ],
        );
        assert_eq!(p.sidebar_side(), PanelSide::Left);
        assert!(p.is_panel_open());
        assert_eq!(p.panel_width(), 380.);
        assert_eq!(p.selected(ToolHost::Panel), Some(TOOL_GRAPH));
        assert_eq!(
            p.visible_tabs(ToolHost::Panel, &["scratches"], &[]),
            ["worktrees", "scratches", "files", "graph"]
        );
    }

    #[test]
    fn columns_tile_without_gaps_or_overlap_for_all_sidebar_and_panel_combinations() {
        for sidebar_side in [PanelSide::Left, PanelSide::Right] {
            for sidebar_width in [48., 200., 260.] {
                for right_panel_width in [0., 288.] {
                    for (right_bar_width, left_column_width) in
                        [(0., 0.), (36., 0.), (0., 288.), (36., 288.)]
                    {
                        let cols = WindowColumns::compute(ColumnsInput {
                            window_width: 1400.,
                            sidebar_side,
                            sidebar_width,
                            session_sidebar_width: 0.,
                            left_column_width,
                            right_panel_width,
                            right_bar_width,
                            left_chrome_end: 142.,
                            right_chrome_width: 120.,
                            linux_controls_room: 0.,
                        });
                        assert_eq!(cols.left_sidebar.left, 0.);
                        assert_eq!(cols.left_column.left, cols.left_sidebar.right());
                        assert_eq!(cols.workspace.left, cols.left_column.right());
                        assert_eq!(cols.right_panel.left, cols.workspace.right());
                        assert_eq!(cols.right_bar.left, cols.right_panel.right());
                        assert_eq!(cols.right_sidebar.left, cols.right_bar.right());
                        assert_eq!(cols.right_sidebar.right(), 1400.);
                    }
                }
            }
        }
    }

    // ---- GPUI visual integration tests ----

    pub(in crate::shell) fn setup_window(
        cx: &mut TestAppContext,
    ) -> (WindowHandle<Shell>, VisualTestContext, i64) {
        cx.update(|cx| {
            cx.set_reduce_motion(true);
            crate::popover::bind(cx);
        });
        let (win, a, _) = window(cx);
        let mut visual = VisualTestContext::from_window(win.into(), cx);
        visual.simulate_resize(size(px(1400.), px(900.)));
        win.update(&mut visual, |shell, w, cx| {
            shell.focus_workspace(w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        (win, visual, a)
    }

    pub(in crate::shell) fn drag_hold(
        visual: &mut VisualTestContext,
        from: Point<Pixels>,
        to: Point<Pixels>,
    ) {
        visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(
            from + point(px(10.), px(0.)),
            MouseButton::Left,
            Default::default(),
        );
        visual.run_until_parked();
        visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
    }

    pub(in crate::shell) fn drag_release(visual: &mut VisualTestContext, at: Point<Pixels>) {
        visual.simulate_mouse_up(at, MouseButton::Left, Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
    }

    fn assert_no_left_panel_or_left_bar(visual: &mut VisualTestContext) {
        for forbidden in [
            "left-panel-frame",
            "left-panel-header",
            "left-panel-content",
            "left-panel-resize",
            "left-panel-corner-tabs",
            "left-panel-bar",
            "toggle-left-panel",
            "tool-window-bar-left",
            "left-column-frame",
        ] {
            assert!(
                visual.debug_bounds(forbidden).is_none(),
                "forbidden removed element {forbidden} must not exist"
            );
        }
    }

    #[gpui::test]
    fn defaults_draw_no_sidebar_tab_row_and_no_left_panel_or_left_bar_exists(
        cx: &mut TestAppContext,
    ) {
        let (win, mut visual, _) = setup_window(cx);
        assert!(visual.debug_bounds("sidebar-tool-tabs").is_none());
        assert_no_left_panel_or_left_bar(&mut visual);

        // Even with Explorer moved to Sidebar and Tool Window Bar enabled, no
        // left panel, left toggle, or left icon bar exists.
        win.update(&mut visual, |shell, w, cx| {
            shell.move_tool_to_host(TOOL_FILES, ToolHost::Sidebar, None, &[], w, cx);
            shell.workspace.preferences.tool_window_bar = true;
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("sidebar-tool-tabs").is_some());
        assert!(visual.debug_bounds("tool-window-bar").is_some());
        // Explorer is in the sidebar, so it has no icon in the bar.
        assert!(visual.debug_bounds("tool-bar-files").is_none());
        assert!(visual.debug_bounds("tool-bar-graph").is_some());
        assert!(visual.debug_bounds("tool-bar-terminal").is_some());
        assert_no_left_panel_or_left_bar(&mut visual);
    }

    #[gpui::test]
    fn dragging_explorer_into_open_and_closed_sidebar_and_back_to_position(
        cx: &mut TestAppContext,
    ) {
        let (win, mut visual, _) = setup_window(cx);
        win.update(&mut visual, |shell, w, cx| {
            shell.set_right_panel_open(true, w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        // 1. Drag Explorer tab from panel header onto the open sidebar.
        let explorer_tab = visual
            .debug_bounds("right-panel-explorer")
            .unwrap()
            .center();
        let rail_center = visual.debug_bounds("project-rail-frame").unwrap().center();
        drag_hold(&mut visual, explorer_tab, rail_center);
        assert!(visual.debug_bounds("layout-drop-highlight").is_some());
        assert_no_left_panel_or_left_bar(&mut visual);
        drag_release(&mut visual, rail_center);

        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Sidebar);
            assert_eq!(shell.sidebar_active_tool(cx), Some(RightTab::Files));
            assert!(shell.workspace.right_panel_open);
            assert_eq!(shell.panel_selected_tab(cx), Some(RightTab::Graph));
        })
        .unwrap();
        assert!(visual.debug_bounds("sidebar-tool-tabs").is_some());
        assert!(visual.debug_bounds("sidebar-tab-projects").is_some());
        assert!(visual.debug_bounds("sidebar-tab-explorer").is_some());
        assert_no_left_panel_or_left_bar(&mut visual);

        // 2. Drag Explorer back to the panel header between History and Worktrees.
        let sidebar_explorer = visual
            .debug_bounds("sidebar-tab-explorer")
            .unwrap()
            .center();
        let right_worktrees = visual.debug_bounds("right-panel-worktrees").unwrap();
        let before_worktrees = point(right_worktrees.left() + px(2.), right_worktrees.center().y);
        drag_hold(&mut visual, sidebar_explorer, before_worktrees);
        assert!(visual.debug_bounds("layout-drop-line").is_some());
        drag_release(&mut visual, before_worktrees);

        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Panel);
            assert_eq!(shell.panel_selected_tab(cx), Some(RightTab::Files));
            assert_eq!(shell.sidebar_active_tool(cx), None);
            assert_eq!(
                shell
                    .workspace
                    .panel_places
                    .visible_tabs(ToolHost::Panel, &[], &[]),
                ["graph", "files", "worktrees"]
            );
        })
        .unwrap();
        assert!(visual.debug_bounds("sidebar-tool-tabs").is_none());

        // 3. Close the sidebar, then drag Explorer from the panel onto the
        //    closed sidebar: its icon takes that place in the rail, which stays
        //    closed, and a click opens Explorer.
        win.update(&mut visual, |shell, w, cx| {
            shell.toggle_primary_sidebar(w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        let explorer_tab = visual
            .debug_bounds("right-panel-explorer")
            .unwrap()
            .center();
        let closed_rail = visual.debug_bounds("project-rail-frame").unwrap().center();
        drag_hold(&mut visual, explorer_tab, closed_rail);
        assert!(visual.debug_bounds("layout-drop-highlight").is_some());
        drag_release(&mut visual, closed_rail);
        win.update(&mut visual, |shell, _, _| {
            assert!(!shell.workspace.project_rail_open);
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Sidebar);
        })
        .unwrap();
        let icon = visual.debug_bounds("rail-workspace-files").unwrap();
        visual.simulate_click(icon.center(), Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();

        win.update(&mut visual, |shell, _, cx| {
            assert!(shell.workspace.project_rail_open);
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Sidebar);
            assert_eq!(shell.sidebar_active_tool(cx), Some(RightTab::Files));
        })
        .unwrap();

        // 4. Close panel, drag Explorer to the right 120px edge strip -> opens panel.
        win.update(&mut visual, |shell, w, cx| {
            shell.set_right_panel_open(false, w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        let sidebar_explorer = visual
            .debug_bounds("sidebar-tab-explorer")
            .unwrap()
            .center();
        let ws = visual.debug_bounds("main-pane-frame").unwrap();
        let right_strip = point(ws.right() - px(40.), px(200.));
        drag_hold(&mut visual, sidebar_explorer, right_strip);
        assert!(visual.debug_bounds("layout-drop-strip-right").is_some());
        assert!(visual.debug_bounds("layout-drop-strip-left").is_some());
        assert!(visual.debug_bounds("layout-drop-highlight").is_some());
        drag_release(&mut visual, right_strip);
        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Panel);
            assert!(shell.workspace.right_panel_open);
            assert_eq!(shell.panel_selected_tab(cx), Some(RightTab::Files));
        })
        .unwrap();
    }

    #[gpui::test]
    fn both_hosts_open_enable_both_views_and_sidebar_tab_switch_enables_and_saves(
        cx: &mut TestAppContext,
    ) {
        let (win, mut visual, _) = setup_window(cx);
        // Add enough projects to scroll the list and expand one project.
        win.update(&mut visual, |shell, w, cx| {
            shell.workspace.add_project("/work/second-project");
            for i in 0..30 {
                shell
                    .workspace
                    .add_project(&format!("/work/extra-project-{i}"));
            }
            shell
                .workspace
                .project_rail_expanded
                .insert("/work/second-project".into());
            shell.set_right_panel_open(true, w, cx);
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        let scroll_before = win
            .update(&mut visual, |shell, _, cx| {
                shell.scroll_project_rail(px(100.), px(24.), cx);
                shell.project_rail_list.state.logical_scroll_top()
            })
            .unwrap();
        assert!(scroll_before.item_ix > 0 || scroll_before.offset_in_item > px(0.));

        // Move Explorer into Sidebar while History is open in Panel.
        win.update(&mut visual, |shell, w, cx| {
            shell.move_tool_to_host(TOOL_FILES, ToolHost::Sidebar, None, &[], w, cx);
            shell.move_tool_to_host(TOOL_WORKTREES, ToolHost::Sidebar, None, &[], w, cx);
            // Select Explorer in Sidebar (while sidebar is ALREADY open — tests Bug a!)
            shell.open_tool(RightTab::Files, false, w, cx);
            // Select History in Panel (while panel is ALREADY open — tests Bug a!)
            shell.open_tool(RightTab::Graph, false, w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        assert!(visual.debug_bounds("sidebar-tool-pane").is_some());
        assert!(visual.debug_bounds("right-panel-frame").is_some());
        win.update(&mut visual, |shell, _, cx| {
            let panel = shell.right_panel.as_ref().unwrap().read(cx);
            assert!(
                panel.explorer.read(cx).is_enabled(),
                "Explorer enabled in Sidebar"
            );
            assert!(
                panel.history.read(cx).is_enabled(),
                "History enabled in Panel"
            );
            // Bug a: selection into an already-open host persisted to store.
            let saved = super::super::locked(&shell.store)
                .unwrap()
                .ui_state()
                .unwrap()
                .expect("ui_state persisted");
            let restored = Workspace::restore(Some(&saved), &[], "/work/monocode");
            assert_eq!(
                restored.panel_places.selected(ToolHost::Sidebar),
                Some(TOOL_FILES)
            );
            assert_eq!(
                restored.panel_places.selected(ToolHost::Panel),
                Some(TOOL_GRAPH)
            );
        })
        .unwrap();

        // Click "Projects" tab in sidebar: list returns with its scroll
        // position and expanded row intact, Explorer disables, and state saves.
        let projects_tab = visual
            .debug_bounds("sidebar-tab-projects")
            .unwrap()
            .center();
        visual.simulate_click(projects_tab, Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(shell.sidebar_active_tool(cx), None);
            let panel = shell.right_panel.as_ref().unwrap().read(cx);
            assert!(!panel.explorer.read(cx).is_enabled());
            assert!(panel.history.read(cx).is_enabled());
            assert!(
                shell
                    .workspace
                    .project_rail_expanded
                    .contains("/work/second-project")
            );
            let scroll_after = shell.project_rail_list.state.logical_scroll_top();
            assert_eq!(scroll_after.item_ix, scroll_before.item_ix);
            assert_eq!(scroll_after.offset_in_item, scroll_before.offset_in_item);
            let saved = super::super::locked(&shell.store)
                .unwrap()
                .ui_state()
                .unwrap()
                .unwrap();
            let restored = Workspace::restore(Some(&saved), &[], "/work/monocode");
            assert_eq!(restored.panel_places.selected(ToolHost::Sidebar), None);
        })
        .unwrap();

        // Click Explorer tab in sidebar: Explorer re-enables and saves.
        let explorer_tab = visual
            .debug_bounds("sidebar-tab-explorer")
            .unwrap()
            .center();
        visual.simulate_click(explorer_tab, Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(shell.sidebar_active_tool(cx), Some(RightTab::Files));
            let panel = shell.right_panel.as_ref().unwrap().read(cx);
            assert!(panel.explorer.read(cx).is_enabled());
            let saved = super::super::locked(&shell.store)
                .unwrap()
                .ui_state()
                .unwrap()
                .unwrap();
            let restored = Workspace::restore(Some(&saved), &[], "/work/monocode");
            assert_eq!(
                restored.panel_places.selected(ToolHost::Sidebar),
                Some(TOOL_FILES)
            );
        })
        .unwrap();
    }

    #[gpui::test]
    fn right_panel_hidden_and_extras_never_clobber_other_host_selection(cx: &mut TestAppContext) {
        // Tests Bug b: `RightPanel::sync_extras` / `set_tab_hidden` must NOT
        // call `select(RightTab::Files)` when Explorer lives in Sidebar.
        let (win, mut visual, _) = setup_window(cx);
        cx.update(|cx| {
            let view = cx.new(|_| gpui::Empty);
            crate::code_shell::panel_tabs::show(
                crate::code_shell::panel_tabs::PanelTab {
                    id: "bugb-extra",
                    title: "Extra",
                    icon: "layers-01",
                    view: view.into(),
                    focus: None,
                    closable: true,
                    on_close: None,
                },
                cx,
            );
        });
        visual.run_until_parked();

        win.update(&mut visual, |shell, w, cx| {
            shell.set_right_panel_open(true, w, cx);
            shell.move_tool_to_host(TOOL_FILES, ToolHost::Sidebar, None, &[], w, cx);
            // Return sidebar to Projects (`None`) while Panel selects `bugb-extra`.
            shell.select_sidebar_list(w, cx);
            shell.open_tool(RightTab::Extra(ExtraTab("bugb-extra")), false, w, cx);
        })
        .unwrap();
        visual.run_until_parked();

        // Remove the extra tab -> Panel falls back via `PanelPlaces` to Graph
        // (NOT Files!), and Sidebar stays on Projects (`None`, NOT changed to Files!).
        cx.update(|cx| crate::code_shell::panel_tabs::remove("bugb-extra", cx));
        visual.run_until_parked();
        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(shell.sidebar_active_tool(cx), None);
            assert_eq!(shell.panel_selected_tab(cx), Some(RightTab::Graph));
            // Hide Graph via RightPanel::set_tab_hidden -> Panel falls back to
            // Worktrees, and Sidebar STILL stays on Projects (`None`).
            let panel = shell.right_panel.clone().unwrap();
            panel.update(cx, |p, cx| p.set_tab_hidden(RightTab::Graph, true, cx));
        })
        .unwrap();
        visual.run_until_parked();
        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(shell.sidebar_active_tool(cx), None);
            assert_eq!(shell.panel_selected_tab(cx), Some(RightTab::Worktrees));
        })
        .unwrap();
    }

    #[gpui::test]
    fn icon_bar_drag_with_hidden_bar_icons_inserts_at_exact_visible_position(
        cx: &mut TestAppContext,
    ) {
        // Tests Bug c: `icon_bar_insert_point` and `move_tool` share one
        // visible-icons list when `tool_bar_hidden` hides a bar icon.
        let (win, mut visual, _) = setup_window(cx);
        win.update(&mut visual, |shell, w, cx| {
            shell.workspace.preferences.tool_window_bar = true;
            // Hide History from the bar; visible icons are [files, worktrees, changes].
            shell.workspace.preferences.tool_bar_hidden = vec![TOOL_GRAPH.into()];
            // Move Explorer to Sidebar so visible bar icons are [worktrees, changes].
            shell.move_tool_to_host(TOOL_FILES, ToolHost::Sidebar, None, &[], w, cx);
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        // Drag Explorer from Sidebar onto the icon bar just above Changes
        // (visible index 1: between Worktrees and Changes, NOT before Worktrees!).
        let sidebar_explorer = visual
            .debug_bounds("sidebar-tab-explorer")
            .unwrap()
            .center();
        let bar_changes = visual.debug_bounds("tool-bar-changes").unwrap();
        let above_changes = point(bar_changes.center().x, bar_changes.top() + px(2.));
        drag_hold(&mut visual, sidebar_explorer, above_changes);
        assert!(visual.debug_bounds("layout-drop-line").is_some());
        drag_release(&mut visual, above_changes);

        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(
                shell.visible_bar_tool_keys(cx),
                ["worktrees", "files", "changes"]
            );
        })
        .unwrap();
    }

    #[gpui::test]
    fn host_with_only_hidden_tabs_counts_as_empty_and_direct_open_unhides(cx: &mut TestAppContext) {
        // Tests Bug d: a host holding only hidden built-in tabs has no visible
        // tools, closes / hides toggle / hides sidebar tab row, and direct open
        // unhides the tool.
        let (win, mut visual, _) = setup_window(cx);
        win.update(&mut visual, |shell, w, cx| {
            shell.set_right_panel_open(true, w, cx);
            shell.move_tool_to_host(TOOL_FILES, ToolHost::Sidebar, None, &[], w, cx);
            shell.move_tool_to_host(TOOL_CHANGES, ToolHost::Sidebar, None, &[], w, cx);
            // Hide Graph and Worktrees (the only tools left in Panel).
            let panel = shell.right_panel.clone().unwrap();
            panel.update(cx, |p, cx| {
                p.set_tab_hidden(RightTab::Graph, true, cx);
                p.set_tab_hidden(RightTab::Worktrees, true, cx);
            });
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        assert!(visual.debug_bounds("right-panel-frame").is_none());
        assert!(visual.debug_bounds("toggle-right-panel").is_none());
        win.update(&mut visual, |shell, w, cx| {
            assert!(!shell.workspace.right_panel_open);
            assert!(!shell.panel_has_tools(cx));
            shell.toggle_right_panel(w, cx);
            assert!(
                !shell.workspace.right_panel_open,
                "panel with only hidden tabs cannot be opened"
            );
            // Opening a hidden tool directly unhides it and opens its host.
            shell.open_tool(RightTab::Graph, false, w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        assert!(visual.debug_bounds("right-panel-frame").is_some());
        assert!(visual.debug_bounds("toggle-right-panel").is_some());
        win.update(&mut visual, |shell, _, cx| {
            assert!(shell.workspace.right_panel_open);
            assert_eq!(shell.panel_selected_tab(cx), Some(RightTab::Graph));
            assert!(
                !shell
                    .workspace
                    .right_panel_hidden
                    .contains(&RightTab::Graph)
            );
        })
        .unwrap();

        // Now move only hidden Worktrees to Sidebar (with Explorer & Changes
        // back in Panel) -> Sidebar draws NO tab row.
        win.update(&mut visual, |shell, w, cx| {
            shell.reset_panel_layout(w, cx);
            let panel = shell.right_panel.clone().unwrap();
            panel.update(cx, |p, cx| p.set_tab_hidden(RightTab::Worktrees, true, cx));
            shell.workspace.panel_places.sidebar_order = vec![TOOL_WORKTREES.into()];
            shell
                .workspace
                .panel_places
                .panel_order
                .retain(|k| k != TOOL_WORKTREES);
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("sidebar-tool-tabs").is_none());
    }

    #[gpui::test]
    fn drop_overlay_draws_nothing_where_drops_are_refused(cx: &mut TestAppContext) {
        // Tests Bug e: `layout_drag_overlay` and `hit_test_layout_drag` share
        // one predicate, so Chats, Mono, Settings, and non-Git draw no drop areas.
        let (win, mut visual, _) = setup_window(cx);
        let tool_kind = DragKind::Tool {
            key: TOOL_FILES.into(),
        };

        // 1. Chats.
        win.update(&mut visual, |shell, _, cx| {
            shell.workspace.set_chats("/work/chats".into());
            shell.workspace.project = "/work/chats".into();
            shell.layout_drag.kind = Some(tool_kind.clone());
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("layout-drop-strip-right").is_none());
        assert!(visual.debug_bounds("layout-drop-highlight").is_none());
        win.update(&mut visual, |shell, _, cx| {
            assert!(!shell.can_drop_layout_item(&tool_kind, cx));
            // Restore project.
            shell.workspace.project = "/work/monocode".into();
            shell.layout_drag.clear();
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();

        // 2. Settings filling window.
        win.update(&mut visual, |shell, w, cx| {
            shell.open_settings(crate::settings::Section::General, w, cx);
            shell.layout_drag.kind = Some(tool_kind.clone());
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("layout-drop-strip-right").is_none());
        win.update(&mut visual, |shell, w, cx| {
            assert!(!shell.can_drop_layout_item(&tool_kind, cx));
            shell.close_settings(w, cx);
            shell.layout_drag.clear();
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();

        // 3. Active Mono in front.
        win.update(&mut visual, |shell, w, cx| {
            shell
                .mono_manager()
                .update(cx, |m, cx| m.create(Vec::new(), w, cx));
        })
        .unwrap();
        visual.run_until_parked();
        win.update(&mut visual, |shell, _, cx| {
            assert!(shell.mono_active(cx));
            shell.layout_drag.kind = Some(tool_kind.clone());
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("layout-drop-strip-right").is_none());
        win.update(&mut visual, |shell, _, cx| {
            assert!(!shell.can_drop_layout_item(&tool_kind, cx));
            shell.layout_drag.clear();
            shell.mono_manager().update(cx, |m, cx| m.close(cx));
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();

        // 4. Project without Git.
        win.update(&mut visual, |shell, _, cx| {
            shell.git.update(cx, |g, cx| g.set_project("~".into(), cx));
            shell.layout_drag.kind = Some(tool_kind.clone());
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        win.update(&mut visual, |shell, _, cx| {
            if !shell.git.read(cx).available() {
                assert!(!shell.can_drop_layout_item(&tool_kind, cx));
            }
            shell.layout_drag.clear();
        })
        .unwrap();
    }

    #[gpui::test]
    fn dragging_sidebar_by_toggle_and_closed_room_and_row_drag_keeps_reordering(
        cx: &mut TestAppContext,
    ) {
        let (win, mut visual, _) = setup_window(cx);
        win.update(&mut visual, |shell, _, cx| {
            shell.workspace.add_project("/work/second-project");
            for i in 0..30 {
                shell
                    .workspace
                    .add_project(&format!("/work/extra-project-{i}"));
            }
            shell
                .workspace
                .project_rail_expanded
                .insert("/work/second-project".into());
            shell.workspace.project_rail_width = 276.;
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        let scroll_before = win
            .update(&mut visual, |shell, _, cx| {
                shell.scroll_project_rail(px(100.), px(16.), cx);
                shell.project_rail_list.state.logical_scroll_top()
            })
            .unwrap();
        assert!(scroll_before.item_ix > 0 || scroll_before.offset_in_item > px(0.));
        visual.run_until_parked();
        visual.refresh().unwrap();

        // Drag the open sidebar by its toggle to the right edge.
        let toggle = visual.debug_bounds("toggle-sidebar").unwrap().center();
        let right_edge = point(px(1360.), px(200.));
        drag_hold(&mut visual, toggle, right_edge);
        let highlight = visual.debug_bounds("layout-drop-highlight").unwrap();
        assert!((highlight.right() - px(1400.)).abs() <= px(1.));
        assert!((highlight.size.width - px(276.)).abs() <= px(1.));
        drag_release(&mut visual, right_edge);

        let rail = visual.debug_bounds("project-rail-frame").unwrap();
        let main = visual.debug_bounds("main-pane-frame").unwrap();
        assert!((rail.right() - px(1400.)).abs() <= px(1.));
        assert_eq!(main.left(), px(0.));
        assert_eq!(rail.size.width, px(276.));
        win.update(&mut visual, |shell, _, _| {
            assert_eq!(shell.sidebar_side(), PanelSide::Right);
            assert!(
                shell
                    .workspace
                    .project_rail_expanded
                    .contains("/work/second-project")
            );
            let scroll_after = shell.project_rail_list.state.logical_scroll_top();
            assert_eq!(scroll_after.item_ix, scroll_before.item_ix);
            assert_eq!(scroll_after.offset_in_item, scroll_before.offset_in_item);
        })
        .unwrap();

        // Resize handle on the right sidebar widens it to the left.
        let handle = visual.debug_bounds("project-rail-resize").unwrap().center();
        let dragged = handle - point(px(30.), px(0.));
        visual.simulate_mouse_down(handle, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(dragged, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(dragged, MouseButton::Left, Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        win.update(&mut visual, |shell, _, _| {
            assert_eq!(shell.workspace.project_rail_width, 306.);
        })
        .unwrap();

        // Dragging a project row still reorders projects and does NOT move the sidebar.
        let (p0, p1) = win
            .update(&mut visual, |shell, _, _| {
                let projects: Vec<String> = shell
                    .workspace
                    .projects
                    .iter()
                    .filter(|p| !shell.workspace.is_chats(p))
                    .cloned()
                    .collect();
                (projects[0].clone(), projects[1].clone())
            })
            .unwrap();
        let name = |row: Bounds<Pixels>| point(row.left() + px(40.), row.center().y);
        let row0 = name(visual.debug_bounds("rail-project-button-0").unwrap());
        let row1 = name(visual.debug_bounds("rail-project-button-1").unwrap());
        visual.simulate_mouse_down(row0, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(row1, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(row1, MouseButton::Left, Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        win.update(&mut visual, |shell, _, _| {
            assert_eq!(shell.sidebar_side(), PanelSide::Right);
            let after: Vec<String> = shell
                .workspace
                .projects
                .iter()
                .filter(|p| !shell.workspace.is_chats(p))
                .cloned()
                .collect();
            assert_eq!(after[0], p1);
            assert_eq!(after[1], p0);
        })
        .unwrap();

        // Close sidebar and drag it back to the left from its empty room.
        win.update(&mut visual, |shell, w, cx| {
            shell.toggle_primary_sidebar(w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        let compact_room = visual
            .debug_bounds("project-rail-compact-room")
            .unwrap()
            .center();
        let left_edge = point(px(30.), px(200.));
        drag_hold(&mut visual, compact_room, left_edge);
        assert!(visual.debug_bounds("layout-drop-highlight").is_some());
        drag_release(&mut visual, left_edge);
        win.update(&mut visual, |shell, _, _| {
            assert_eq!(shell.sidebar_side(), PanelSide::Left);
            assert!(!shell.workspace.project_rail_open);
        })
        .unwrap();
        let rail = visual.debug_bounds("project-rail-frame").unwrap();
        assert_eq!(rail.left(), px(0.));
    }

    #[gpui::test]
    fn escape_outside_release_and_non_panel_edge_change_nothing_and_clicks_stay_clicks(
        cx: &mut TestAppContext,
    ) {
        let (win, mut visual, _) = setup_window(cx);
        win.update(&mut visual, |shell, w, cx| {
            shell.set_sidebar_side(PanelSide::Right, cx);
            shell.set_right_panel_open(true, w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        // With the sidebar on the right, the workspace's left edge opens the
        // left column, as with it on the left. It brings no second bar.
        let explorer = visual
            .debug_bounds("right-panel-explorer")
            .unwrap()
            .center();
        let left_ws_edge = point(px(30.), px(200.));
        drag_hold(&mut visual, explorer, left_ws_edge);
        assert!(visual.debug_bounds("layout-drop-highlight").is_some());
        assert!(visual.debug_bounds("layout-drop-strip-left").is_some());
        drag_release(&mut visual, left_ws_edge);
        assert!(visual.debug_bounds("tool-window-bar-left").is_none());
        win.update(&mut visual, |shell, w, cx| {
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Column);
            shell.move_tool_to_host(TOOL_FILES, ToolHost::Panel, Some(0), &[TOOL_GRAPH], w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("left-column-frame").is_none());

        // Escape cancels an active drag over the sidebar.
        let explorer = visual
            .debug_bounds("right-panel-explorer")
            .unwrap()
            .center();
        let rail_center = visual.debug_bounds("project-rail-frame").unwrap().center();
        drag_hold(&mut visual, explorer, rail_center);
        assert!(visual.debug_bounds("layout-drop-highlight").is_some());
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("layout-drop-highlight").is_none());
        drag_release(&mut visual, rail_center);
        win.update(&mut visual, |shell, _, _| {
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Panel);
        })
        .unwrap();

        // Click on History tab selects History; click on sidebar toggle closes sidebar.
        let history = visual.debug_bounds("right-panel-history").unwrap().center();
        visual.simulate_click(history, Default::default());
        visual.run_until_parked();
        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(shell.panel_selected_tab(cx), Some(RightTab::Graph));
        })
        .unwrap();
        let toggle = visual.debug_bounds("toggle-sidebar").unwrap().center();
        visual.simulate_click(toggle, Default::default());
        visual.run_until_parked();
        win.update(&mut visual, |shell, _, _| {
            assert!(!shell.workspace.project_rail_open);
            assert_eq!(shell.sidebar_side(), PanelSide::Right);
        })
        .unwrap();
    }

    #[gpui::test]
    fn narrowest_sidebar_and_narrow_window_geometry_without_overlap(cx: &mut TestAppContext) {
        let (win, mut visual, _) = setup_window(cx);
        // Put 3 tools in Sidebar so its tab row has 4 tabs (Projects + 3 tools)
        // and test at the narrowest sidebar width (200px) and in a narrow window.
        win.update(&mut visual, |shell, w, cx| {
            shell.workspace.project_rail_width = crate::workspace::PROJECT_RAIL_MIN_WIDTH;
            shell.move_tool_to_host(TOOL_FILES, ToolHost::Sidebar, None, &[], w, cx);
            shell.move_tool_to_host(TOOL_WORKTREES, ToolHost::Sidebar, None, &[], w, cx);
            shell.move_tool_to_host(TOOL_CHANGES, ToolHost::Sidebar, None, &[], w, cx);
            shell.open_tool(RightTab::Files, false, w, cx);
        })
        .unwrap();

        for vw in [1400., 860.] {
            visual.simulate_resize(size(px(vw), px(760.)));
            for sidebar_side in [PanelSide::Left, PanelSide::Right] {
                for rail_open in [true, false] {
                    for panel_open in [false, true] {
                        win.update(&mut visual, |shell, w, cx| {
                            shell.set_sidebar_side(sidebar_side, cx);
                            shell.workspace.project_rail_open = rail_open;
                            shell.set_right_panel_open(panel_open, w, cx);
                            shell.invalidate_chrome(cx);
                            cx.notify();
                        })
                        .unwrap();
                        visual.run_until_parked();
                        visual.refresh().unwrap();

                        assert_no_left_panel_or_left_bar(&mut visual);
                        let rail = visual.debug_bounds("project-rail-frame").unwrap();
                        let main = visual.debug_bounds("main-pane-frame").unwrap();
                        let right = visual.debug_bounds("right-panel-frame");

                        match sidebar_side {
                            PanelSide::Left => {
                                assert_eq!(rail.left(), px(0.));
                                assert!((main.left() - rail.right()).abs() <= px(1.));
                                if let Some(rp) = right {
                                    assert!((rp.left() - main.right()).abs() <= px(1.));
                                    assert!((rp.right() - px(vw)).abs() <= px(1.));
                                } else {
                                    assert!((main.right() - px(vw)).abs() <= px(1.));
                                }
                            }
                            PanelSide::Right => {
                                assert_eq!(main.left(), px(0.));
                                assert!((rail.right() - px(vw)).abs() <= px(1.));
                                if let Some(rp) = right {
                                    assert!((rp.left() - main.right()).abs() <= px(1.));
                                    assert!((rail.left() - rp.right()).abs() <= px(1.));
                                } else {
                                    assert!((rail.left() - main.right()).abs() <= px(1.));
                                }
                            }
                        }

                        // When sidebar is open, every sidebar tool tab fits
                        // inside the narrowest sidebar without overlapping
                        // its neighbours or another column.
                        if rail_open {
                            let tab_ids = [
                                "sidebar-tab-projects",
                                "sidebar-tab-explorer",
                                "sidebar-tab-worktrees",
                                "sidebar-tab-changes",
                            ];
                            let mut prev_right = rail.left();
                            for id in tab_ids {
                                let b = visual.debug_bounds(id).unwrap_or_else(|| {
                                    panic!("missing {id} at vw={vw}, side={sidebar_side:?}")
                                });
                                assert!(
                                    b.left() >= prev_right - px(0.5),
                                    "{id} overlaps previous tab at vw={vw}"
                                );
                                assert!(
                                    b.right() <= rail.right() + px(0.5),
                                    "{id} overflows narrowest sidebar at vw={vw}"
                                );
                                prev_right = b.right();
                            }
                        }

                        // Panel header tabs stay clear of navigation and corner buttons.
                        if panel_open && let Some(hist) = visual.debug_bounds("right-panel-history")
                        {
                            let nav_end = visual.debug_bounds("visit-forward").unwrap().right();
                            assert!(hist.left() >= nav_end);
                            if let Some(diff) = visual.debug_bounds("project-diff-stat") {
                                assert!(hist.right() <= diff.left());
                            }
                        }
                    }
                }
            }
        }
    }

    #[gpui::test]
    fn chats_browser_mode_and_mono_hide_sidebar_tool_tabs_and_restore_afterwards(
        cx: &mut TestAppContext,
    ) {
        let (win, mut visual, session_a) = setup_window(cx);
        win.update(&mut visual, |shell, w, cx| {
            shell.set_sidebar_side(PanelSide::Right, cx);
            shell.move_tool_to_host(TOOL_FILES, ToolHost::Sidebar, None, &[], w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("sidebar-tool-tabs").is_some());

        // 1. Switching to Chats hides sidebar tool tabs and disables Explorer;
        //    returning to a Git project restores Explorer in the sidebar.
        win.update(&mut visual, |shell, _, cx| {
            shell.workspace.set_chats("/work/chats".into());
            shell.workspace.project = "/work/chats".into();
            shell.sync_right_panel(cx);
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("sidebar-tool-tabs").is_none());
        win.update(&mut visual, |shell, _, cx| {
            assert!(
                !shell
                    .right_panel
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .explorer
                    .read(cx)
                    .is_enabled()
            );
            shell.workspace.project = "/work/monocode".into();
            shell.sync_right_panel(cx);
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("sidebar-tool-tabs").is_some());
        win.update(&mut visual, |shell, _, cx| {
            assert!(
                shell
                    .right_panel
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .explorer
                    .read(cx)
                    .is_enabled()
            );
        })
        .unwrap();

        // 2. Switching to Browser mode disables Explorer and keeps sidebar on the
        //    right; returning to Dev mode restores Explorer.
        win.update(&mut visual, |shell, w, cx| {
            shell.set_mode(crate::modes::AppMode::Browser, w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        win.update(&mut visual, |shell, w, cx| {
            assert_eq!(shell.sidebar_side(), PanelSide::Right);
            assert!(
                !shell
                    .right_panel
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .explorer
                    .read(cx)
                    .is_enabled()
            );
            shell.set_mode(crate::modes::AppMode::Dev, w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(shell.sidebar_side(), PanelSide::Right);
            assert_eq!(shell.sidebar_active_tool(cx), Some(RightTab::Files));
            assert!(
                shell
                    .right_panel
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .explorer
                    .read(cx)
                    .is_enabled()
            );
        })
        .unwrap();

        // 3. Opening a Mono hides sidebar tool tabs & disables Explorer;
        //    switching back to the session restores them.
        win.update(&mut visual, |shell, w, cx| {
            shell
                .mono_manager()
                .update(cx, |m, cx| m.create(Vec::new(), w, cx));
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("sidebar-tool-tabs").is_none());
        win.update(&mut visual, |shell, w, cx| {
            assert!(shell.mono_active(cx));
            assert!(
                !shell
                    .right_panel
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .explorer
                    .read(cx)
                    .is_enabled()
            );
            shell.open(session_a, w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("sidebar-tool-tabs").is_some());
        win.update(&mut visual, |shell, _, cx| {
            assert!(
                shell
                    .right_panel
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .explorer
                    .read(cx)
                    .is_enabled()
            );
        })
        .unwrap();

        // 4. With sidebar on the right, compact Sessions list and session
        //    preview both stay inside the window.
        win.update(&mut visual, |shell, _, cx| {
            shell.workspace.project_rail_open = false;
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        win.update(&mut visual, |shell, w, cx| {
            let anchor = Anchor::Slot(shell.rail_sessions_anchor.clone());
            shell.open_menu(MenuTarget::RailSessions, anchor, w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        let menu = win
            .update(&mut visual, |shell, _, cx| {
                shell
                    .menu
                    .as_ref()
                    .and_then(|open| open.menu.read(cx).surface_region().get())
            })
            .unwrap()
            .expect("rail sessions menu rendered");
        assert!(menu.left() >= px(0.) && menu.right() <= px(1400.));

        win.update(&mut visual, |shell, w, cx| {
            shell.close_menu(cx);
            shell.workspace.project_rail_open = true;
            shell.select_sidebar_list(w, cx);
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        let rail_bounds = visual.debug_bounds("project-rail-frame").unwrap();
        win.update(&mut visual, |shell, _, cx| {
            let anchor = AnchorSlot::default();
            anchor.set(Some(Bounds::new(
                point(rail_bounds.left() + px(8.), px(260.)),
                size(rail_bounds.size.width - px(16.), px(28.)),
            )));
            shell.session_preview = Some(SessionPreview {
                id: session_a,
                data: None,
                anchor,
                surface: AnchorSlot::default(),
            });
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        let preview_bounds = win
            .update(&mut visual, |shell, _, _| {
                shell.session_preview.as_ref().and_then(|p| p.surface.get())
            })
            .unwrap()
            .expect("session preview rendered");
        assert!(preview_bounds.left() >= px(0.));
        assert!(preview_bounds.right() <= px(1400.));
    }

    #[gpui::test]
    fn shortcuts_diff_stat_reveal_and_compact_icons_follow_host_and_second_press_returns_to_projects(
        cx: &mut TestAppContext,
    ) {
        let (win, mut visual, _) = setup_window(cx);
        cx.update(|cx| {
            let view = cx.new(|_| gpui::Empty);
            crate::code_shell::panel_tabs::show(
                crate::code_shell::panel_tabs::PanelTab {
                    id: "test-extra",
                    title: "Test Extra",
                    icon: "layers-01",
                    view: view.into(),
                    focus: None,
                    closable: true,
                    on_close: None,
                },
                cx,
            );
        });
        visual.run_until_parked();

        win.update(&mut visual, |shell, w, cx| {
            shell.move_tool_to_host(TOOL_FILES, ToolHost::Sidebar, None, &[], w, cx);
            shell.move_tool_to_host(TOOL_CHANGES, ToolHost::Sidebar, None, &[], w, cx);
            shell.move_tool_to_host("test-extra", ToolHost::Sidebar, None, &[], w, cx);
            shell.select_sidebar_list(w, cx);
            shell.set_right_panel_open(false, w, cx);
            shell.workspace.project_rail_open = false;
            shell.focus_workspace(w, cx);
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        // 1. Explorer shortcut (`SearchFiles`) opens the closed sidebar with Explorer selected.
        visual.dispatch_action(SearchFiles);
        visual.run_until_parked();
        win.update(&mut visual, |shell, w, cx| {
            assert!(shell.workspace.project_rail_open);
            assert!(!shell.workspace.right_panel_open);
            assert_eq!(shell.sidebar_active_tool(cx), Some(RightTab::Files));
            shell.workspace.project_rail_open = false;
            shell.select_sidebar_list(w, cx);
            shell.invalidate_chrome(cx);
            cx.notify();
            shell.focus_workspace(w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        // 2. Diff stat opens Changes in the sidebar; a second click returns to
        //    the Projects list WITHOUT closing the sidebar!
        let diff = visual.debug_bounds("project-diff-stat").unwrap().center();
        visual.simulate_click(diff, Default::default());
        visual.run_until_parked();
        win.update(&mut visual, |shell, _, cx| {
            assert!(shell.workspace.project_rail_open);
            assert_eq!(shell.sidebar_active_tool(cx), Some(RightTab::Changes));
        })
        .unwrap();
        visual.refresh().unwrap();
        let diff = visual.debug_bounds("project-diff-stat").unwrap().center();
        visual.simulate_click(diff, Default::default());
        visual.run_until_parked();
        win.update(&mut visual, |shell, _, cx| {
            assert!(
                shell.workspace.project_rail_open,
                "second press must not close the sidebar"
            );
            assert_eq!(shell.sidebar_active_tool(cx), None);
        })
        .unwrap();

        // 3. `reveal_panel_tab` opens `test-extra` in the sidebar.
        win.update(&mut visual, |shell, w, cx| {
            shell.workspace.project_rail_open = false;
            assert!(shell.reveal_panel_tab("test-extra", w, cx));
            assert!(shell.workspace.project_rail_open);
            assert_eq!(
                shell.sidebar_active_tool(cx),
                Some(RightTab::Extra(ExtraTab("test-extra")))
            );
            shell.workspace.project_rail_open = false;
            shell.select_sidebar_list(w, cx);
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        // 4. Compact sidebar's Explorer and Changes icons open the sidebar and
        //    select their tool.
        let rail_files = visual
            .debug_bounds("rail-workspace-files")
            .unwrap()
            .center();
        visual.simulate_click(rail_files, Default::default());
        visual.run_until_parked();
        win.update(&mut visual, |shell, _, cx| {
            assert!(shell.workspace.project_rail_open);
            assert_eq!(shell.sidebar_active_tool(cx), Some(RightTab::Files));
            shell.workspace.project_rail_open = false;
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        let rail_changes = visual
            .debug_bounds("rail-workspace-changes")
            .unwrap()
            .center();
        visual.simulate_click(rail_changes, Default::default());
        visual.run_until_parked();
        win.update(&mut visual, |shell, _, cx| {
            assert!(shell.workspace.project_rail_open);
            assert_eq!(shell.sidebar_active_tool(cx), Some(RightTab::Changes));
        })
        .unwrap();

        // 5. Cmd+Shift+B (`ToggleRightPanel`) acts on the panel only; when all
        //    tools are in the sidebar, it does nothing.
        win.update(&mut visual, |shell, w, cx| {
            shell.move_tool_to_host(TOOL_GRAPH, ToolHost::Sidebar, None, &[], w, cx);
            shell.move_tool_to_host(TOOL_WORKTREES, ToolHost::Sidebar, None, &[], w, cx);
            shell.focus_workspace(w, cx);
        })
        .unwrap();
        visual.run_until_parked();
        visual.dispatch_action(ToggleRightPanel);
        visual.run_until_parked();
        win.update(&mut visual, |shell, _, _| {
            assert!(!shell.workspace.right_panel_open);
        })
        .unwrap();

        cx.update(|cx| crate::code_shell::panel_tabs::remove("test-extra", cx));
    }

    #[gpui::test]
    fn context_menus_move_between_sidebar_and_panel_move_buttons_and_reset_layout(
        cx: &mut TestAppContext,
    ) {
        let (win, mut visual, _) = setup_window(cx);
        win.update(&mut visual, |shell, w, cx| {
            shell.set_right_panel_open(true, w, cx);
            shell.workspace.right_panel_width = 350.;
            shell.workspace.panel_places.set_panel_width(350.);
            shell.invalidate_chrome(cx);
            cx.notify();
        })
        .unwrap();

        // 1. Panel tab menu moves Explorer to Sidebar ("Move to Sidebar").
        win.update(&mut visual, |shell, w, cx| {
            shell.run_menu(
                MenuTarget::PanelTab {
                    host: ToolHost::Panel,
                    key: Some(TOOL_FILES.into()),
                },
                "move-to-sidebar",
                None,
                w,
                cx,
            );
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Sidebar);
        })
        .unwrap();

        // 2. Sidebar tab menu moves Explorer back to Panel ("Move to Panel").
        win.update(&mut visual, |shell, w, cx| {
            shell.run_menu(
                MenuTarget::PanelTab {
                    host: ToolHost::Sidebar,
                    key: Some(TOOL_FILES.into()),
                },
                "move-to-panel",
                None,
                w,
                cx,
            );
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Panel);
        })
        .unwrap();

        // 3. Diff stat menu moves Changes to Sidebar, and moves DiffStat button Left.
        win.update(&mut visual, |shell, w, cx| {
            shell.run_menu(
                MenuTarget::CornerButton(CornerButton::DiffStat),
                "move-to-sidebar",
                None,
                w,
                cx,
            );
            assert_eq!(shell.tool_host(RightTab::Changes), ToolHost::Sidebar);

            shell.run_menu(
                MenuTarget::CornerButton(CornerButton::DiffStat),
                "move-button",
                None,
                w,
                cx,
            );
            assert_eq!(
                shell
                    .workspace
                    .panel_places
                    .button_side(CornerButton::DiffStat),
                PanelSide::Left
            );
        })
        .unwrap();

        // 4. Icon bar item menu moves History to Sidebar.
        win.update(&mut visual, |shell, w, cx| {
            shell.run_menu(
                MenuTarget::ToolBarItem(TOOL_GRAPH.into()),
                "move-to-sidebar",
                None,
                w,
                cx,
            );
            assert_eq!(shell.tool_host(RightTab::Graph), ToolHost::Sidebar);
        })
        .unwrap();

        // 5. Sidebar options / position menu moves Sidebar to the Right.
        win.update(&mut visual, |shell, w, cx| {
            shell.run_menu(MenuTarget::SidebarPosition, "move-sidebar", None, w, cx);
            assert_eq!(shell.sidebar_side(), PanelSide::Right);
        })
        .unwrap();

        // 6. Reset Panel Layout restores defaults and preserves panel width.
        win.update(&mut visual, |shell, w, cx| {
            shell.run_menu(
                MenuTarget::SidebarPosition,
                "reset-panel-layout",
                None,
                w,
                cx,
            );
            assert_eq!(shell.sidebar_side(), PanelSide::Left);
            assert_eq!(shell.sidebar_active_tool(cx), None);
            assert_eq!(shell.tool_host(RightTab::Files), ToolHost::Panel);
            assert_eq!(shell.tool_host(RightTab::Graph), ToolHost::Panel);
            assert_eq!(shell.tool_host(RightTab::Changes), ToolHost::Panel);
            assert_eq!(shell.workspace.panel_places.buttons_on(PanelSide::Left), []);
            assert_eq!(shell.workspace.right_panel_width, 350.);
        })
        .unwrap();
    }

    #[gpui::test]
    fn corner_buttons_drag_to_left_and_back_and_work_there(cx: &mut TestAppContext) {
        let (win, mut visual, _) = setup_window(cx);

        let left_titlebar = point(px(320.), px(16.));
        let right_titlebar = point(px(1360.), px(16.));

        // Drag Search, DiffStat, and PanelToggle to the left end.
        for (selector, button) in [
            ("titlebar-file-search", CornerButton::Search),
            ("project-diff-stat", CornerButton::DiffStat),
            ("toggle-right-panel", CornerButton::PanelToggle),
        ] {
            let from = visual.debug_bounds(selector).unwrap().center();
            drag_hold(&mut visual, from, left_titlebar);
            assert!(visual.debug_bounds("layout-drop-highlight").is_some());
            assert!(visual.debug_bounds("layout-drop-line").is_some());
            drag_release(&mut visual, left_titlebar);
            win.update(&mut visual, |shell, _, _| {
                assert_eq!(
                    shell.workspace.panel_places.button_side(button),
                    PanelSide::Left
                );
            })
            .unwrap();
        }

        // Right end has no buttons left so it gives its room back.
        win.update(&mut visual, |shell, _, cx| {
            assert_eq!(shell.right_chrome_width(cx), shell.window_controls);
        })
        .unwrap();

        // Clicking PanelToggle at the left end toggles the panel and does not move it.
        let toggle_pos = visual.debug_bounds("toggle-right-panel").unwrap().center();
        assert!(toggle_pos.x < px(500.));
        visual.simulate_click(toggle_pos, Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        win.update(&mut visual, |shell, _, _| {
            assert!(shell.workspace.right_panel_open);
            assert_eq!(
                shell
                    .workspace
                    .panel_places
                    .button_side(CornerButton::PanelToggle),
                PanelSide::Left
            );
        })
        .unwrap();

        for side in [PanelSide::Left, PanelSide::Right] {
            for rail_open in [true, false] {
                win.update(&mut visual, |shell, _, cx| {
                    shell.set_sidebar_side(side, cx);
                    shell.workspace.project_rail_open = rail_open;
                    shell.invalidate_chrome(cx);
                    cx.notify();
                })
                .unwrap();
                visual.run_until_parked();
                visual.refresh().unwrap();
                let toggle = visual.debug_bounds("toggle-right-panel").unwrap();
                let nav_back = visual.debug_bounds("visit-forward").unwrap();
                assert!(toggle.left() >= nav_back.right());
            }
        }

        // Drag Search back to the right end.
        let search_at_left = visual
            .debug_bounds("titlebar-file-search")
            .unwrap()
            .center();
        drag_hold(&mut visual, search_at_left, right_titlebar);
        drag_release(&mut visual, right_titlebar);
        win.update(&mut visual, |shell, _, _| {
            assert_eq!(
                shell
                    .workspace
                    .panel_places
                    .button_side(CornerButton::Search),
                PanelSide::Right
            );
        })
        .unwrap();
    }
}
