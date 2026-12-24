//! Where the sidebar, tool panels, corner buttons and terminal icon sit, and
//! drag-and-drop to arrange them.
//!
//! `PanelPlaces` and `WindowColumns` are plain types without GPUI so the
//! placement, fallback, persistence and column geometry can be tested on their
//! own. The shell asks them; nothing else decides where a tool or button lives.
use crate::right_panel::{ExtraTab, RightTab, WIDTH_DEFAULT, WIDTH_MAX, WIDTH_MIN};
use serde::{Deserialize, Serialize};

pub(crate) const TOOL_FILES: &str = "files";
pub(crate) const TOOL_GRAPH: &str = "graph";
pub(crate) const TOOL_WORKTREES: &str = "worktrees";
pub(crate) const TOOL_CHANGES: &str = "changes";
const BUILTIN_TOOLS: [&str; 4] = [TOOL_FILES, TOOL_GRAPH, TOOL_WORKTREES, TOOL_CHANGES];

/// Which edge of the window holds the sidebar, a tool panel, a corner button
/// cluster, or an icon bar.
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

fn default_right_tab() -> Option<String> {
    Some(TOOL_FILES.to_owned())
}

fn default_right_order() -> Vec<String> {
    BUILTIN_TOOLS.iter().map(|s| (*s).to_owned()).collect()
}

fn default_right_buttons() -> Vec<String> {
    CornerButton::ALL
        .iter()
        .map(|b| b.key().to_owned())
        .collect()
}

/// Complete, serializable placement of the window's sidebar, left and right
/// tool panels, title-bar corner buttons and terminal icon bar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PanelPlaces {
    #[serde(default = "default_sidebar_side")]
    pub sidebar: PanelSide,
    pub left_open: bool,
    pub right_open: bool,
    #[serde(default = "default_panel_width")]
    pub left_width: f32,
    #[serde(default = "default_panel_width")]
    pub right_width: f32,
    pub left_tab: Option<String>,
    #[serde(default = "default_right_tab")]
    pub right_tab: Option<String>,
    pub left_order: Vec<String>,
    #[serde(default = "default_right_order")]
    pub right_order: Vec<String>,
    pub left_buttons: Vec<String>,
    #[serde(default = "default_right_buttons")]
    pub right_buttons: Vec<String>,
    pub terminal_bar: PanelSide,
}

