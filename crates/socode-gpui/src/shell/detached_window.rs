//! Tabs in windows of their own (docs/native/tab-groups.md, "Windows"): a
//! tab dragged out of the main window, or moved with its menu, shows in a
//! window holding only a tab strip and the tab's body.
//!
//! The shell keeps owning every view, so a moved chat, shell or page goes on
//! undisturbed; `Workspace::windows` says which window holds which tab. A
//! window redraws whenever something its last frame read is notified, so
//! [`DetachedRoot`] never touches the shell while it draws: it would redraw
//! with every change anywhere in the app. It draws a [`DetachedSnapshot`]
//! the shell hands it, and only when that differs from the last one.
use super::app_views::AppView;
use super::drag_ghost::{DragGhost, GHOST_WINDOW, GhostHint, GhostView, ghost_in_window};
use super::group_strip::{STRIP_TAB_MIN_WIDTH, TabFace, face_tile, lit_plate};
use super::shortcuts::{KeyHost, Shortcuts};
use super::*;
use crate::artifact::strip_buttons;
use crate::browser::BrowserPage;
use crate::image_lightbox::{self, ImageLightbox};
use crate::review::ReviewPane;
use crate::screens::{self, Frame};
use crate::workspace::DetachedWindow;
use gpui::{
    Action, AnyWindowHandle, Task, TitlebarOptions, WeakEntity, WindowBounds, WindowHandle,
    WindowOptions, point, size,
};
use std::{cell::RefCell, rc::Rc, time::Duration};

pub(super) const KEY_CONTEXT: &str = "Workspace DetachedWindow";
const STRIP_HEIGHT: f32 = 36.;
const MIN_SIZE: (f32, f32) = (420., 320.);
/// How far a new window's corner is up and left of the drop, so its tab
/// lands under the pointer.
pub(super) const DROP_OFFSET: (f32, f32) = (if OWN_TITLE_BAR { 130. } else { 60. }, 16.);
/// A window's place is saved once it has rested this long.
const SAVE_DELAY: Duration = Duration::from_millis(500);
/// A press turns into a drag after this much movement.
const DRAG_START: f32 = 4.;

/// What a detached window's body shows.
#[derive(Clone, PartialEq)]
pub(super) enum DetachedBody {
    Chat(Entity<Conversation>),
    Review(Entity<ReviewPane>),
    Terminal(Entity<Terminal>),
    Browser(Entity<BrowserPage>),
    Database(Entity<crate::database::DatabaseView>),
    Api(Entity<crate::api::ApiView>),
}

#[derive(Clone, PartialEq)]
pub(super) struct DetachedTab {
    pub id: i64,
    pub face: TabFace,
    /// A working or waiting session's mark, which draws itself.
    pub live: Option<Entity<SessionMark>>,
}

/// Everything a detached window draws, but for what its views draw.
#[derive(Clone, PartialEq)]
pub(super) struct DetachedSnapshot {
    pub tabs: Vec<DetachedTab>,
    pub visible: i64,
    pub body: Option<DetachedBody>,
    pub zoom: f32,
    pub glass: bool,
}

impl DetachedSnapshot {
    fn title(&self) -> SharedString {
        (self.tabs.iter())
            .find(|tab| tab.id == self.visible)
            .map(|tab| tab.face.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "SOCode".into())
            .into()
    }
}

/// Where a window last drew its strip and tabs. Shared with the shell, which
/// must find a drop's slot while another window's root is being updated.
#[derive(Clone, Default)]
pub(super) struct StripSlots {
    strip: AnchorSlot,
    tabs: Rc<RefCell<Vec<(i64, AnchorSlot)>>>,
}

impl StripSlots {
    fn slot(&self, id: i64) -> AnchorSlot {
        let mut tabs = self.tabs.borrow_mut();
        if let Some((_, slot)) = tabs.iter().find(|(tab, _)| *tab == id) {
            return slot.clone();
        }
        let slot = AnchorSlot::default();
        tabs.push((id, slot.clone()));
        slot
    }
    /// The tab slot nearest `position` when it is on the strip.
    fn index_at(&self, position: Point<Pixels>, order: &[i64]) -> Option<usize> {
        if !self.strip.get()?.contains(&position) {
            return None;
        }
        let before = (order.iter()).position(|id| {
            (self.slot(*id).get()).is_some_and(|bounds| position.x < bounds.center().x)
        });
        Some(before.unwrap_or(order.len()))
    }
}

/// An open detached window, as the shell knows it.
pub(super) struct DetachedHost {
    pub handle: WindowHandle<DetachedRoot>,
    slots: StripSlots,
}

/// The shell's side of its detached windows.
#[derive(Default)]
pub(super) struct DetachedWindows {
    pub open: HashMap<u64, DetachedHost>,
    /// Redraws a tab's window when the tab's view changes what its tab shows.
    watches: HashMap<i64, (gpui::EntityId, Subscription)>,
    sync_pending: bool,
    /// The window to bring forward once it shows its tab.
    front: Option<u64>,
    /// The detached window the user is in, while it is one.
    pub active: Option<u64>,
}

/// Where a tab dragged over the screen was let go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum WindowDrop {
    /// Over the main window, in its coordinates.
    Main(Point<Pixels>),
    /// Over a detached window, before its tab at `index`.
    Detached { window: u64, index: usize },
    /// Over none of the windows that take tabs, at a place on the screen.
    Outside(Point<Pixels>),
}

struct TabDrag {
    id: i64,
    start: Point<Pixels>,
    position: Point<Pixels>,
    active: bool,
}

struct TabMenu {
    menu: Entity<Menu>,
    anchor: Anchor,
    _events: Subscription,
}

/// A detached window's root: its strip and the shown tab's body.
pub(crate) struct DetachedRoot {
    shell: WeakEntity<Shell>,
    id: u64,
    pub(super) snapshot: DetachedSnapshot,
    pub(super) focus: FocusHandle,
    slots: StripSlots,
    scroll: ScrollHandle,
    /// The tab last scrolled into view.
    shown: Option<i64>,
    hover: Option<i64>,
    drag: Option<TabDrag>,
    pub(super) drag_ghost: Entity<DragGhost>,
    skip_click: bool,
    menu: Option<TabMenu>,
    lightbox: Option<(Entity<ImageLightbox>, [Subscription; 2])>,
    _shortcuts: Shortcuts,
    save_bounds: Option<Task<()>>,
    _observations: Vec<Subscription>,
    #[cfg(test)]
    pub(super) renders: usize,
}

