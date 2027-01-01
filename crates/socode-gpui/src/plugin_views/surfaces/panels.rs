//! Where a plugin's panels are (ui.md §1.1): a panel for the right panel or
//! the terminal dock has its tab there without being opened first, until
//! the user closes the tab or turns the panel off in the plugin's settings;
//! one that works in several places goes where the user picked. What a panel
//! draws opens once its tab is looked at.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Context, Entity, FocusHandle, Window, div};
use socode_plugins::contributions::PanelArea;

use super::view::SurfaceView;
use super::{Entry, Kind, REGISTRY, Surfaces, close_surface, entries, find, new_surface};
use crate::code_shell::dock::{self, DockTab, DockTabHandle};
use crate::code_shell::panel_tabs::{self, PanelTab};
use crate::shell::Shell;
use crate::terminal::Terminal;
use crate::workspace::TitleTab;

/// A panel's tab in the right panel or the dock: its view, opened the first
/// time the tab is drawn.
pub(super) struct Placed {
    id: &'static str,
    focus: FocusHandle,
    pub surface: Option<Entity<SurfaceView>>,
}

impl Placed {
    fn new(id: &'static str, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            id,
            focus: cx.focus_handle(),
            surface: None,
        })
    }

    /// Closes the view, if it opened.
    fn close(this: &Entity<Self>, cx: &mut App) {
        if let Some(surface) = this.update(cx, |this, _| this.surface.take()) {
            close_surface(&surface, cx);
        }
    }
}

impl Render for Placed {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.surface.is_none()
            && let Some((_, entry)) = find(self.id).filter(|(_, e)| e.available)
        {
            self.surface = Some(new_surface(&entry, self.focus.clone(), cx));
        }
        div().size_full().children(self.surface.clone())
    }
}

/// A plugin's tab in one project's dock.
pub(super) struct Docked {
    pub id: &'static str,
    pub placed: Entity<Placed>,
    handle: DockTabHandle,
}

pub(super) fn kind_of(area: PanelArea) -> Kind {
    match area {
        PanelArea::Right => Kind::Right,
        PanelArea::Dock => Kind::Dock,
        PanelArea::Tab => Kind::Tab,
    }
}

/// Puts every panel of the registry where the user picked, or else in the
/// plugin's own place.
pub(super) fn apply_choices(cx: &App) {
    let Some(surfaces) = cx.try_global::<Surfaces>() else {
        return;
    };
    let mut registry = REGISTRY.write().unwrap_or_else(|e| e.into_inner());
    for entry in registry.iter_mut().filter(|e| e.kind != Kind::Mode) {
        let picked = (surfaces.records.panels.get(entry.id)).and_then(|choice| choice.area);
        entry.kind = match picked {
            Some(area) if entry.places.contains(&Some(area)) => kind_of(area),
            _ => entry.places[0].map_or(entry.kind, kind_of),
        };
    }
}

/// Whether the panel has its tab: a title tab when one is open, any other
/// unless the user turned it off.
pub(super) fn is_on(entry: &Entry, cx: &App) -> bool {
    let surfaces = cx.try_global::<Surfaces>();
    match entry.kind {
        Kind::Tab => surfaces.is_some_and(|s| s.open_tabs.contains(entry.id)),
        _ => surfaces
            .and_then(|s| s.records.panels.get(entry.id)?.shown)
            .unwrap_or(true),
    }
}

/// Turns the panel's tab on or off.
pub(super) fn set_on(id: &'static str, on: bool, window: &mut Window, cx: &mut App) {
    let Some((_, entry)) = find(id) else {
        return;
    };
    if entry.kind == Kind::Tab {
        crate::code_shell::with_shell(window, cx, |shell, window, cx| {
            if on {
                shell.plugin_open_tab(id.to_owned(), window, cx);
            } else {
                shell.plugin_close_tabs(id, window, cx);
            }
        });
    } else {
        remember(id, on, cx);
    }
    cx.refresh_windows();
}

/// Keeps whether the panel has its tab, and adds or removes the tab.
fn remember(id: &str, on: bool, cx: &mut App) {
    super::store::set_panel(id, |choice| choice.shown = Some(on), cx);
    sync(cx);
}