impl Default for PanelPlaces {
    fn default() -> Self {
        Self {
            sidebar: default_sidebar_side(),
            left_open: false,
            right_open: false,
            left_width: default_panel_width(),
            right_width: default_panel_width(),
            left_tab: None,
            right_tab: default_right_tab(),
            left_order: Vec::new(),
            right_order: default_right_order(),
            left_buttons: Vec::new(),
            right_buttons: default_right_buttons(),
            terminal_bar: PanelSide::Right,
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
        right_open: bool,
        right_tab: RightTab,
        right_width: f32,
        right_tabs: &[RightTab],
        right_strip: &[String],
    ) -> Self {
        let mut right_order = Vec::new();
        for key in right_strip {
            if !right_order.contains(key) {
                right_order.push(key.clone());
            }
        }
        for tab in RightTab::normalize(right_tabs) {
            let key = tab.key().to_owned();
            if !right_order.contains(&key) {
                right_order.push(key);
            }
        }
        for builtin in BUILTIN_TOOLS {
            let key = builtin.to_owned();
            if !right_order.contains(&key) {
                right_order.push(key);
            }
        }
        let mut places = Self {
            right_open,
            right_width,
            right_tab: Some(right_tab.key().to_owned()),
            right_order,
            ..Self::default()
        };
        places.normalize();
        places
    }

    /// Cleans up widths, duplicates and missing built-in entries while keeping
    /// unknown tool and button keys intact.
    pub(crate) fn normalize(&mut self) {
        self.left_width = clamp_panel_width(self.left_width);
        self.right_width = clamp_panel_width(self.right_width);

        // Deduplicate tools across both sides; a tool lives in one place.
        let mut seen_tools = Vec::new();
        self.left_order.retain(|key| {
            if seen_tools.contains(key) {
                false
            } else {
                seen_tools.push(key.clone());
                true
            }
        });
        self.right_order.retain(|key| {
            if seen_tools.contains(key) {
                false
            } else {
                seen_tools.push(key.clone());
                true
            }
        });
        for builtin in BUILTIN_TOOLS {
            if !seen_tools.iter().any(|k| k == builtin) {
                self.right_order.push(builtin.to_owned());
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

        // Keep each side's selected key pointing at a tool that belongs to it.
        if let Some(tab) = &self.left_tab
            && !self.left_order.contains(tab)
        {
            self.left_tab = None;
        }
        if let Some(tab) = &self.right_tab
            && !self.right_order.contains(tab)
        {
            self.right_tab = None;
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

    pub(crate) fn terminal_bar_side(&self) -> PanelSide {
        self.terminal_bar
    }

    /// Moves the terminal icon to `side`'s icon bar. Returns whether it moved.
    pub(crate) fn set_terminal_bar_side(&mut self, side: PanelSide) -> bool {
        if self.terminal_bar == side {
            return false;
        }
        self.terminal_bar = side;
        true
    }

    pub(crate) fn is_open(&self, side: PanelSide) -> bool {
        match side {
            PanelSide::Left => self.left_open,
            PanelSide::Right => self.right_open,
        }
    }

    pub(crate) fn set_open_raw(&mut self, side: PanelSide, open: bool) {
        match side {
            PanelSide::Left => self.left_open = open,
            PanelSide::Right => self.right_open = open,
        }
    }

    /// Opens or closes `side`, refusing to open a panel that currently has no
    /// tools and ensuring a valid tool is selected when opening.
    pub(crate) fn set_open(
        &mut self,
        side: PanelSide,
        open: bool,
        active_extras: &[&str],
        hidden: &[&str],
    ) -> bool {
        if open && !self.has_tools(side, active_extras) {
            self.set_open_raw(side, false);
            return false;
        }
        if open {
            self.ensure_selection(side, active_extras, hidden);
        }
        let was = self.is_open(side);
        self.set_open_raw(side, open);
        was != open
    }

    pub(crate) fn width(&self, side: PanelSide) -> f32 {
        match side {
            PanelSide::Left => self.left_width,
            PanelSide::Right => self.right_width,
        }
    }

    pub(crate) fn set_width(&mut self, side: PanelSide, width: f32) {
        let clamped = clamp_panel_width(width);
        match side {
            PanelSide::Left => self.left_width = clamped,
            PanelSide::Right => self.right_width = clamped,
        }
    }

    pub(crate) fn raw_order(&self, side: PanelSide) -> &[String] {
        match side {
            PanelSide::Left => &self.left_order,
            PanelSide::Right => &self.right_order,
        }
    }

    fn raw_order_mut(&mut self, side: PanelSide) -> &mut Vec<String> {
        match side {
            PanelSide::Left => &mut self.left_order,
            PanelSide::Right => &mut self.right_order,
        }
    }

    pub(crate) fn selected(&self, side: PanelSide) -> Option<&str> {
        match side {
            PanelSide::Left => self.left_tab.as_deref(),
            PanelSide::Right => self.right_tab.as_deref(),
        }
    }

    fn set_selected_raw(&mut self, side: PanelSide, key: Option<String>) {
        match side {
            PanelSide::Left => self.left_tab = key,
            PanelSide::Right => self.right_tab = key,
        }
    }

    /// Which side currently holds tool `key`. Unknown keys default to Right.
    pub(crate) fn side_of(&self, key: &str) -> PanelSide {
        if self.left_order.iter().any(|k| k == key) {
            PanelSide::Left
        } else {
            PanelSide::Right
        }
    }

    /// All currently registered tools placed on `side`, in order (including
    /// Changes). Used for icon bars and checking whether a panel has tools.
    pub(crate) fn tools_on<'a>(&'a self, side: PanelSide, active_extras: &[&str]) -> Vec<&'a str> {
        self.raw_order(side)
            .iter()
            .map(String::as_str)
            .filter(|key| is_available_tool(key, active_extras))
            .collect()
    }

    /// Whether `side` currently has at least one registered tool.
    pub(crate) fn has_tools(&self, side: PanelSide, active_extras: &[&str]) -> bool {
        self.raw_order(side)
            .iter()
            .any(|key| is_available_tool(key, active_extras))
    }

    /// Visible header tabs on `side`, in order (excluding Changes and hidden
    /// built-ins).
    pub(crate) fn visible_tabs<'a>(
        &'a self,
        side: PanelSide,
        active_extras: &[&str],
        hidden: &[&str],
    ) -> Vec<&'a str> {
        self.raw_order(side)
            .iter()
            .map(String::as_str)
            .filter(|key| {
                *key != TOOL_CHANGES
                    && is_available_tool(key, active_extras)
                    && !hidden.contains(key)
            })
            .collect()
    }

    /// Built-in tabs on the right panel for the legacy `right_panel_tabs` field.
    pub(crate) fn legacy_right_tabs(&self) -> Vec<RightTab> {
        let tabs: Vec<RightTab> = self
            .right_order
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
    pub(crate) fn legacy_right_tab(&self) -> RightTab {
        match self.right_tab.as_deref() {
            Some(TOOL_CHANGES) => RightTab::Changes,
            Some(TOOL_GRAPH) => RightTab::Graph,
            Some(TOOL_WORKTREES) => RightTab::Worktrees,
            _ => RightTab::Files,
        }
    }

    /// Selects `key` on `side` when `key` belongs to `side` and is available.
    pub(crate) fn select(&mut self, side: PanelSide, key: &str, active_extras: &[&str]) -> bool {
        if !is_available_tool(key, active_extras) || !self.raw_order(side).iter().any(|k| k == key)
        {
            return false;
        }
        let changed = self.selected(side) != Some(key);
        self.set_selected_raw(side, Some(key.to_owned()));
        changed
    }

    /// Ensures `side` has a valid selected tool if it has tools.
    fn ensure_selection(&mut self, side: PanelSide, active_extras: &[&str], hidden: &[&str]) {
        let current_ok = self.selected(side).is_some_and(|key| {
            self.raw_order(side).iter().any(|k| k == key)
                && is_available_tool(key, active_extras)
                && (key == TOOL_CHANGES || !hidden.contains(&key))
        });
        if current_ok {
            return;
        }
        let next = self
            .visible_tabs(side, active_extras, hidden)
            .first()
            .copied()
            .or_else(|| self.tools_on(side, active_extras).first().copied())
            .map(str::to_owned);
        self.set_selected_raw(side, next);
    }

    /// Synchronizes with currently registered feature tabs:
    /// - a new feature tab joins the right panel (before Changes if Changes is
    ///   last, matching the default order);
    /// - a returning feature tab keeps its saved side and position;
    /// - if a side's selected tab left, the next visible tab in its order is
    ///   selected, and if none is left the panel closes.
    pub(crate) fn sync_extras(&mut self, active_extras: &[&str], hidden: &[&str]) {
        for &extra in active_extras {
            let known = self.left_order.iter().any(|k| k == extra)
                || self.right_order.iter().any(|k| k == extra);
            if !known {
                if self.right_order.last().map(String::as_str) == Some(TOOL_CHANGES) {
                    let at = self.right_order.len() - 1;
                    self.right_order.insert(at, extra.to_owned());
                } else {
                    self.right_order.push(extra.to_owned());
                }
            }
        }
        self.reconcile_selections(active_extras, hidden);
    }

    /// Reconciles both panels after hidden tabs or registered extras change.
    pub(crate) fn reconcile_selections(&mut self, active_extras: &[&str], hidden: &[&str]) {
        for side in [PanelSide::Left, PanelSide::Right] {
            if !self.has_tools(side, active_extras) {
                self.set_open_raw(side, false);
                self.set_selected_raw(side, None);
                continue;
            }
            let selected_valid = self.selected(side).is_some_and(|key| {
                self.raw_order(side).iter().any(|k| k == key)
                    && is_available_tool(key, active_extras)
                    && (key == TOOL_CHANGES || !hidden.contains(&key))
            });
            if !selected_valid {
                let fallback =
                    self.next_visible_after_raw(side, self.selected(side), active_extras, hidden);
                match fallback {
                    Some(next) => self.set_selected_raw(side, Some(next)),
                    None => {
                        self.set_open_raw(side, false);
                        self.set_selected_raw(side, None);
                    }
                }
            }
        }
    }

    /// Picks the next visible header tab in `side`'s order relative to
    /// `leaving_key`, falling back to the nearest earlier one if `leaving_key`
    /// was last.
    fn next_visible_after_raw(
        &self,
        side: PanelSide,
        leaving_key: Option<&str>,
        active_extras: &[&str],
        hidden: &[&str],
    ) -> Option<String> {
        let visible = self.visible_tabs(side, active_extras, hidden);
        if visible.is_empty() {
            return None;
        }
        let Some(leaving) = leaving_key else {
            return Some(visible[0].to_owned());
        };
        let order = self.raw_order(side);
        let leaving_pos = order.iter().position(|k| k == leaving).unwrap_or(0);
        // First visible tab after `leaving_pos`, else the last visible tab before it.
        let after = order[leaving_pos..]
            .iter()
            .map(String::as_str)
            .find(|k| *k != leaving && visible.contains(k));
        let before = order[..leaving_pos]
            .iter()
            .rev()
            .map(String::as_str)
            .find(|k| *k != leaving && visible.contains(k));
        after.or(before).map(str::to_owned)
    }

    /// Moves tool `key` to `to_side`.
    ///
    /// When `visible_index` is `Some(ix)`, `key` is inserted before the `ix`-th
    /// item of `to_side`'s header tabs (if `header_only`) or icon bar tools (if
    /// `!header_only`). When `None`, `key` is appended last on `to_side`.
    ///
    /// If `key` was selected on `from_side` and leaves `from_side`, the next
    /// visible tab in `from_side`'s order is selected; if none is left,
    /// `from_side` closes.
    pub(crate) fn move_tool(
        &mut self,
        key: &str,
        to_side: PanelSide,
        visible_index: Option<usize>,
        header_only: bool,
        active_extras: &[&str],
        hidden: &[&str],
    ) {
        let from_side = self.side_of(key);

        // Determine the anchor key in `to_side` BEFORE removing `key` (in case
        // we are reordering within the same side).
        let target_items: Vec<String> = if header_only {
            self.visible_tabs(to_side, active_extras, hidden)
                .into_iter()
                .map(str::to_owned)
                .collect()
        } else {
            self.tools_on(to_side, active_extras)
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        let before_key: Option<String> = visible_index.and_then(|ix| {
            // Find the first item at or after `ix` that is not `key` itself.
            if from_side == to_side {
                let without: Vec<&String> =
                    target_items.iter().filter(|k| k.as_str() != key).collect();
                let current_ix = target_items.iter().position(|k| k == key);
                let adjusted = match current_ix {
                    Some(cur) if ix > cur => ix - 1,
                    _ => ix,
                };
                without.get(adjusted).map(|k| (*k).clone())
            } else {
                target_items.get(ix).cloned()
            }
        });

        // If `key` is leaving `from_side` and was selected there, pick its
        // replacement before removing it from `from_side`'s order.
        let fallback_on_from = if from_side != to_side && self.selected(from_side) == Some(key) {
            Some(self.next_visible_after_raw(from_side, Some(key), active_extras, hidden))
        } else {
            None
        };

        // Remove `key` from both orders (guarantees uniqueness).
        self.left_order.retain(|k| k != key);
        self.right_order.retain(|k| k != key);

        // Insert `key` into `to_side`.
        let order = self.raw_order_mut(to_side);
        let insert_at = before_key
            .as_deref()
            .and_then(|anchor| order.iter().position(|k| k == anchor))
            .unwrap_or(order.len());
        order.insert(insert_at, key.to_owned());

        // Apply fallback / close on `from_side`.
        if from_side != to_side {
            if let Some(fallback) = fallback_on_from {
                match fallback {
                    Some(next) => self.set_selected_raw(from_side, Some(next)),
                    None => {
                        self.set_open_raw(from_side, false);
                        self.set_selected_raw(from_side, None);
                    }
                }
            }
            if !self.has_tools(from_side, active_extras) {
                self.set_open_raw(from_side, false);
                self.set_selected_raw(from_side, None);
            }
        }

        // Select `key` on `to_side`.
        self.set_selected_raw(to_side, Some(key.to_owned()));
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

    /// Returns the sidebar, every tool, every button and the terminal icon to
    /// their default places and order, and closes the left panel. Widths are
    /// kept as the user set them.
    pub(crate) fn reset(&mut self, active_extras: &[&str], hidden: &[&str]) {
        let left_width = self.left_width;
        let right_width = self.right_width;
        let right_open = self.right_open;
        let mut right_tab = self.right_tab.clone();

        // Keep any unknown tool keys (unregistered feature tabs) at the end of
        // the right panel so returning tabs do not lose their identity, while
        // built-ins and active extras return to their default order.
        let mut unknown_tools = Vec::new();
        for key in self.left_order.iter().chain(&self.right_order) {
            if !is_available_tool(key, active_extras) && !unknown_tools.contains(key) {
                unknown_tools.push(key.clone());
            }
        }
        let mut unknown_buttons = Vec::new();
        for key in self.left_buttons.iter().chain(&self.right_buttons) {
            if CornerButton::from_key(key).is_none() && !unknown_buttons.contains(key) {
                unknown_buttons.push(key.clone());
            }
        }

        let mut right_order: Vec<String> = vec![
            TOOL_FILES.to_owned(),
            TOOL_GRAPH.to_owned(),
            TOOL_WORKTREES.to_owned(),
        ];
        for &extra in active_extras {
            if !right_order.iter().any(|k| k == extra) {
                right_order.push(extra.to_owned());
            }
        }
        right_order.push(TOOL_CHANGES.to_owned());
        right_order.extend(unknown_tools);

        let mut right_buttons = default_right_buttons();
        right_buttons.extend(unknown_buttons);

        self.sidebar = PanelSide::Left;
        self.left_open = false;
        self.right_open = right_open;
        self.left_width = left_width;
        self.right_width = right_width;
        self.left_tab = None;
        if right_tab.is_none() {
            right_tab = Some(TOOL_FILES.to_owned());
        }
        self.right_tab = right_tab;
        self.left_order.clear();
        self.right_order = right_order;
        self.left_buttons.clear();
        self.right_buttons = right_buttons;
        self.terminal_bar = PanelSide::Right;
        self.reconcile_selections(active_extras, hidden);
    }
}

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
    pub left_bar_width: f32,
    pub left_panel_width: f32,
    pub right_panel_width: f32,
    pub right_bar_width: f32,
    /// Right edge of the top-left chrome (traffic lights + sidebar toggle +
    /// arrows + left panel toggle + left corner buttons).
    pub left_chrome_end: f32,
    /// Width of the top-right chrome (right corner buttons + client window
    /// controls) measured inward from the window's right edge.
    pub right_chrome_width: f32,
    /// Extra room kept right of the right chrome (Linux client controls).
    pub linux_controls_room: f32,
}

/// Exact horizontal edges of all columns from left to right:
/// `[left_sidebar, left_bar, left_panel, workspace, right_panel, right_bar, right_sidebar]`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct WindowColumns {
    pub window_width: f32,
    pub left_sidebar: Column,
    pub left_bar: Column,
    pub left_panel: Column,
    pub workspace: Column,
    pub right_panel: Column,
    pub right_bar: Column,
    pub right_sidebar: Column,
    /// Overhang of left chrome past the left panel's left edge.
    pub left_panel_overhang: f32,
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
        let left_bar = Column {
            left: left_sidebar.right(),
            width: i.left_bar_width,
        };
        let left_panel = Column {
            left: left_bar.right(),
            width: i.left_panel_width,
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

        let workspace_left = left_panel.right();
        let workspace_width = (right_panel.left - workspace_left).max(0.);
        let workspace = Column {
            left: workspace_left,
            width: workspace_width,
        };

        let left_panel_overhang = (i.left_chrome_end - left_panel.left).max(0.);
        let right_chrome_total = i.right_chrome_width + i.linux_controls_room;
        let right_outer = right_sidebar.width + right_bar.width;
        let right_panel_overhang = (right_chrome_total - right_outer).max(0.);

        let strip_lead = (i.left_chrome_end - workspace.left).max(0.);
        let strip_trail = (right_chrome_total - (right_outer + right_panel.width)).max(0.);

        Self {
            window_width: i.window_width,
            left_sidebar,
            left_bar,
            left_panel,
            workspace,
            right_panel,
            right_bar,
            right_sidebar,
            left_panel_overhang,
            right_panel_overhang,
            strip_lead,
            strip_trail,
        }
    }

    pub(crate) fn panel(&self, side: PanelSide) -> Column {
        match side {
            PanelSide::Left => self.left_panel,
            PanelSide::Right => self.right_panel,
        }
    }

    pub(crate) fn bar(&self, side: PanelSide) -> Column {
        match side {
            PanelSide::Left => self.left_bar,
            PanelSide::Right => self.right_bar,
        }
    }

    pub(crate) fn sidebar(&self, side: PanelSide) -> Column {
        match side {
            PanelSide::Left => self.left_sidebar,
            PanelSide::Right => self.right_sidebar,
        }
    }
}

/// Width of the edge strip shown during a drag at a workspace edge with no open
/// tool panel.
pub(crate) const EDGE_STRIP_WIDTH: f32 = 120.;

/// What a window-layout drag is carrying.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DragKind {
    Sidebar,
    Tool { key: String },
    CornerButton(CornerButton),
    TerminalIcon,
}

/// One GPUI drag payload for dragging the sidebar, a tool tab/icon, a corner
/// button, or the terminal's icon.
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