impl DetachedRoot {
    fn new(
        shell: WeakEntity<Shell>,
        id: u64,
        snapshot: DetachedSnapshot,
        slots: StripSlots,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let mut observations = Vec::new();
        // Closed with the main window while another one (Little) keeps the
        // app open: the workspace keeps the window for the next start.
        if let Some(shell) = shell.upgrade() {
            observations.push(
                cx.observe_release_in(&shell, window, |_, _, window, _| window.remove_window()),
            );
        }
        let handle = window.window_handle();
        observations.extend([
            cx.observe_self(move |this, cx| this.schedule_drag_ghost(handle, cx)),
            cx.on_focus_lost(window, |this, window, cx| {
                let target = window
                    .focus_lost_restore_target(cx)
                    .unwrap_or_else(|| this.focus.clone());
                window.focus(&target, cx);
            }),
            cx.observe_window_bounds(window, |this, window, cx| this.bounds_changed(window, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                let (id, active) = (this.id, window.is_window_active());
                this.with_shell(cx, move |shell, cx| {
                    shell.detached_activation(id, active, cx)
                });
            }),
        ]);
        let owner = shell.clone();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = owner.update(cx, |shell, cx| shell.detached_window_closed(id, cx));
            true
        });
        let shortcuts = shortcuts::install(cx.weak_entity(), window, cx);
        Self {
            shell,
            id,
            snapshot,
            focus,
            slots,
            scroll: ScrollHandle::new(),
            shown: None,
            hover: None,
            drag: None,
            drag_ghost: cx.new(|_| Default::default()),
            skip_click: false,
            menu: None,
            lightbox: None,
            _shortcuts: shortcuts,
            save_bounds: None,
            _observations: observations,
            #[cfg(test)]
            renders: 0,
        }
    }

    /// Runs `f` on the shell: from an event, never while drawing.
    fn with_shell(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Shell, &mut Context<Shell>) + 'static,
    ) {
        // The shell may be what is updating this window right now.
        let shell = self.shell.clone();
        cx.defer(move |cx| {
            let _ = shell.update(cx, f);
        });
    }

    /// As `with_shell`, with this window, for a question asked in it.
    fn with_shell_in(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
    ) {
        let shell = self.shell.clone();
        window.defer(cx, move |window, cx| {
            let _ = shell.update(cx, |shell, cx| f(shell, window, cx));
        });
    }

    fn apply(&mut self, snapshot: DetachedSnapshot, window: &mut Window, cx: &mut Context<Self>) {
        if self.snapshot == snapshot {
            return;
        }
        let title = snapshot.title();
        if self.snapshot.title() != title {
            window.set_window_title(&title);
        }
        if self.snapshot.glass != snapshot.glass {
            window.set_background_appearance(window_backdrop(snapshot.glass));
        }
        let turned = self.snapshot.body != snapshot.body;
        let open = |id: &i64| snapshot.tabs.iter().any(|tab| tab.id == *id);
        (self.slots.tabs.borrow_mut()).retain(|(id, _)| open(id));
        self.hover = self.hover.filter(open);
        if self.drag.as_ref().is_some_and(|drag| !open(&drag.id)) {
            self.drag = None;
        }
        self.snapshot = snapshot;
        if turned && window.is_window_active() {
            self.focus_body(window, cx);
        }
        cx.notify();
    }

    /// The shown tab takes the keyboard.
    pub(super) fn focus_body(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.snapshot.body, Some(DetachedBody::Browser(_))) {
            keyboard_from_pages(window);
        }
        match &self.snapshot.body {
            Some(DetachedBody::Chat(chat)) => {
                let focus = chat.read(cx).input.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            Some(DetachedBody::Review(review)) => {
                review.update(cx, |review, cx| review.focus_active(window, cx))
            }
            Some(DetachedBody::Terminal(terminal)) => {
                let focus = terminal.focus_handle(cx);
                window.focus(&focus, cx);
            }
            Some(DetachedBody::Browser(page)) => page.update(cx, |page, cx| page.focus(window, cx)),
            Some(DetachedBody::Database(view)) => {
                let focus = view.focus_handle(cx);
                window.focus(&focus, cx);
            }
            Some(DetachedBody::Api(view)) => {
                let focus = view.focus_handle(cx);
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus, cx),
        }
    }

    fn bounds_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_fullscreen() {
            return;
        }
        self.save_bounds = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let (id, bounds) = (this.id, screens::saved_bounds(window));
                this.with_shell(cx, move |shell, cx| {
                    shell.save_detached_bounds(id, bounds, cx)
                });
            });
        }));
    }

    fn order(&self) -> Vec<i64> {
        self.snapshot.tabs.iter().map(|tab| tab.id).collect()
    }

    fn select(&mut self, id: i64, cx: &mut Context<Self>) {
        self.menu = None;
        self.with_shell(cx, move |shell, cx| {
            shell.reveal_detached(id, cx);
        });
    }

    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        let tabs = self.order();
        let Some(at) = tabs.iter().position(|id| *id == self.snapshot.visible) else {
            return;
        };
        let next = (at as isize + step).rem_euclid(tabs.len() as isize) as usize;
        self.select(tabs[next], cx);
    }

    fn close(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.with_shell_in(window, cx, move |shell, window, cx| {
            shell.close_detached_tab(id, window, cx)
        });
        cx.notify();
    }

    /// ⇧⌘W: as the window's close button, its tabs go back to the main one.
    fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        self.with_shell(cx, move |shell, cx| shell.detached_window_closed(id, cx));
        window.remove_window();
    }

    /// An action the main window answers runs there, brought forward.
    fn forward(&mut self, action: Box<dyn Action>, cx: &mut Context<Self>) {
        let id = self.snapshot.visible;
        self.with_shell(cx, move |shell, cx| {
            shell.forwarded_from(id, action, cx);
        });
    }

    // ---- Dragging ----

    fn press_tab(&mut self, id: i64, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.skip_click = false;
        self.menu = None;
        self.drag = Some(TabDrag {
            id,
            start: event.position,
            position: event.position,
            active: false,
        });
        cx.notify();
    }

    fn move_drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        // A press whose release never arrived must not go on as a drag.
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            cx.notify();
            return;
        }
        let delta = event.position - drag.start;
        if !drag.active && delta.x.as_f32().hypot(delta.y.as_f32()) < DRAG_START {
            return;
        }
        drag.active = true;
        drag.position = event.position;
        self.skip_click = true;
        cx.notify();
    }

    fn drop_drag(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        cx.notify();
        let own = Bounds::new(Point::default(), window.viewport_size()).contains(&position);
        if own {
            let slot = self.slots.index_at(position, &self.order());
            if let (true, Some(index)) = (drag.active, slot) {
                let (window, id) = (self.id, drag.id);
                self.with_shell(cx, move |shell, cx| {
                    shell.move_to_detached(id, window, Some(index), cx);
                });
            }
            return;
        }
        let screen = Frame::of(window).to_screen(position);
        let (id, source) = (drag.id, window.window_handle());
        // Deferred: the shell looks at every window, this one included.
        self.with_shell(cx, move |shell, cx| {
            shell.drop_detached_tab(id, screen, source, cx)
        });
    }

    /// Follows a drag to wherever the pointer goes: a plain listener hears
    /// nothing once the pointer has left the window.
    fn drag_watch(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.drag.as_ref()?;
        Some(pointer_watch(
            cx.weak_entity(),
            |this, event, _, cx| this.move_drag(event, cx),
            |this, event, window, cx| this.drop_drag(event.position, window, cx),
        ))
    }

    /// Keeps the dragged tab's page by the pointer while it is off the
    /// strip (`drag_ghost`).
    fn schedule_drag_ghost(&mut self, handle: AnyWindowHandle, cx: &mut Context<Self>) {
        let dragged = (self.drag.as_ref()).filter(|drag| drag.active);
        if !GHOST_WINDOW || !(dragged.is_some() || self.drag_ghost.read(cx).is_shown()) {
            return;
        }
        let drag = (dragged.filter(|_| self.insert_index().is_none()))
            .map(|drag| (drag.id, drag.position));
        let (shell, ghost) = (self.shell.clone(), self.drag_ghost.clone());
        // The shell and this window may be what is being updated.
        cx.defer(move |cx| {
            let want = drag.and_then(|(id, position)| {
                let (screen, inside) = handle
                    .update(cx, |_, window, _| {
                        let area = Bounds::new(Point::default(), window.viewport_size());
                        (
                            Frame::of(window).to_screen(position),
                            area.contains(&position),
                        )
                    })
                    .ok()?;
                let outside = (!inside).then_some((screen, handle));
                let source = DragSource::Pane(id);
                let page =
                    (shell.update(cx, |shell, cx| shell.ghost_of(source, outside, cx))).ok()??;
                Some((page, screen))
            });
            DragGhost::follow(&ghost, want, cx);
        });
    }

    /// The same page where it cannot be a window: drawn in this one.
    fn ghost_here(&self) -> Option<AnyElement> {
        let drag = self.drag.as_ref().filter(|drag| drag.active)?;
        if GHOST_WINDOW || self.insert_index().is_some() {
            return None;
        }
        let tab = self.snapshot.tabs.iter().find(|tab| tab.id == drag.id)?;
        let page = super::drag_ghost::GhostPage {
            face: tab.face.clone(),
            hint: GhostHint::DragOut,
            zoom: self.snapshot.zoom,
        };
        Some(ghost_in_window(&page, drag.position))
    }

    /// Where the dragged tab would land in this strip.
    fn insert_index(&self) -> Option<usize> {
        let drag = self.drag.as_ref().filter(|drag| drag.active)?;
        self.slots.index_at(drag.position, &self.order())
    }

    // ---- The tab menu ----

    fn open_menu(
        &mut self,
        id: i64,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let more = self.snapshot.tabs.len() > 1;
        let items: Vec<MenuItem> = vec![
            MenuAction::new("close", "Close")
                .shortcut(format!("{MOD}W"))
                .into(),
            MenuAction::new("others", "Close Others")
                .disabled(!more)
                .into(),
            MenuItem::Separator,
            MenuAction::new("new-window", "Move to New Window")
                .disabled(!more)
                .into(),
            MenuAction::new("main-window", "Move Back to Main Window").into(),
        ];
        let menu = cx.new(|cx| Menu::new("Tab", items, window, cx).width(240.));
        let events = cx.subscribe_in(&menu, window, move |this, _, event, window, cx| {
            this.menu = None;
            cx.notify();
            if let MenuEvent::Picked(action, _) = event {
                this.run_menu(id, action, window, cx);
            }
        });
        self.menu = Some(TabMenu {
            menu,
            anchor: Anchor::Point(at),
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn run_menu(
        &mut self,
        id: i64,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            "close" => self.close(id, window, cx),
            "others" => {
                for other in self.order() {
                    if other != id {
                        self.close(other, window, cx);
                    }
                }
            }
            "new-window" => {
                let from = Frame::of(window).to_screen(point(px(30.), px(30.)));
                self.with_shell(cx, move |shell, cx| {
                    shell.detach_to_new_window(id, Some(from), cx)
                });
            }
            "main-window" => self.with_shell(cx, move |shell, cx| {
                shell.in_main_window(cx, move |shell, window, cx| {
                    shell.move_to_main_window(id, window, cx)
                })
            }),
            _ => {}
        }
    }

    // ---- Drawing ----

    fn tab(&self, ix: usize, tab: &DetachedTab, cx: &mut Context<Self>) -> AnyElement {
        let id = tab.id;
        let active = id == self.snapshot.visible;
        let hovered = self.hover == Some(id);
        let dragged = (self.drag.as_ref()).is_some_and(|drag| drag.active && drag.id == id);
        let (tile, mark) = face_tile(&tab.face.mark, tab.live.as_ref());
        let title = tab.face.title.clone();
        let dirty = tab.face.dirty;
        let insert = self.insert_index();
        let last = ix + 1 == self.snapshot.tabs.len();
        let bar = |left: bool| {
            div()
                .debug_selector(|| "detached-insert".into())
                .absolute()
                .top(px((STRIP_HEIGHT - 22.) / 2.))
                .h(px(22.))
                .w(px(2.))
                .rounded_full()
                .bg(accent_color())
                .map(|d| {
                    if left {
                        d.left(px(-2.))
                    } else {
                        d.right(px(-2.))
                    }
                })
        };
        div()
            .id(("detached-tab", id as usize))
            .debug_selector(move || format!("detached-tab-{id}"))
            .group("detached-tab")
            .role(Role::Tab)
            .aria_label(title.clone())
            .aria_selected(active)
            .cursor_pointer()
            .relative()
            .flex_1()
            .min_w(px(STRIP_TAB_MIN_WIDTH))
            .max_w(px(TITLE_TAB_MAX_WIDTH))
            .h_full()
            .flex()
            .items_center()
            .when(dragged, |d| d.opacity(0.5))
            .child(self.slots.slot(id).probe())
            .child(
                title_tab_plate(active, hovered)
                    .when(active, |d| d.bg(lit_plate(false)))
                    .w_full()
                    .min_w_0()
                    .gap(px(TAB_TILE_GAP))
                    .group_hover("detached-tab", move |s| {
                        s.bg(if active {
                            lit_plate(true)
                        } else {
                            title_tab_fill(active, true)
                        })
                    })
                    .pr_7()
                    .child(crate::tab_tile::mark_tile(&TAB_TILE, tile, mark))
                    .child(
                        div()
                            .id(("detached-tab-title", id as usize))
                            .tooltip(tip(title.clone()))
                            .flex_1()
                            .min_w_0()
                            .h(px(20.))
                            .text_size(px(TITLE_TAB_TEXT_SIZE))
                            .text_color(content(if active { 1. } else { 0.55 }))
                            .group_hover("detached-tab", |s| s.text_color(content(1.)))
                            .child(crate::tab_label::tab_label(title.clone())),
                    ),
            )
            .child(self.close_button(id, &title, active, dirty, cx))
            .when(insert == Some(ix), |d| d.child(bar(true)))
            .when(last && insert == Some(ix + 1), |d| d.child(bar(false)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.press_tab(id, event, cx);
                }),
            )
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                if *hovered {
                    this.hover = Some(id);
                } else if this.hover == Some(id) {
                    this.hover = None;
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_menu(id, event.position, window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close(id, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !std::mem::take(&mut this.skip_click) {
                    this.select(id, cx);
                }
            }))
            .into_any_element()
    }

    fn close_button(
        &self,
        id: i64,
        title: &str,
        active: bool,
        dirty: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(("detached-tab-close", id as usize))
            .debug_selector(move || format!("detached-tab-close-{id}"))
            .group("detached-tab-close")
            .role(Role::Button)
            .aria_label(format!("Close {title}"))
            .tooltip(tip("Close Tab"))
            .absolute()
            .right(px(4.))
            .top(px((STRIP_HEIGHT - 20.) / 2.))
            .size(px(20.))
            .rounded_sm()
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(content(0.1)))
            .when(dirty, |d| {
                d.child(
                    div()
                        .debug_selector(move || format!("detached-tab-dirty-{id}"))
                        .absolute()
                        .top(px(7.))
                        .left(px(7.))
                        .size(px(6.))
                        .rounded_full()
                        .bg(content(0.7))
                        .group_hover("detached-tab", |s| s.opacity(0.)),
                )
            })
            .child(
                div()
                    .absolute()
                    .top_1()
                    .left_1()
                    .size(px(12.))
                    .opacity(if active && !dirty { 1. } else { 0. })
                    .group_hover("detached-tab", |s| s.opacity(1.))
                    .child(
                        icon("close", 12.)
                            .group_hover("detached-tab-close", |s| s.text_color(content(1.))),
                    ),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close(id, window, cx);
            }))
            .into_any_element()
    }

    fn body(&self, cx: &App) -> Option<AnyElement> {
        // Redrawn only when the view itself changes, not with the strip.
        let full = || StyleRefinement::default().size_full();
        Some(match self.snapshot.body.as_ref()? {
            DetachedBody::Chat(chat) => chat.clone().cached(full()).into_any_element(),
            // A plugin's page is a native view: a replayed frame would not
            // place it (see `Shell::file_pane_surface`).
            DetachedBody::Review(review) if review.read(cx).shows_native_page(cx) => {
                review.clone().into_any_element()
            }
            DetachedBody::Review(review) => review.clone().cached(full()).into_any_element(),
            DetachedBody::Terminal(terminal) => Terminal::placed(terminal.clone(), cx),
            DetachedBody::Browser(page) => page.clone().into_any_element(),
            DetachedBody::Database(view) => view.clone().cached(full()).into_any_element(),
            DetachedBody::Api(view) => view.clone().cached(full()).into_any_element(),
        })
    }

    fn sync_zoom(&self, window: &mut Window, cx: &mut Context<Self>) {
        let zoom = self.snapshot.zoom;
        if (window.content_zoom() - zoom).abs() >= f32::EPSILON {
            window.defer(cx, move |window, cx| {
                window.set_content_zoom(zoom, cx);
                place_lights(window);
            });
        }
    }

    fn open_lightbox(
        &mut self,
        open: &image_lightbox::Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = self.snapshot.visible;
        let view = cx.new(|cx| ImageLightbox::new(open.clone(), window, cx));
        let closed = cx.subscribe(&view, |this, _, _: &image_lightbox::Closed, cx| {
            this.lightbox = None;
            cx.notify();
        });
        let annotated = cx.subscribe(
            &view,
            move |this, _, notes: &image_lightbox::Annotated, cx| {
                let notes = notes.clone();
                this.with_shell(cx, move |shell, cx| {
                    shell.send_image_notes(Some(owner), &notes, cx)
                });
            },
        );
        self.lightbox = Some((view, [closed, annotated]));
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() || self.drag.take().is_some() {
            cx.notify();
        } else if let Some(DetachedBody::Chat(chat)) = &self.snapshot.body {
            chat.update(cx, |chat, cx| chat.stop_by_user(cx));
        }
    }

    /// The window's own shortcuts, and the ones the main window answers.
    fn actions(
        &self,
        root: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        macro_rules! forward {
            ($root:expr, $($action:ty),+ $(,)?) => {
                $root$(.on_action(cx.listener(|this, action: &$action, _, cx| {
                    this.forward(action.boxed_clone(), cx)
                })))+
            };
        }
        let root = root
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close(this.snapshot.visible, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &CloseAllTabs, window, cx| this.close_window(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CloseOtherTabs, window, cx| {
                this.run_menu(this.snapshot.visible, "others", window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &CycleNextTab, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &CyclePreviousTab, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, action: &ActivateTab, _, cx| {
                let tabs = this.order();
                // A negative slot is the last tab, as in the main window.
                let ix = usize::try_from(action.0).unwrap_or(tabs.len().saturating_sub(1));
                if let Some(id) = tabs.get(ix) {
                    this.select(*id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DismissMenu, _, cx| this.dismiss(cx)))
            .on_action(cx.listener(|this, _: &SwitchModel, window, cx| {
                if let Some(DetachedBody::Chat(chat)) = &this.snapshot.body {
                    chat.update(cx, |chat, cx| chat.toggle_recent_models(window, cx));
                }
            }))
            .on_action(
                cx.listener(|this, _: &crate::browser::ToggleBrowserDevTools, _, cx| {
                    if let Some(DetachedBody::Browser(page)) = &this.snapshot.body {
                        page.update(cx, |page, cx| page.toggle_dev_tools(cx));
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| {
                this.with_shell(cx, |shell, cx| shell.step_ui_scale(1, cx))
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| {
                this.with_shell(cx, |shell, cx| shell.step_ui_scale(-1, cx))
            }))
            .on_action(cx.listener(|this, _: &ResetZoom, _, cx| {
                this.with_shell(cx, |shell, cx| shell.step_ui_scale(0, cx))
            }))
            .on_action(
                cx.listener(|this, open: &image_lightbox::Open, window, cx| {
                    this.open_lightbox(open, window, cx)
                }),
            )
            .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
            .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
            .on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPrevious, window, cx| window.focus_prev(cx));
        forward!(
            root,
            crate::Quit,
            crate::file_editor::OpenPath,
            OpenArtifact,
            OpenArtifacts,
            OpenChat,
            crate::file_editor::ToggleAutosave,
            crate::api::SendCurl,
            crate::browser::history_view::ShowBrowserHistory,
            crate::browser::ShowBrowserPasswords,
            NewCodex,
            NewClaude,
            NewTerminal,
            NewBrowser,
            ReopenClosedTab,
            OpenSettings,
            OpenCommandPalette,
            SearchEverywhere,
            GoToFile,
            FindInFiles,
            SwitchProject,
        )
    }
}

/// An element that hears every move and left release while it is drawn,
/// over the window or not.
pub(super) fn pointer_watch<T: 'static>(
    view: WeakEntity<T>,
    moved: impl Fn(&mut T, &MouseMoveEvent, &mut Window, &mut Context<T>) + 'static,
    released: impl Fn(&mut T, &MouseUpEvent, &mut Window, &mut Context<T>) + 'static,
) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let target = view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = target.update(cx, |this, cx| moved(this, event, window, cx));
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    let _ = view.update(cx, |this, cx| released(this, event, window, cx));
                }
            });
        },
    )
    .absolute()
    .size_0()
    .into_any_element()
}