/// Moves the panel to `area`, where it shows unless it was turned off.
pub(super) fn set_area(id: &'static str, area: PanelArea, window: &mut Window, cx: &mut App) {
    let Some((_, entry)) = find(id) else {
        return;
    };
    if entry.kind == kind_of(area) {
        return;
    }
    let was_on = is_on(&entry, cx);
    if entry.kind == Kind::Tab {
        set_on(id, false, window, cx);
    }
    super::store::set_panel(id, |choice| choice.area = Some(area), cx);
    apply_choices(cx);
    sync(cx);
    if area == PanelArea::Tab && was_on {
        set_on(id, true, window, cx);
    }
    cx.refresh_windows();
}

/// Tabs follow the plugins that are on and the user's choices. New ones wait
/// for the choices to be read; the dock's are added by [`frame`].
pub(super) fn sync(cx: &mut App) {
    let Some(surfaces) = cx.try_global::<Surfaces>() else {
        return;
    };
    let loaded = surfaces.records.loaded;
    let stays = |id: &str, kind: Kind| {
        find(id).is_some_and(|(_, e)| e.available && e.kind == kind && is_on(&e, cx))
    };
    let right: Vec<&'static str> = (surfaces.right.keys().copied())
        .filter(|id| !stays(id, Kind::Right))
        .collect();
    let dock: Vec<&'static str> = (surfaces.docked.iter().map(|d| d.id))
        .filter(|id| !stays(id, Kind::Dock))
        .collect();
    let missing: Vec<Entry> = (entries().into_iter().map(|(_, e)| e))
        .filter(|e| loaded && e.kind == Kind::Right && e.available && is_on(e, cx))
        .filter(|e| !surfaces.right.contains_key(e.id))
        .collect();
    for id in right {
        // Out of the map first: what is still there when its tab closes was
        // closed by the user.
        if let Some(placed) = cx.global_mut::<Surfaces>().right.remove(id) {
            Placed::close(&placed, cx);
        }
        panel_tabs::remove(id, cx);
    }
    if !dock.is_empty() {
        let (gone, kept) = std::mem::take(&mut cx.global_mut::<Surfaces>().docked)
            .into_iter()
            .partition(|d| dock.contains(&d.id));
        cx.global_mut::<Surfaces>().docked = kept;
        for Docked { placed, handle, .. } in gone {
            Placed::close(&placed, cx);
            // Later: this may run inside one of the window's callbacks.
            cx.defer(move |cx| {
                crate::code_shell::in_window(cx, |window, cx| handle.close(window, cx));
            });
        }
    }
    for entry in missing {
        place_right(&entry, cx);
    }
}

fn place_right(entry: &Entry, cx: &mut App) {
    let id = entry.id;
    let placed = Placed::new(id, cx);
    let focus = placed.read(cx).focus.clone();
    cx.default_global::<Surfaces>()
        .right
        .insert(id, placed.clone());
    panel_tabs::show(
        PanelTab {
            id,
            title: entry.title,
            icon: entry.icon,
            view: placed.into(),
            focus: Some(focus),
            closable: true,
            on_close: Some(Rc::new(move |cx: &mut App| {
                if !cx.has_global::<Surfaces>() {
                    return;
                }
                if let Some(placed) = cx.global_mut::<Surfaces>().right.remove(id) {
                    Placed::close(&placed, cx);
                    remember(id, false, cx);
                }
            })),
        },
        cx,
    );
}

/// Opens the panel's tab in the right panel and shows it.
pub(super) fn open_right(entry: &Entry, window: &mut Window, cx: &mut App) {
    if !is_on(entry, cx) {
        remember(entry.id, true, cx);
    }
    let placed = (cx.try_global::<Surfaces>()).is_some_and(|s| s.right.contains_key(entry.id));
    if !placed {
        place_right(entry, cx);
    }
    panel_tabs::reveal(entry.id, window, cx);
}

