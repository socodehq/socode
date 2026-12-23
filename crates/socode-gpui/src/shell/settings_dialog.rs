//! Settings as a dialog over the workspace (Settings > General > Settings
//! open in): the same `SettingsView` and nav as the full window, in a card
//! above a scrim. The workspace stays drawn behind it, so what asks about
//! Settings asks one of two things: does it stand in the workspace's place
//! ([`Shell::settings_fill_window`]), or is it in front, however it is drawn
//! ([`Shell::settings_in_front`])?
use super::*;
use crate::settings::{FindSetting, NavBack, SettingsView};

/// The room kept around the card, and the size it grows to.
const MARGIN: f32 = 32.;
const MAX_WIDTH: f32 = 1120.;
const MAX_HEIGHT: f32 = 820.;
const HEADER_HEIGHT: f32 = 44.;

pub(super) struct SettingsDialog {
    /// The whole card: the nav and search sit outside the `SettingsView`.
    focus: FocusHandle,
    /// Who had the keyboard when it opened.
    restore: Option<FocusHandle>,
    /// The workspace's commands, which stop here ([`workspace_commands`]).
    blocked: Vec<Box<dyn gpui::Action>>,
}

/// The card's size in a window of `width` by `height`.
fn card_size(width: f32, height: f32) -> (f32, f32) {
    let fit = |room: f32, max: f32| (room - 2. * MARGIN).clamp(0., max);
    (fit(width, MAX_WIDTH), fit(height, MAX_HEIGHT))
}

/// Whether the command `name` acts on the workspace, and so must not reach it
/// from the dialog. Commands of the window, of Settings itself and of moving
/// the focus pass.
fn acts_on_workspace(name: &str) -> bool {
    if matches!(name, "application::WhatsNew" | "application::FeatureTour") {
        return true;
    }
    let Some((namespace, command)) = name.split_once("::") else {
        return false;
    };
    match namespace {
        "workspace" => !matches!(
            command,
            "FocusNext"
                | "FocusPrevious"
                | "DismissMenu"
                | "OpenSettings"
                | "SidebarAppearance"
                | "ShowBrowserPasswords"
                | "ZoomIn"
                | "ZoomOut"
                | "ResetZoom"
                | "Reload"
                | "About"
                | "MinimizeWindow"
                | "ZoomWindow"
        ),
        "browser" | "session_groups" | "plugin_views" | "run_ui" | "debug" => true,
        _ => false,
    }
}

/// One of each command that [`acts_on_workspace`]: those the menus and the
/// palette name, and those with an argument, known by their shortcuts.
fn workspace_commands(cx: &App) -> Vec<Box<dyn gpui::Action>> {
    let mut seen = HashSet::new();
    let named = (cx.all_action_names().iter())
        .filter(|name| acts_on_workspace(name))
        .filter_map(|name| cx.build_action(name, None).ok());
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let bound = (keymap.bindings())
        .map(|binding| binding.action())
        .filter(|action| acts_on_workspace(action.name()))
        .map(|action| action.boxed_clone());
    named
        .chain(bound)
        .filter(|action| seen.insert(action.name()))
        .collect()
}

impl Shell {
    /// Settings stand in the workspace's place: nothing of it is drawn.
    pub(super) fn settings_fill_window(&self) -> bool {
        self.settings.is_some() && self.settings_dialog.is_none()
    }

    /// Settings are in front, in the workspace's place or over it: the
    /// workspace takes no input.
    pub(super) fn settings_in_front(&self) -> bool {
        self.settings.is_some()
    }

    pub(super) fn settings_dialog_open(&self) -> bool {
        self.settings.is_some() && self.settings_dialog.is_some()
    }

    /// What the keyboard falls back to while the dialog is open.
    pub(super) fn settings_dialog_focus(&self, cx: &App) -> Option<FocusHandle> {
        (self.settings.as_ref())
            .filter(|_| self.settings_dialog.is_some())
            .map(|settings| settings.focus_handle(cx))
    }

    /// Whether the keyboard stays with the dialog, or with one opened over it:
    /// what the workspace does behind them must not take it. One that is
    /// nowhere goes to Settings.
    pub(super) fn settings_dialog_keeps_focus(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(settings) = self.settings_dialog_focus(cx) else {
            return false;
        };
        if (window.focused(cx)).is_none_or(|focused| focused == self.focus) {
            window.focus(&settings, cx);
        }
        true
    }