impl Render for DetachedRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        self.sync_zoom(window, cx);
        let visible = self.snapshot.visible;
        if self.shown.replace(visible) != Some(visible)
            && let Some(ix) = self.order().iter().position(|id| *id == visible)
        {
            self.scroll.scroll_to_item(ix);
        }
        let tabs: Vec<_> = (self.snapshot.tabs.iter().enumerate())
            .map(|(ix, tab)| self.tab(ix, tab, cx))
            .collect();
        let artifact = match &self.snapshot.body {
            Some(DetachedBody::Review(review)) => review.read(cx).artifact(),
            _ => None,
        };
        let strip = div()
            .id("detached-strip")
            .debug_selector(|| "detached-strip".into())
            .role(Role::TabList)
            .aria_label("Tabs")
            .relative()
            .h(px(STRIP_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .border_b_1()
            .border_color(crate::right_panel::stroke())
            .flex()
            .child(self.slots.strip.probe())
            .when(OWN_TITLE_BAR && !window.is_fullscreen(), |d| {
                d.child(
                    titlebar_drag_area()
                        .flex_none()
                        .w(px(lights_width(window.content_zoom()))),
                )
            })
            .child(
                div()
                    .id("detached-strip-tabs")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .px(px(STRIP_LEAD))
                    .children(tabs)
                    .when(OWN_TITLE_BAR, |d| {
                        d.child(titlebar_drag_area().flex_1().min_w(px(STRIP_DRAG_ROOM)))
                    }),
            )
            .children(artifact.map(|view| {
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .pr(px(STRIP_TRAIL))
                    .children(strip_buttons(&view, cx))
            }));
        let root = div()
            .id("detached-window")
            .debug_selector(|| "detached-window".into())
            .role(Role::Application)
            .aria_label("SOCode")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(shell_fill())
            .text_color(content(1.))
            .font_family(crate::fonts::UI);
        self.actions(root, cx)
            .child(strip)
            .child(
                div()
                    .debug_selector(|| "detached-body".into())
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .children(self.body(cx)),
            )
            .children(self.drag_watch(cx))
            .children(self.ghost_here())
            .children(self.menu.as_ref().map(|open| {
                menu_popover(&open.menu, open.anchor.clone(), cx)
                    .gap(0.)
                    .into_any_element()
            }))
            .children((self.lightbox.as_ref()).map(|(view, _)| image_lightbox::overlay(view)))
            // Hides pages not painted in this frame, as in every window that
            // hosts them.
            .child(crate::browser::sweep())
    }
}