/// Opens the panel's tab in the dock of the project in front and shows it.
pub(super) fn open_dock(entry: &Entry, window: &mut Window, cx: &mut App) {
    if !is_on(entry, cx) {
        remember(entry.id, true, cx);
    }
    let project = crate::code_shell::context::focused_checkout(cx).unwrap_or_default();
    if let Some(tab) = dock::find_tab(&project.project, entry.id, cx) {
        tab.reveal(window, cx);
    } else if let Err(error) = place_dock(entry, true, window, cx) {
        crate::code_shell::context::notice(error, window, cx);
    }
}

fn place_dock(
    entry: &Entry,
    reveal: bool,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    let id = entry.id;
    let placed = Placed::new(id, cx);
    let (focus, closed) = (placed.read(cx).focus.clone(), placed.downgrade());
    let tab = DockTab {
        id: id.into(),
        title: entry.title.into(),
        icon: entry.icon,
        view: placed.clone().into(),
        focus: Some(focus),
        controls: None,
        checkout: crate::code_shell::context::focused_checkout(cx).unwrap_or_default(),
        // Also when its project closes, which is no word about the panel.
        on_close: Some(Box::new(move |cx: &mut App| {
            if let Some(placed) = closed.upgrade() {
                Placed::close(&placed, cx);
            }
            if cx.has_global::<Surfaces>() {
                let docked = &mut cx.global_mut::<Surfaces>().docked;
                docked.retain(|d| d.placed.downgrade() != closed);
            }
        })),
        on_placement: None,
        reveal,
    };
    let handle = dock::add_tab(tab, window, cx)?;
    cx.default_global::<Surfaces>()
        .docked
        .push(Docked { id, placed, handle });
    Ok(())
}

/// The user closed a tab of a dock. A plugin's panel then stays away until
/// it is turned on or opened again.
pub(crate) fn dock_tab_closed(tab: &Entity<Terminal>, cx: &mut App) {
    let id = (cx.try_global::<Surfaces>()).and_then(|s| {
        let docked = (s.docked.iter()).find(|d| d.handle.0 == *tab)?;
        Some(docked.id)
    });
    if let Some(id) = id {
        // Later: this runs inside the shell.
        cx.defer(move |cx| remember(id, false, cx));
    }
}

/// Once a frame: an open dock gets the plugins' tabs it does not have yet.
/// They join what is in it, so opening a dock still starts a terminal.
pub(super) fn frame(shell: &Shell, cx: &mut App) {
    let Some(surfaces) = cx.try_global::<Surfaces>() else {
        return;
    };
    let workspace = &shell.workspace;
    let project = &workspace.project;
    let open = (workspace.docks.get(project)).is_some_and(|d| d.open && !d.terminals.is_empty());
    if !open || !surfaces.records.loaded {
        return;
    }
    let missing: Vec<Entry> = (entries().into_iter().map(|(_, e)| e))
        .filter(|e| e.kind == Kind::Dock && e.available && is_on(e, cx))
        .filter(|e| !surfaces.refused.contains(&(project.clone(), e.id)))
        .filter(|e| shell.find_dock_view(project, e.id, cx).is_none())
        .collect();
    for entry in missing {
        let project = project.clone();
        cx.defer(move |cx| {
            let placed = crate::code_shell::in_window(cx, |window, cx| {
                // A frame drawn before this ran asked for it too.
                if dock::find_tab(&project, entry.id, cx).is_some() {
                    return Ok(());
                }
                place_dock(&entry, false, window, cx)
            });
            if let Some(Err(error)) = placed {
                log::warn!("plugins: {} in the dock: {error}", entry.id);
                let refused = &mut cx.default_global::<Surfaces>().refused;
                refused.insert((project, entry.id));
            }
        });
    }
}

impl Shell {
    /// Closes the title tabs of a plugin's panel, in every project.
    pub(crate) fn plugin_close_tabs(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panes: Vec<i64> = (self.workspace.view_panes.iter())
            .filter(|(_, tab)| matches!(tab, TitleTab::Plugin(panel) if panel == id))
            .map(|(pane, _)| *pane)
            .collect();
        for pane in panes {
            self.close_plugin_pane(pane, window, cx);
        }
    }
}