    pub(crate) fn corner_button(button: CornerButton) -> Self {
        Self {
            kind: DragKind::CornerButton(button),
            label: button.label().into(),
            icon: button.icon(),
        }
    }

    pub(crate) fn terminal_icon() -> Self {
        Self {
            kind: DragKind::TerminalIcon,
            label: "Terminal".into(),
            icon: "terminal",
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
    /// An open tool panel's header tab bar, with insertion index and x line.
    PanelHeader {
        side: PanelSide,
        index: usize,
        line_x: f32,
    },
    /// An open tool panel's body (appends the tool last).
    PanelBody(PanelSide),
    /// A 120px strip at an end of the workspace with no open panel.
    EdgeStrip(PanelSide),
    /// An icon bar, with insertion index and y line.
    IconBar {
        side: PanelSide,
        index: usize,
        line_y: f32,
    },
    /// Dropping a tool onto the sidebar targets the panel on the sidebar's side.
    SidebarPanel(PanelSide),
    /// Left or right half of the title bar for a corner button.
    CornerEnd {
        side: PanelSide,
        index: usize,
        line_x: f32,
    },
    /// An icon bar or edge strip for the terminal's icon.
    TerminalBar(PanelSide),
}

/// Live drag tracking and measured item slots for insertion lines.
#[derive(Default)]
pub(crate) struct LayoutDragState {
    pub(crate) kind: Option<DragKind>,
    pub(crate) target: Option<LayoutDropTarget>,
    pub(crate) tab_bounds: std::cell::RefCell<
        std::collections::HashMap<(PanelSide, String), crate::popover::AnchorSlot>,
    >,
    pub(crate) bar_icon_bounds: std::cell::RefCell<
        std::collections::HashMap<(PanelSide, String), crate::popover::AnchorSlot>,
    >,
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

    pub(crate) fn tab_slot(&self, side: PanelSide, key: &str) -> crate::popover::AnchorSlot {
        self.tab_bounds
            .borrow_mut()
            .entry((side, key.to_owned()))
            .or_default()
            .clone()
    }

    pub(crate) fn bar_icon_slot(&self, side: PanelSide, key: &str) -> crate::popover::AnchorSlot {
        self.bar_icon_bounds
            .borrow_mut()
            .entry((side, key.to_owned()))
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
                if self.settings_fill_window() {
                    return None;
                }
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
            DragKind::TerminalIcon => {
                if !self.tool_bar_shown(cx) {
                    return None;
                }
                for side in [PanelSide::Left, PanelSide::Right] {
                    if cols.bar(side).contains(x) {
                        return Some(LayoutDropTarget::TerminalBar(side));
                    }
                }
                if !self.tool_bar_side_shown(PanelSide::Left, cx)
                    && x >= cols.workspace.left
                    && x <= cols.workspace.left + EDGE_STRIP_WIDTH
                {
                    return Some(LayoutDropTarget::TerminalBar(PanelSide::Left));
                }
                if !self.tool_bar_side_shown(PanelSide::Right, cx)
                    && x >= cols.workspace.right() - EDGE_STRIP_WIDTH
                    && x <= cols.workspace.right()
                {
                    return Some(LayoutDropTarget::TerminalBar(PanelSide::Right));
                }
                None
            }
            DragKind::Tool { .. } => {
                if self.settings_fill_window() || self.mono_active(cx) || self.workspace.in_chats()
                {
                    return None;
                }
                // 1. Icon bars.
                if self.tool_bar_shown(cx) {
                    for side in [PanelSide::Left, PanelSide::Right] {
                        if cols.bar(side).contains(x) {
                            let (index, line_y) = self.icon_bar_insert_point(side, y, cx);
                            return Some(LayoutDropTarget::IconBar {
                                side,
                                index,
                                line_y,
                            });
                        }
                    }
                }
                // 2. Open panel headers and bodies.
                for side in [PanelSide::Left, PanelSide::Right] {
                    let col = cols.panel(side);
                    if col.contains(x) {
                        if y <= crate::theme::TITLE_BAR_HEIGHT && !self.tool_bar_shown(cx) {
                            let (index, line_x) = self.panel_tab_insert_point(side, x, &cols, cx);
                            return Some(LayoutDropTarget::PanelHeader {
                                side,
                                index,
                                line_x,
                            });
                        }
                        return Some(LayoutDropTarget::PanelBody(side));
                    }
                }
                // 3. The sidebar targets the panel on the sidebar's side.
                let sb_side = self.sidebar_side();
                if cols.sidebar(sb_side).contains(x) {
                    return Some(LayoutDropTarget::SidebarPanel(sb_side));
                }
                // 4. 120px edge strips at workspace ends with no open panel.
                if cols.left_panel.width <= 0.
                    && x >= cols.workspace.left
                    && x <= cols.workspace.left + EDGE_STRIP_WIDTH
                {
                    return Some(LayoutDropTarget::EdgeStrip(PanelSide::Left));
                }
                if cols.right_panel.width <= 0.
                    && x >= cols.workspace.right() - EDGE_STRIP_WIDTH
                    && x <= cols.workspace.right()
                {
                    return Some(LayoutDropTarget::EdgeStrip(PanelSide::Right));
                }
                None
            }
        }
    }

    fn panel_tab_insert_point(
        &self,
        side: PanelSide,
        x: f32,
        cols: &WindowColumns,
        cx: &gpui::App,
    ) -> (usize, f32) {
        let extras = self.active_extra_keys(cx);
        let hidden = self.hidden_tab_keys();
        let keys = self
            .workspace
            .panel_places
            .visible_tabs(side, &extras, &hidden);
        let mut last_right = match side {
            PanelSide::Left => cols.left_panel.left + cols.left_panel_overhang + 6.,
            PanelSide::Right => cols.right_panel.left + 6.,
        };
        for (ix, key) in keys.iter().enumerate() {
            if let Some(bounds) = self
                .layout_drag
                .tab_bounds
                .borrow()
                .get(&(side, (*key).to_owned()))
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

    fn icon_bar_insert_point(&self, side: PanelSide, y: f32, cx: &gpui::App) -> (usize, f32) {
        let hidden = &self.workspace.preferences.tool_bar_hidden;
        let tools: Vec<&'static str> = self
            .tools_on_side(side, cx)
            .into_iter()
            .map(|(k, ..)| k)
            .filter(|k| !hidden.iter().any(|h| h == k))
            .collect();
        let mut last_bottom = crate::theme::TITLE_BAR_HEIGHT + 6.;
        for (ix, key) in tools.iter().enumerate() {
            if let Some(bounds) = self
                .layout_drag
                .bar_icon_bounds
                .borrow()
                .get(&(side, (*key).to_owned()))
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
        match (&item.kind, target) {
            (DragKind::Sidebar, LayoutDropTarget::Sidebar(side)) => {
                self.set_sidebar_side(side, cx);
            }
            (DragKind::Tool { key }, LayoutDropTarget::PanelHeader { side, index, .. }) => {
                self.move_tool_to_side(key, side, Some(index), true, true, window, cx);
            }
            (DragKind::Tool { key }, LayoutDropTarget::IconBar { side, index, .. }) => {
                self.move_tool_to_side(key, side, Some(index), false, true, window, cx);
            }
            (
                DragKind::Tool { key },
                LayoutDropTarget::PanelBody(side)
                | LayoutDropTarget::EdgeStrip(side)
                | LayoutDropTarget::SidebarPanel(side),
            ) => {
                self.move_tool_to_side(key, side, None, false, true, window, cx);
            }
            (DragKind::CornerButton(button), LayoutDropTarget::CornerEnd { side, index, .. }) => {
                self.move_corner_button(*button, side, Some(index), cx);
            }
            (DragKind::TerminalIcon, LayoutDropTarget::TerminalBar(side)) => {
                if self.workspace.panel_places.set_terminal_bar_side(side) {
                    self.invalidate_chrome(cx);
                    self.persist(cx);
                    cx.notify();
                }
            }
            _ => {
                cx.notify();
            }
        }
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

        // While dragging a tool (or terminal icon), show edge strips on sides
        // without an open panel (or without an icon bar for terminal).
        match kind {
            DragKind::Tool { .. } => {
                if cols.left_panel.width <= 0. {
                    let hot = matches!(target, Some(LayoutDropTarget::EdgeStrip(PanelSide::Left)));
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
                if cols.right_panel.width <= 0. {
                    let hot = matches!(target, Some(LayoutDropTarget::EdgeStrip(PanelSide::Right)));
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
            }
            DragKind::TerminalIcon => {
                if !self.tool_bar_side_shown(PanelSide::Left, cx) {
                    let hot =
                        matches!(target, Some(LayoutDropTarget::TerminalBar(PanelSide::Left)));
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
                if !self.tool_bar_side_shown(PanelSide::Right, cx) {
                    let hot = matches!(
                        target,
                        Some(LayoutDropTarget::TerminalBar(PanelSide::Right))
                    );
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
            }
            _ => {}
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
                LayoutDropTarget::PanelHeader { side, line_x, .. } => {
                    let col = cols.panel(side);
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
                LayoutDropTarget::PanelBody(side) => {
                    let col = cols.panel(side);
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
                LayoutDropTarget::EdgeStrip(side) => {
                    let left = match side {
                        PanelSide::Left => cols.workspace.left,
                        PanelSide::Right => (cols.workspace.right() - EDGE_STRIP_WIDTH).max(0.),
                    };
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
                LayoutDropTarget::IconBar { side, line_y, .. } => {
                    let col = cols.bar(side);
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
                LayoutDropTarget::SidebarPanel(side) => {
                    let col = cols.sidebar(side);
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
                LayoutDropTarget::TerminalBar(side) => {
                    let bar = cols.bar(side);
                    let (left, w) = if bar.width > 0. {
                        (bar.left, bar.width)
                    } else {
                        match side {
                            PanelSide::Left => (cols.workspace.left, EDGE_STRIP_WIDTH),
                            PanelSide::Right => (
                                (cols.workspace.right() - EDGE_STRIP_WIDTH).max(0.),
                                EDGE_STRIP_WIDTH,
                            ),
                        }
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
mod tests {
    use super::*;

    #[test]
    fn defaults_match_existing_layout() {
        let p = PanelPlaces::default();
        assert_eq!(p.sidebar_side(), PanelSide::Left);
        assert_eq!(p.terminal_bar_side(), PanelSide::Right);
        assert!(!p.is_open(PanelSide::Left));
        assert!(!p.is_open(PanelSide::Right));
        assert!(!p.has_tools(PanelSide::Left, &[]));
        assert!(p.has_tools(PanelSide::Right, &[]));
        assert_eq!(
            p.visible_tabs(PanelSide::Right, &[], &[]),
            ["files", "graph", "worktrees"]
        );
        assert_eq!(
            p.tools_on(PanelSide::Right, &[]),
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
    fn moving_tools_between_sides_orders_selects_and_falls_back() {
        let mut p = PanelPlaces::default();
        p.set_open(PanelSide::Right, true, &[], &[]);
        p.select(PanelSide::Right, TOOL_FILES, &[]);

        // Move Explorer to Left: Right falls back to History (next visible tab).
        p.move_tool(TOOL_FILES, PanelSide::Left, None, true, &[], &[]);
        assert_eq!(p.side_of(TOOL_FILES), PanelSide::Left);
        assert_eq!(p.selected(PanelSide::Left), Some(TOOL_FILES));
        assert_eq!(p.selected(PanelSide::Right), Some(TOOL_GRAPH));
        assert!(p.is_open(PanelSide::Right));
        assert_eq!(p.visible_tabs(PanelSide::Left, &[], &[]), ["files"]);
        assert_eq!(
            p.visible_tabs(PanelSide::Right, &[], &[]),
            ["graph", "worktrees"]
        );

        // Move History to Left before Explorer.
        p.move_tool(TOOL_GRAPH, PanelSide::Left, Some(0), true, &[], &[]);
        assert_eq!(
            p.visible_tabs(PanelSide::Left, &[], &[]),
            ["graph", "files"]
        );
        assert_eq!(p.selected(PanelSide::Right), Some(TOOL_WORKTREES));

        // Reorder within Left: move Explorer before History.
        p.move_tool(TOOL_FILES, PanelSide::Left, Some(0), true, &[], &[]);
        assert_eq!(
            p.visible_tabs(PanelSide::Left, &[], &[]),
            ["files", "graph"]
        );

        // Move last visible tab (Worktrees) off Right -> Right closes.
        p.move_tool(TOOL_WORKTREES, PanelSide::Left, None, true, &[], &[]);
        assert!(!p.is_open(PanelSide::Right));
        assert_eq!(
            p.visible_tabs(PanelSide::Right, &[], &[]),
            Vec::<&str>::new()
        );
        // Changes is still on Right, so Right still has a tool and can open on Changes.
        assert!(p.has_tools(PanelSide::Right, &[]));

        // Move Changes off Right too -> Right has no tools and cannot open.
        p.move_tool(TOOL_CHANGES, PanelSide::Left, None, false, &[], &[]);
        assert!(!p.has_tools(PanelSide::Right, &[]));
        assert!(!p.set_open(PanelSide::Right, true, &[], &[]));
        assert!(!p.is_open(PanelSide::Right));
    }

    #[test]
    fn explorer_is_not_fallback_of_a_panel_it_is_not_in() {
        let mut p = PanelPlaces::default();
        p.set_open(PanelSide::Right, true, &[], &[]);
        p.move_tool(TOOL_FILES, PanelSide::Left, None, true, &[], &[]);
        p.select(PanelSide::Right, TOOL_WORKTREES, &[]);
        // Hiding Worktrees on Right falls back to History, never Explorer.
        p.reconcile_selections(&[], &[TOOL_WORKTREES]);
        assert_eq!(p.selected(PanelSide::Right), Some(TOOL_GRAPH));
        // Hiding History too leaves no visible tabs on Right -> Right closes.
        p.reconcile_selections(&[], &[TOOL_WORKTREES, TOOL_GRAPH]);
        assert!(!p.is_open(PanelSide::Right));
    }

    #[test]
    fn feature_tab_goes_and_returns_at_its_remembered_side_and_slot() {
        let mut p = PanelPlaces::default();
        p.sync_extras(&["code-outline"], &[]);
        // New feature tab joins Right, before Changes.
        assert_eq!(p.side_of("code-outline"), PanelSide::Right);
        assert_eq!(
            p.tools_on(PanelSide::Right, &["code-outline"]),
            ["files", "graph", "worktrees", "code-outline", "changes"]
        );

        // Move Explorer and outline to Left, outline before Explorer.
        p.move_tool(
            TOOL_FILES,
            PanelSide::Left,
            None,
            true,
            &["code-outline"],
            &[],
        );
        p.move_tool(
            "code-outline",
            PanelSide::Left,
            Some(0),
            true,
            &["code-outline"],
            &[],
        );
        p.set_open(PanelSide::Left, true, &["code-outline"], &[]);
        assert_eq!(p.selected(PanelSide::Left), Some("code-outline"));

        // Feature tab unregisters -> Left falls back to Explorer and stays open.
        p.sync_extras(&[], &[]);
        assert_eq!(p.selected(PanelSide::Left), Some(TOOL_FILES));
        assert!(p.is_open(PanelSide::Left));

        // Feature tab returns -> rejoins Left before Explorer!
        p.sync_extras(&["code-outline"], &[]);
        assert_eq!(p.side_of("code-outline"), PanelSide::Left);
        assert_eq!(
            p.visible_tabs(PanelSide::Left, &["code-outline"], &[]),
            ["code-outline", "files"]
        );

        // If outline is the ONLY tab on Left and leaves, Left closes.
        p.move_tool(
            TOOL_FILES,
            PanelSide::Right,
            None,
            true,
            &["code-outline"],
            &[],
        );
        p.select(PanelSide::Left, "code-outline", &["code-outline"]);
        p.set_open(PanelSide::Left, true, &["code-outline"], &[]);
        p.sync_extras(&[], &[]);
        assert!(!p.is_open(PanelSide::Left));
        assert!(!p.has_tools(PanelSide::Left, &[]));
    }

    #[test]
    fn unknown_tool_and_button_keys_survive_normalize_save_and_load() {
        let mut p = PanelPlaces::default();
        p.left_order.push("future-plugin-tab".into());
        p.left_buttons.push("future-button".into());
        p.normalize();
        let json = serde_json::to_string(&p).unwrap();
        let mut loaded: PanelPlaces = serde_json::from_str(&json).unwrap();
        loaded.normalize();
        assert!(loaded.left_order.contains(&"future-plugin-tab".to_owned()));
        assert!(loaded.left_buttons.contains(&"future-button".to_owned()));
        // When that future tab registers, it appears on Left where saved.
        loaded.sync_extras(&["future-plugin-tab"], &[]);
        assert_eq!(loaded.side_of("future-plugin-tab"), PanelSide::Left);
        assert_eq!(
            loaded.visible_tabs(PanelSide::Left, &["future-plugin-tab"], &[]),
            ["future-plugin-tab"]
        );
    }

    #[test]
    fn reset_restores_defaults_and_keeps_widths() {
        let mut p = PanelPlaces::default();
        p.set_sidebar_side(PanelSide::Right);
        p.set_terminal_bar_side(PanelSide::Left);
        p.set_width(PanelSide::Left, 340.);
        p.set_width(PanelSide::Right, 410.);
        p.move_tool(TOOL_FILES, PanelSide::Left, None, true, &["scratches"], &[]);
        p.set_open(PanelSide::Left, true, &["scratches"], &[]);
        p.set_open(PanelSide::Right, true, &["scratches"], &[]);
        p.move_button(CornerButton::Search, PanelSide::Left, None, &[]);

        p.reset(&["scratches"], &[]);
        assert_eq!(p.sidebar_side(), PanelSide::Left);
        assert_eq!(p.terminal_bar_side(), PanelSide::Right);
        assert!(!p.is_open(PanelSide::Left));
        assert!(p.is_open(PanelSide::Right));
        assert_eq!(p.width(PanelSide::Left), 340.);
        assert_eq!(p.width(PanelSide::Right), 410.);
        assert_eq!(
            p.tools_on(PanelSide::Right, &["scratches"]),
            ["files", "graph", "worktrees", "scratches", "changes"]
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
            350.,
            &[RightTab::Worktrees, RightTab::Files, RightTab::Graph],
            &["worktrees".into(), "my-extra".into(), "files".into()],
        );
        assert_eq!(p.sidebar_side(), PanelSide::Left);
        assert!(p.is_open(PanelSide::Right));
        assert!(!p.is_open(PanelSide::Left));
        assert_eq!(p.width(PanelSide::Right), 350.);
        assert_eq!(p.selected(PanelSide::Right), Some(TOOL_GRAPH));
        assert_eq!(
            p.visible_tabs(PanelSide::Right, &["my-extra"], &[]),
            ["worktrees", "my-extra", "files", "graph"]
        );
    }

    #[test]
    fn columns_tile_without_gaps_or_overlap_for_all_sidebar_and_panel_combinations() {
        for sidebar_side in [PanelSide::Left, PanelSide::Right] {
            for sidebar_width in [48., 240.] {
                for left_panel_width in [0., 288.] {
                    for right_panel_width in [0., 288.] {
                        for (left_bar_width, right_bar_width) in [(0., 0.), (36., 36.)] {
                            let cols = WindowColumns::compute(ColumnsInput {
                                window_width: 1400.,
                                sidebar_side,
                                sidebar_width,
                                session_sidebar_width: 0.,
                                left_bar_width,
                                left_panel_width,
                                right_panel_width,
                                right_bar_width,
                                left_chrome_end: 180.,
                                right_chrome_width: 130.,
                                linux_controls_room: 0.,
                            });
                            let ordered = [
                                cols.left_sidebar,
                                cols.left_bar,
                                cols.left_panel,
                                cols.workspace,
                                cols.right_panel,
                                cols.right_bar,
                                cols.right_sidebar,
                            ];
                            assert_eq!(ordered[0].left, 0.);
                            for pair in ordered.windows(2) {
                                assert_eq!(pair[0].right(), pair[1].left);
                            }
                            assert_eq!(ordered.last().unwrap().right(), 1400.);
                            // Workspace strip never lies under left or right chrome.
                            assert!(cols.workspace.left + cols.strip_lead >= 180.);
                            assert!(cols.workspace.right() - cols.strip_trail <= 1400. - 130.);
                        }
                    }
                }
            }
        }
    }
}