impl KeyHost for DetachedRoot {
    fn root_focus(&self) -> FocusHandle {
        self.focus.clone()
    }
    fn repair_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_body(window, cx);
    }
}

// ---- The shell's side ----

impl Shell {
    /// Brings the detached windows in line with the workspace, once the
    /// current update is over.
    pub(super) fn schedule_detached_sync(&mut self, cx: &mut Context<Self>) {
        if (self.workspace.windows.is_empty() && self.detached.open.is_empty())
            || self.main_window.is_none()
            || std::mem::replace(&mut self.detached.sync_pending, true)
        {
            return;
        }
        let shell = cx.entity();
        cx.defer(move |cx| sync_detached(&shell, cx));
    }

    /// What detached window `window` shows now.
    fn detached_snapshot(
        &mut self,
        window: &DetachedWindow,
        cx: &mut Context<Self>,
    ) -> DetachedSnapshot {
        let body = self.detached_body(window.visible, cx);
        let tabs = (window.tabs.iter())
            .filter_map(|id| {
                let face = self.tab_face(*id, cx)?;
                let live = match &face.mark {
                    PaneMark::Session(_, Some(lit)) => self.tab_marks.get(lit).cloned(),
                    _ => None,
                };
                Some(DetachedTab {
                    id: *id,
                    face,
                    live,
                })
            })
            .collect();
        let preferences = &self.workspace.preferences;
        let system_light = matches!(
            cx.window_appearance(),
            gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight
        );
        DetachedSnapshot {
            tabs,
            visible: window.visible,
            body,
            zoom: preferences.ui_scale.clamp(50, 200) as f32 / 100.,
            glass: window_glass(preferences, system_light),
        }
    }