    /// `open_settings` is about to show its view in a dialog.
    pub(super) fn begin_settings_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_dialog = Some(SettingsDialog {
            focus: cx.focus_handle(),
            restore: window.focused(cx),
            blocked: workspace_commands(cx),
        });
        self.command_bar = None;
        self.close_browse_page_popovers(cx);
        // The switcher can be a dialog of its own, which no press beside closes.
        if let Some(panel) = &self.right_panel {
            let changes = panel.read(cx).changes.clone();
            changes.update(cx, |changes, cx| changes.close_branch_picker(cx));
        }
        // Menus, the palette and its like close as for a press beside them:
        // they would draw above it. Later, as the shell is being updated now.
        let shell = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let before = window.focused(cx);
            crate::popover::dismiss_all(window, cx);
            let after = window.focused(cx);
            let _ = shell.update(cx, |this, cx| {
                let settings = this.settings_dialog_focus(cx);
                if let (Some(dialog), Some(settings)) = (&mut this.settings_dialog, settings)
                    && after != before
                {
                    // Where a menu returned the keyboard is where it was.
                    dialog.restore = after;
                    window.focus(&settings, cx);
                }
            });
        });
        // Cached views paint again, so native ones hide.
        window.refresh();
    }

    /// Settings closed: the keyboard returns to where it was before the
    /// dialog, or to the active pane.
    pub(super) fn end_settings_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.settings_dialog.take();
        if dialog.is_some() {
            window.refresh();
        }
        match dialog
            .and_then(|dialog| dialog.restore)
            .filter(|restore| self.focus.contains(restore, window))
        {
            Some(restore) => {
                // A web page needs the native keyboard too.
                let page = (self.browser_pages.values())
                    .map(|(page, _)| page.clone())
                    .find(|page| page.focus_handle(cx) == restore);
                match page {
                    Some(page) => page.update(cx, |page, cx| page.focus(window, cx)),
                    None => window.focus(&restore, cx),
                }
            }
            None => self.focus_active(window, cx),
        }
    }

    /// Draws a dialog that can open from Settings, or while they are open,
    /// above the Settings dialog.
    pub(super) fn over_settings(&self, modal: impl IntoElement) -> AnyElement {
        if self.settings_dialog_open() {
            // The priority of `window_overlay`: later in the tree is above.
            gpui::deferred(modal).with_priority(30).into_any_element()
        } else {
            modal.into_any_element()
        }
    }

    /// The settings nav, in the rail's place or in the dialog.
    pub(super) fn settings_nav(
        &self,
        settings: &Entity<SettingsView>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let section = settings.read(cx).section;
        let search = settings.update(cx, |v, cx| v.search_field(true, cx));
        let select = cx.weak_entity();
        let back = select.clone();
        crate::settings::nav(
            section,
            search,
            move |section, window, cx| {
                let _ = select.update(cx, |this, cx| {
                    this.select_settings(section, cx);
                    // The nav sits outside Settings: its keys (⌘F) stay
                    // with it.
                    if let Some(settings) = &this.settings {
                        window.focus(&settings.focus_handle(cx), cx);
                    }
                });
            },
            self.settings_fill_window().then(|| {
                Box::new(move |window: &mut Window, cx: &mut App| {
                    let _ = back.update(cx, |this, cx| this.close_settings(window, cx));
                }) as NavBack
            }),
        )
    }

    pub(super) fn settings_dialog_modal(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.settings_dialog.as_ref()?;
        let settings = self.settings.clone()?;
        let viewport = window.viewport_size();
        let (width, height) = card_size(viewport.width.as_f32(), viewport.height.as_f32());
        let nav_width = if width < 800. { 180. } else { 224. };
        let nav = self.settings_nav(&settings, cx);
        let restore = settings.update(cx, |view, cx| view.restore_button(cx));
        let step = |forward: bool| {
            let focus = dialog.focus.clone();
            let fallback = settings.focus_handle(cx);
            move |window: &mut Window, cx: &mut App| {
                step_focus(forward, &focus, &fallback, window, cx)
            }
        };
        let (next, previous) = (step(true), step(false));
        let search = settings.clone();
        let card = crate::modal::card()
            .id("settings-dialog")
            .debug_selector(|| "settings-dialog".into())
            .role(Role::Dialog)
            .aria_label("Settings")
            .track_focus(&dialog.focus)
            // ⌘F from the nav and the title bar too.
            .key_context("SettingsView")
            .on_action(move |_: &FindSetting, window, cx| {
                search.update(cx, |view, cx| view.focus_search(window, cx));
            })
            .on_action(move |_: &FocusNext, window, cx| next(window, cx))
            .on_action(move |_: &FocusPrevious, window, cx| previous(window, cx))
            .map(|card| {
                (dialog.blocked.iter()).fold(card, |card, action| {
                    card.on_boxed_action(&**action, |_, _, _| {})
                })
            })
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .h(px(HEADER_HEIGHT))
                    .flex_shrink_0()
                    .pl_4()
                    .pr_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(content(0.1))
                    .child(crate::modal::title("Settings").flex_1().min_w_0())
                    .children(restore)
                    .child(
                        icon_button("settings-dialog-close", "Close Settings", "x")
                            .debug_selector(|| "settings-dialog-close".into())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_settings(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .w(px(nav_width))
                            .h_full()
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(content(0.07))
                            .child(nav),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .overflow_hidden()
                            .child(settings),
                    ),
            );
        let weak = cx.weak_entity();
        let overlay = crate::modal::overlay("settings-dialog", card, move |window, cx| {
            let _ = weak.update(cx, |this, cx| this.close_settings(window, cx));
        });
        Some(crate::modal::window_overlay(window, overlay).into_any_element())
    }
}

/// Tab within the dialog: the workspace's stops, drawn behind it, are passed
/// over.
fn step_focus(
    forward: bool,
    dialog: &FocusHandle,
    fallback: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let mut passed = Vec::new();
    loop {
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        match window.focused(cx) {
            Some(focus) if dialog.contains(&focus, window) => return,
            Some(focus) if !passed.contains(&focus) => passed.push(focus),
            // Round the window once: nothing in the dialog takes Tab.
            _ => return window.focus(fallback, cx),
        }
    }
}

#[cfg(test)]
#[path = "settings_dialog_tests.rs"]
mod tests;