    /// The view of detached tab `id`, readied as its pane would.
    fn detached_body(&mut self, id: i64, cx: &mut Context<Self>) -> Option<DetachedBody> {
        if self.workspace.terminal_panes.contains_key(&id) {
            return Some(DetachedBody::Terminal(self.terminal_pane_view(id, cx)?));
        }
        if self.workspace.browser_panes.contains_key(&id) {
            let page = self.browser_page(id, cx)?;
            page.update(cx, |page, cx| {
                if std::mem::take(&mut page.nav_in_sidebar) {
                    cx.notify();
                }
            });
            return Some(DetachedBody::Browser(page));
        }
        if self.workspace.review_owners.contains_key(&id) {
            let review = self.review_for(id, cx)?;
            review.update(cx, |review, cx| {
                review.set_visible(true, cx);
                review.set_deferred(false, cx);
            });
            return Some(DetachedBody::Review(review));
        }
        if let Some(TitleTab::App(view)) = self.workspace.view_panes.get(&id) {
            let body = match view {
                AppView::Database => self.database.clone().map(DetachedBody::Database),
                AppView::Api => self.api.clone().map(DetachedBody::Api),
                _ => return None,
            };
            if body.is_none() {
                // First shown after a restart. Its events go to the main
                // window, so it is made there.
                self.in_main_window(cx, move |shell, window, cx| {
                    shell.ready_detached_view(id, window, cx);
                    shell.schedule_detached_sync(cx);
                });
            }
            return body;
        }
        let chat = self.ensure_session(id, cx)?;
        // A project's background picture stays the main window's.
        let mut appearance = self.appearance(&chat.read(cx).summary.cwd.clone());
        appearance.background = None;
        let classic = self.workspace.boxy_layout();
        chat.update(cx, |chat, cx| {
            chat.set_beside_pane(false, cx);
            chat.set_project_appearance(appearance, cx);
            chat.set_classic_layout(classic, cx);
        });
        Some(DetachedBody::Chat(chat))
    }

    /// Hears of changes to the detached tabs' views: they notify nobody the
    /// shell's own observers cover once the main window stops drawing them.
    fn watch_detached(&mut self, cx: &mut Context<Self>) {
        let ids: HashSet<i64> = (self.workspace.windows.iter())
            .flat_map(|window| window.tabs.iter().copied())
            .collect();
        self.detached.watches.retain(|id, _| ids.contains(id));
        for id in ids {
            let (view, watch) = if let Some(view) = self.terminal_pane_views.get(&id) {
                (view.entity_id(), watch(view, cx))
            } else if let Some((page, _)) = self.browser_pages.get(&id) {
                (page.entity_id(), watch(page, cx))
            } else if let Some(review) = self.reviews.get(&id) {
                (review.entity_id(), watch(review, cx))
            } else if let Some(chat) = self.sessions.get(&id) {
                (chat.entity_id(), watch(chat, cx))
            } else {
                continue;
            };
            if (self.detached.watches.get(&id)).is_none_or(|(old, _)| *old != view) {
                self.detached.watches.insert(id, (view, watch));
            }
        }
    }

    /// The tabs detached windows show, one per window.
    pub(super) fn detached_visible(&self) -> impl Iterator<Item = i64> + '_ {
        self.workspace.windows.iter().map(|window| window.visible)
    }

    /// Shows `id` in its detached window and brings the window forward.
    /// False when it is in none.
    pub(super) fn reveal_detached(&mut self, id: i64, cx: &mut Context<Self>) -> bool {
        let Some(window) = self.workspace.window_of(id) else {
            return false;
        };
        self.workspace.show_detached_tab(id);
        self.detached.front = Some(window);
        self.refresh_session_mark(id, cx);
        self.persist(cx);
        cx.notify();
        true
    }

    /// "Move to New Window", from the main window: `id` in a new window at
    /// `at` on the screen, else over the main one.
    pub(super) fn move_to_new_window(
        &mut self,
        id: i64,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace.can_detach(id) {
            return;
        }
        let corner = at.unwrap_or_else(|| Frame::of(window).to_screen(point(px(80.), px(80.))));
        self.leave_main(id, window, cx, |shell, cx| {
            shell.detach_to_new_window(id, Some(corner), cx)
        });
    }

    /// For profiling without clicking: with `SOCODE_PERF_DETACH=1`, the tab
    /// shown a moment after launch moves to a window of its own.
    /// scripts/perf/frame-run.sh passes it on.
    pub(super) fn perf_detach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::env::var("SOCODE_PERF_DETACH").as_deref() != Ok("1") {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let wait = std::time::Duration::from_millis(1500);
            cx.background_executor().timer(wait).await;
            let _ = this.update_in(cx, |shell, window, cx| {
                if let Some(id) = shell.workspace.active {
                    shell.move_to_new_window(id, None, window, cx);
                }
            });
        })
        .detach();
    }

    /// Runs `leave`, which takes `id` out of the main window, and lets the
    /// tab that takes its place come on screen.
    fn leave_main(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
        leave: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        self.keep_preview(id, cx);
        self.close_menu(cx);
        self.release_panel(id, cx);
        let active = self.workspace.active;
        let scope = self.tab_scope();
        leave(self, cx);
        self.ready_detached_view(id, window, cx);
        self.navigation_revision += 1;
        // The new window draws the view already: it cannot slide out here.
        self.pane_motion = None;
        self.review_focused = false;
        self.fit_sidebar(cx);
        if self.workspace.active != active {
            match self.workspace.active {
                Some(next) if self.pane_scope(next, cx).as_ref() == Some(&scope) => {
                    self.open(next, window, cx)
                }
                // It was the project's last tab here: the project stays.
                _ => {
                    self.workspace.active = None;
                    self.ensure_project_session(window, cx);
                }
            }
        }
        self.persist(cx);
        cx.notify();
    }

    /// `id`, from wherever it is, alone in a new window with its corner near
    /// `at` on the screen.
    pub(super) fn detach_to_new_window(
        &mut self,
        id: i64,
        at: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let old = self.workspace.window_of(id);
        let [_, _, width, height] = (old.and_then(|old| self.workspace.detached(old)))
            .map_or(DetachedWindow::DEFAULT_BOUNDS, |window| window.bounds);
        let wanted = size(px(width), px(height));
        let bounds = screens::bounds_near(at.unwrap_or_default(), wanted, cx);
        let bounds = [
            bounds.origin.x.as_f32(),
            bounds.origin.y.as_f32(),
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
        ];
        if let Some(window) = self.workspace.detach_tab(id, bounds) {
            self.settle_detached(id, window, cx);
        }
    }

    /// Moves `id` into a detached window, before its tab at `index`.
    pub(super) fn move_to_detached(
        &mut self,
        id: i64,
        window: u64,
        index: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.move_to_window(id, window, index) {
            self.settle_detached(id, window, cx);
        }
    }

    fn settle_detached(&mut self, id: i64, window: u64, cx: &mut Context<Self>) {
        self.detached.front = Some(window);
        self.history
            .prune(&self.workspace.open_sessions(), self.workspace.active);
        self.refresh_session_mark(id, cx);
        self.persist(cx);
        cx.notify();
    }

    /// "Move Back to Main Window": `id` joins its project's tabs again and
    /// is shown there.
    pub(super) fn move_to_main_window(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace.remove_detached(id) {
            return;
        }
        self.close_menu(cx);
        if self.workspace.mode != crate::modes::AppMode::Dev {
            self.set_mode(crate::modes::AppMode::Dev, window, cx);
        }
        if self.view_of(id).is_some() {
            // Opening a chat shows its project; a view has only its scope.
            if let Some(project) = self.view_pane_project(id)
                && project != self.workspace.project
            {
                self.select_project(project, window, cx);
            }
            self.workspace.view_scopes.insert(id, self.tab_scope());
        }
        self.place_or_open(id, OpenIn::default(), cx);
        self.pane_motion = None;
        self.open(id, window, cx);
        self.fit_sidebar(cx);
        self.persist(cx);
        self.come_forward(window);
        cx.notify();
    }

    /// Brings the main window forward, with the keyboard in its active tab.
    fn come_forward(&self, window: &mut Window) {
        if (self.workspace.active).is_none_or(|id| !self.workspace.browser_panes.contains_key(&id))
        {
            keyboard_from_pages(window);
        }
        window.activate_window();
    }

    /// The tabs go back to their projects, behind `beside` when it has a tab,
    /// without a change on the main window's screen.
    pub(super) fn return_to_main(
        &mut self,
        tabs: Vec<i64>,
        beside: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        if tabs.is_empty() {
            return;
        }
        let active = self.workspace.active;
        let pages: Vec<i64> = (tabs.iter().copied())
            .filter(|id| self.browser_pages.contains_key(id))
            .collect();
        for id in tabs {
            self.workspace.remove_detached(id);
            let beside = (beside.filter(|id| self.workspace.tab_of(*id).is_some())).or_else(|| {
                (self.pane_scope(id, cx))
                    .and_then(|scope| self.scope_title_tab(&scope, cx))
                    .map(|tab| self.workspace.tab_focus(tab))
            });
            let placed = beside.is_some_and(|beside| {
                self.workspace
                    .add_to_group(id, beside, Some(usize::MAX), false)
            });
            if !placed {
                self.workspace.open(id);
            }
        }
        let came = self.workspace.active;
        self.workspace.active = active;
        // Their views leave with the window that goes; the main one draws
        // only the tab it shows.
        self.in_main_window(cx, move |shell, window, cx| {
            for id in pages {
                if let Some((page, _)) = shell.browser_pages.get(&id) {
                    page.update(cx, |page, cx| page.leave_window(window, cx));
                }
            }
        });
        // An empty workspace of the same project has room to show one.
        if active.is_none()
            && let Some(id) = came
            && self.pane_scope(id, cx).as_ref() == Some(&self.tab_scope())
        {
            self.in_main_window(cx, move |shell, window, cx| {
                if shell.workspace.active.is_none() && shell.workspace.tab_of(id).is_some() {
                    shell.open(id, window, cx);
                }
            });
        }
        self.persist(cx);
        cx.notify();
    }

    /// The detached tabs of the project at `path`.
    pub(super) fn detached_of_project(&self, path: &str) -> Vec<i64> {
        let sessions: HashSet<i64> = self.project_sessions(path).into_iter().collect();
        (self.workspace.windows.iter())
            .flat_map(|window| window.tabs.iter().copied())
            .filter(|id| {
                sessions.contains(&self.workspace.session_for_pane(*id))
                    || self.view_pane_project(*id).as_deref() == Some(path)
            })
            .collect()
    }

    /// The user closed detached window `window`: its tabs go back.
    pub(super) fn detached_window_closed(&mut self, window: u64, cx: &mut Context<Self>) {
        // It closes itself; the sync must not.
        self.detached.open.remove(&window);
        if self.detached.active == Some(window) {
            self.detached.active = None;
        }
        let tabs = (self.workspace.detached(window))
            .map(|window| window.tabs.clone())
            .unwrap_or_default();
        self.return_to_main(tabs, None, cx);
    }

    /// A detached tab's close button, middle click or ⌘W.
    pub(super) fn close_detached_tab(
        &mut self,
        id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.window_of(id).is_none() {
            return;
        }
        // A file asks about its unsaved edits in its own pane, which must
        // be on screen for that.
        if self.workspace.review_owners.contains_key(&id)
            && let Some(review) = self.review_for(id, cx)
        {
            if review.read(cx).unsaved_files(cx) {
                self.reveal_detached(id, cx);
            }
            review.update(cx, |review, cx| review.close_active(cx));
            return;
        }
        // Only the main window can ask what becomes of the session: without
        // a saved answer it stays in the sidebar.
        let archive = if self.workspace.preferences.close_session_tab == "archive" {
            self.sessions_left_in_sidebar(&[id], cx)
        } else {
            Vec::new()
        };
        self.close_pane_archiving(id, archive, window, cx);
    }

    /// Closes detached tab `id`, asking first about a running terminal.
    pub(super) fn close_detached_pane(
        &mut self,
        id: i64,
        archive: Vec<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm_close_terminal_panes(&[id], window, cx, move |shell, _, cx| {
            if shell.workspace.window_of(id).is_none() {
                return;
            }
            shell.remember_closed_tab(id, cx);
            shell.workspace.remove_detached(id);
            shell
                .history
                .prune(&shell.workspace.open_sessions(), shell.workspace.active);
            shell.archive_closed_sessions(&archive, cx);
            shell.persist(cx);
            cx.notify();
        });
    }

    fn save_detached_bounds(&mut self, window: u64, bounds: [f32; 4], cx: &mut Context<Self>) {
        let Some(saved) = (self.workspace.windows.iter_mut()).find(|saved| saved.id == window)
        else {
            return;
        };
        if saved.bounds != bounds {
            saved.bounds = bounds;
            self.save_state(cx);
        }
    }

    fn detached_activation(&mut self, window: u64, active: bool, cx: &mut Context<Self>) {
        if active {
            self.detached.active = Some(window);
            // Its tab is seen now.
            if let Some(id) = self.workspace.detached(window).map(|w| w.visible) {
                self.refresh_session_mark(id, cx);
            }
        } else if self.detached.active == Some(window) {
            self.detached.active = None;
        }
        cx.notify();
    }

    /// Whether the user is in one of the windows that show tabs.
    pub(super) fn in_tab_window(&self) -> bool {
        self.window_active || self.detached.active.is_some()
    }

    /// An action of detached tab `from` that the main window answers.
    fn forwarded_from(&mut self, from: i64, action: Box<dyn Action>, cx: &mut Context<Self>) {
        self.in_main_window(cx, move |shell, window, cx| {
            window.activate_window();
            // A file named in a chat is a file of the chat's checkout, which
            // the main window may not be showing.
            if let Some(open) = action
                .as_any()
                .downcast_ref::<crate::file_editor::OpenPath>()
            {
                shell.open_path_of(from, open.0.clone(), window, cx);
                return;
            }
            window.dispatch_action(action, cx);
        });
    }

    /// The tab `handle` shows, when it is one of the detached windows.
    pub(super) fn shown_in(&self, handle: AnyWindowHandle) -> Option<i64> {
        let (window, _) = (self.detached.open.iter())
            .find(|(_, host)| AnyWindowHandle::from(host.handle) == handle)?;
        Some(self.workspace.detached(*window)?.visible)
    }

    /// Something tab `id` asked for shows in the main window, on its next
    /// frame: a detached tab's project and that window come forward.
    pub(super) fn bring_main_for(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.workspace.window_of(id).is_some() {
            self.in_main_window(cx, move |shell, window, cx| {
                shell.show_project_of(id, window, cx);
                shell.come_forward(window);
            });
        }
    }

    /// The main window comes forward, on whatever it shows.
    pub(super) fn main_comes_forward(&mut self, cx: &mut Context<Self>) {
        self.in_main_window(cx, |shell, window, _| shell.come_forward(window));
    }

    /// Closes the detached terminals whose shells ended.
    pub(super) fn close_exited_detached(&mut self, cx: &mut Context<Self>) {
        let exited = |id: &i64| {
            (self.terminal_pane_views.get(id))
                .is_some_and(|view| self.exited_terminals.contains(&view.entity_id()))
        };
        if (self.workspace.windows.iter()).any(|window| window.tabs.iter().any(exited)) {
            self.in_main_window(cx, |shell, window, cx| {
                shell.close_exited_terminals(window, cx)
            });
        }
    }

    /// Switches the main window to the project of tab `id`.
    pub(super) fn show_project_of(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.workspace.session_for_pane(id);
        if !self.session_summaries.contains_key(&session) {
            return;
        }
        let project = self.session_metadata(session, cx).summary.cwd.clone();
        let key = socode_core::files::path_key;
        if key(&project) != key(&self.workspace.project) {
            self.select_project(project, window, cx);
        }
    }

    /// Opens the file `raw` names, as a link in tab `from` would.
    fn open_path_of(
        &mut self,
        from: i64,
        raw: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.workspace.session_for_pane(from);
        if self.session_summaries.contains_key(&session) {
            self.show_project_of(from, window, cx);
            let copy = self.session_working_copy(session, cx).to_owned();
            let (path, location) = crate::file_editor::file_location(&raw, &copy);
            let raw = match location {
                Some((line, column)) => format!("{path}:{line}:{column}"),
                None => path,
            };
            self.open_path(raw, window, cx);
            return;
        }
        self.open_path(raw, window, cx);
    }

    // ---- Drops ----

    /// What lies under `screen`, the frontmost window first. `source` is the
    /// window the drag came from, known not to be there.
    pub(super) fn window_drop_at(
        &self,
        screen: Point<Pixels>,
        source: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> WindowDrop {
        let stack = cx.window_stack().unwrap_or_else(|| {
            let front = cx.active_window();
            let rest = cx.windows().into_iter().filter(|w| Some(*w) != front);
            front.into_iter().chain(rest).collect()
        });
        for handle in stack {
            if handle == source || handle.downcast::<GhostView>().is_some() {
                continue;
            }
            let Ok(frame) = handle.update(cx, |_, window, _| Frame::of(window)) else {
                continue;
            };
            if !frame.contains(screen) {
                continue;
            }
            let position = frame.to_window(screen);
            if self.main_window == Some(handle) {
                return WindowDrop::Main(position);
            }
            let detached = (self.detached.open.iter())
                .find(|(_, host)| AnyWindowHandle::from(host.handle) == handle);
            return match detached {
                Some((window, host)) => {
                    let tabs = (self.workspace.detached(*window))
                        .map(|window| window.tabs.clone())
                        .unwrap_or_default();
                    WindowDrop::Detached {
                        window: *window,
                        index: (host.slots.index_at(position, &tabs)).unwrap_or(tabs.len()),
                    }
                }
                None => WindowDrop::Outside(screen),
            };
        }
        WindowDrop::Outside(screen)
    }

    /// A drag of the main window's let go at `position`, in its coordinates.
    /// True when another window or the desktop took the tab.
    pub(super) fn drop_out_of_main(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let inside = Bounds::new(Point::default(), window.viewport_size()).contains(&position);
        let strip = self.strips.drag.as_ref().map(|drag| drag.id);
        let pane = self.pane_drag.as_ref().map(|drag| drag.source);
        let source = match (strip, pane) {
            (Some(id), _) => DragSource::Pane(id),
            (None, Some(source)) => source,
            (None, None) => return false,
        };
        // Inside, the main window is under the pointer: its panes and strips
        // take the drop.
        if inside {
            return false;
        }
        self.strips.drag = None;
        self.strips.skip_click = true;
        self.cancel_pane_drag(cx);
        cx.notify();
        let DragSource::Pane(id) = source else {
            return true;
        };
        if !self.workspace.can_detach(id) {
            return true;
        }
        let screen = Frame::of(window).to_screen(position);
        match self.window_drop_at(screen, window.window_handle(), cx) {
            WindowDrop::Detached {
                window: target,
                index,
            } => self.leave_main(id, window, cx, |shell, cx| {
                shell.move_to_detached(id, target, Some(index), cx)
            }),
            WindowDrop::Outside(at) => {
                self.move_to_new_window(id, Some(under_pointer(at)), window, cx)
            }
            WindowDrop::Main(_) => {}
        }
        true
    }

    /// Follows a tab or pane drag past the main window's edge, where its
    /// own listeners hear nothing.
    pub(super) fn drag_out_watch(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.strips.drag.is_none() && self.pane_drag.is_none() {
            return None;
        }
        Some(pointer_watch(
            cx.weak_entity(),
            |shell, event, window, cx| {
                let area = Bounds::new(Point::default(), window.viewport_size());
                if !area.contains(&event.position) {
                    shell.move_strip_drag(event, cx);
                    shell.move_pane_drag(event, cx);
                }
            },
            |shell, event, window, cx| {
                shell.drop_out_of_main(event.position, window, cx);
            },
        ))
    }

    /// Detached tab `id`, dragged out of its window `source`, let go.
    fn drop_detached_tab(
        &mut self,
        id: i64,
        screen: Point<Pixels>,
        source: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.window_of(id).is_none() {
            return;
        }
        match self.window_drop_at(screen, source, cx) {
            WindowDrop::Detached { window, index } => {
                self.move_to_detached(id, window, Some(index), cx)
            }
            WindowDrop::Outside(at) => self.detach_to_new_window(id, Some(under_pointer(at)), cx),
            WindowDrop::Main(at) => self.in_main_window(cx, move |shell, window, cx| {
                shell.drop_on_main(id, at, window, cx)
            }),
        }
    }

    /// Detached tab `id` let go over the main window: into the strip or pane
    /// under it when that is the tab's own project, else to its project.
    fn drop_on_main(
        &mut self,
        id: i64,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let here = self.workspace.mode == crate::modes::AppMode::Dev
            && self.pane_scope(id, cx).as_ref() == Some(&self.tab_scope());
        let (over, group) = if here {
            self.pane_drop_target(at, DragSource::Pane(id), cx)
        } else {
            (None, None)
        };
        if let Some(super::GroupDrop::Chat(chat)) = group {
            // Named in the chat; the tab stays in its window.
            self.mention_in_chat(DragSource::Pane(id), chat, window, cx);
            self.come_forward(window);
            return;
        }
        match (over, group) {
            (_, Some(group)) if self.workspace.remove_detached(id) => {
                self.drop_into_group(DragSource::Pane(id), group, window, cx);
            }
            (Some((leaf, edge)), None) if self.workspace.remove_detached(id) => {
                self.workspace.place(id, leaf, edge);
                self.pane_motion = None;
                self.fit_sidebar(cx);
                self.open(id, window, cx);
            }
            _ => return self.move_to_main_window(id, window, cx),
        }
        // The group or pane may have gone in the meantime.
        if !self.workspace.is_open(id) {
            self.place_or_open(id, OpenIn::default(), cx);
            self.open(id, window, cx);
        }
        self.persist(cx);
        self.come_forward(window);
        cx.notify();
    }
}

/// The corner of a window whose tab is under a pointer at `at`.
fn under_pointer(at: Point<Pixels>) -> Point<Pixels> {
    at - point(px(DROP_OFFSET.0), px(DROP_OFFSET.1))
}

/// Takes the keyboard from a page that had it in `window`. GPUI tells a page
/// that the focus left it only while its window is active, and a tab often
/// arrives in one that is about to be: the page, hidden by then, would get
/// what the user types.
fn keyboard_from_pages(window: &Window) {
    #[cfg(target_os = "macos")]
    crate::traffic_lights::focus_content(window);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

fn watch<V: 'static>(view: &Entity<V>, cx: &mut Context<Shell>) -> Subscription {
    cx.observe(view, |shell, _, cx| shell.schedule_detached_sync(cx))
}

/// The strip is the window's title bar, with the system's buttons in it, as
/// in the main window: the system's own bar follows its light or dark look
/// rather than the app's. Elsewhere the window keeps the system's bar.
const OWN_TITLE_BAR: bool = cfg!(target_os = "macos");

/// Empty room after the tabs to move the window by.
const STRIP_DRAG_ROOM: f32 = 40.;

/// The strip's room for the window buttons, which keep their size while the
/// gaps around them follow the interface zoom (`traffic_lights::pin`).
fn lights_width(zoom: f32) -> f32 {
    3. * 14. / zoom + 2. * 6. + 12. + 6.
}

fn place_lights(window: &mut Window) {
    #[cfg(target_os = "macos")]
    {
        let zoom = window.content_zoom();
        window.set_traffic_light_position(crate::traffic_lights::position(zoom, STRIP_HEIGHT));
        crate::traffic_lights::pin(window, STRIP_HEIGHT);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

/// Opens, updates and closes detached windows until they match the
/// workspace. Runs outside every update: opening a window draws it.
fn sync_detached(shell: &Entity<Shell>, cx: &mut App) {
    let (wanted, gone, front) = shell.update(cx, |shell, cx| {
        shell.detached.sync_pending = false;
        let wanted: Vec<_> = (shell.workspace.windows.clone().into_iter())
            .map(|window| {
                let snapshot = shell.detached_snapshot(&window, cx);
                let host = shell.detached.open.get(&window.id).map(|host| host.handle);
                (window, snapshot, host)
            })
            .collect();
        shell.watch_detached(cx);
        let keep = |id: &u64| wanted.iter().any(|(window, _, _)| window.id == *id);
        let gone: Vec<_> = (shell.detached.open.keys().copied())
            .filter(|id| !keep(id))
            .collect();
        let gone: Vec<_> = (gone.iter())
            .filter_map(|id| Some(shell.detached.open.remove(id)?.handle))
            .collect();
        if (shell.detached.active).is_some_and(|id| !keep(&id)) {
            shell.detached.active = None;
        }
        (wanted, gone, shell.detached.front.take())
    });
    for (window, snapshot, host) in wanted {
        let focus = front == Some(window.id);
        let Some(host) = host else {
            open_detached(shell, &window, snapshot, focus, cx);
            continue;
        };
        let _ = host.update(cx, |root, window, cx| {
            root.apply(snapshot, window, cx);
            if focus {
                window.activate_window();
                root.focus_body(window, cx);
            }
        });
    }
    for handle in gone {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

fn open_detached(
    shell: &Entity<Shell>,
    window: &DetachedWindow,
    snapshot: DetachedSnapshot,
    focus: bool,
    cx: &mut App,
) {
    let (display_id, bounds) = screens::placed(window.bounds, cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        app_owns_titlebar_drag: OWN_TITLE_BAR,
        app_id: Some("dev.socode.desktop".into()),
        display_id,
        focus,
        show: true,
        titlebar: Some(TitlebarOptions {
            title: Some(snapshot.title()),
            appears_transparent: OWN_TITLE_BAR,
            traffic_light_position: None,
        }),
        window_background: window_backdrop(snapshot.glass),
        ..Default::default()
    };
    let (id, weak, slots) = (window.id, shell.downgrade(), StripSlots::default());
    let shared = slots.clone();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_content_zoom(snapshot.zoom, cx);
        place_lights(window);
        cx.new(|cx| DetachedRoot::new(weak, id, snapshot, shared, window, cx))
    });
    match opened {
        Ok(handle) => {
            shell.update(cx, |shell, _| {
                (shell.detached.open).insert(id, DetachedHost { handle, slots });
            });
            if focus {
                let _ = handle.update(cx, |root, window, cx| {
                    window.activate_window();
                    root.focus_body(window, cx);
                });
            }
        }
        Err(error) => {
            log::warn!("Cannot open a tab's window: {error}");
            shell.update(cx, |shell, cx| shell.detached_window_closed(id, cx));
        }
    }
}

#[cfg(test)]
impl Shell {
    /// Moves main window tab `id` into detached window `window`, last.
    pub(super) fn leave_main_for_test(
        &mut self,
        id: i64,
        target: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_main(id, window, cx, |shell, cx| {
            shell.move_to_detached(id, target, None, cx)
        });
    }
}
