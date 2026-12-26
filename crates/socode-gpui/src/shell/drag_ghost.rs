//! The faint page that follows the pointer while a tab is dragged off its
//! strip (docs/native/tab-groups.md, "Windows"): the tab's title over a
//! sketch of its content, and what letting go would do.
//!
//! Nothing a window draws shows past its edge, which is just where a tab
//! turns into a window, so on macOS the page is a small window of its own.
//! It is drawn when its words change and only moved in between. It sketches
//! the content because one view must never be drawn by two windows. GPUI
//! cannot move a window elsewhere: there the page is drawn in the window
//! the drag started in, and ends at its edge.
use super::detached_window::WindowDrop;
use super::group_strip::{TabFace, face_tile};
use super::*;
use gpui::{
    Animation, AnimationExt, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind,
    WindowOptions, point, size,
};
use std::time::Duration;

/// Whether the page is a window that follows the pointer anywhere.
pub(super) const GHOST_WINDOW: bool = cfg!(target_os = "macos");
const PAGE: (f32, f32) = (264., 172.);
/// Around the page: macOS rounds its window's corners more than the page's.
const MARGIN: f32 = 8.;
/// The page with its hint under it.
const SIZE: (f32, f32) = (PAGE.0 + 2. * MARGIN, PAGE.1 + 34. + 2. * MARGIN);
/// Beside the pointer, so that what is under the pointer stays in sight.
const OFFSET: (f32, f32) = (8., 6.);
const APPEAR: Duration = Duration::from_millis(160);
/// The page is this faint until letting go would move the tab.
const FAINT: f32 = 0.72;

/// What letting go of the tab would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GhostHint {
    /// It can still leave its window.
    DragOut,
    NewWindow,
    ThisWindow,
    MainWindow,
    /// Outside, with a tab that cannot leave the main window.
    Stays,
    None,
}

impl GhostHint {
    fn label(self) -> Option<&'static str> {
        Some(match self {
            Self::DragOut => "Drag out for a new window",
            Self::NewWindow => "Release to open in a new window",
            Self::ThisWindow => "Release to move to this window",
            Self::MainWindow => "Release to move to the main window",
            Self::Stays => "This tab stays in its window",
            Self::None => return None,
        })
    }
    fn moves(self) -> bool {
        matches!(self, Self::NewWindow | Self::ThisWindow | Self::MainWindow)
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct GhostPage {
    pub face: TabFace,
    pub hint: GhostHint,
    pub zoom: f32,
}

/// The page of one window's drags, and the window it is in.
#[derive(Default)]
pub(super) struct DragGhost {
    /// The page, and the pointer's place on the screen.
    want: Option<(GhostPage, Point<Pixels>)>,
    window: Option<WindowHandle<GhostView>>,
    pending: bool,
}

impl DragGhost {
    pub(super) fn is_shown(&self) -> bool {
        self.want.is_some() || self.window.is_some()
    }

    #[cfg(test)]
    pub(super) fn shown_for_test(&self) -> Option<(String, GhostHint, Point<Pixels>)> {
        let (page, at) = self.want.as_ref().filter(|_| self.window.is_some())?;
        Some((page.face.title.clone(), page.hint, *at))
    }

    /// Shows `want` with the pointer at its place, or takes the page away.
    pub(super) fn follow(
        ghost: &Entity<Self>,
        want: Option<(GhostPage, Point<Pixels>)>,
        cx: &mut App,
    ) {
        let wait = ghost.update(cx, |ghost, _| {
            ghost.want = want;
            std::mem::replace(&mut ghost.pending, true)
        });
        if wait {
            return;
        }
        let ghost = ghost.clone();
        // Opening a window draws it: outside every update.
        cx.defer(move |cx| Self::apply(&ghost, cx));
    }

    fn apply(ghost: &Entity<Self>, cx: &mut App) {
        let (want, window) = ghost.update(cx, |ghost, _| {
            ghost.pending = false;
            (ghost.want.clone(), ghost.window)
        });
        match (window, want) {
            (Some(window), Some((page, at))) => {
                let _ = window.update(cx, |view, window, cx| {
                    if view.page != page {
                        view.page = page;
                        cx.notify();
                    }
                    crate::screens::move_to(window, corner(at, view.page.zoom));
                });
            }
            (None, Some((page, at))) => {
                let opened = Self::open(ghost, page, at, cx);
                ghost.update(cx, |ghost, _| ghost.window = opened);
            }
            (Some(window), None) => {
                ghost.update(cx, |ghost, _| ghost.window = None);
                let _ = window.update(cx, |_, window, _| window.remove_window());
            }
            (None, None) => {}
        }
    }

    fn open(
        ghost: &Entity<Self>,
        page: GhostPage,
        at: Point<Pixels>,
        cx: &mut App,
    ) -> Option<WindowHandle<GhostView>> {
        let (corner, zoom) = (corner(at, page.zoom), page.zoom);
        let bounds = Bounds::new(corner, size(px(SIZE.0 * zoom), px(SIZE.1 * zoom)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: false,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let owner = ghost.clone();
        let opened = cx.open_window(options, move |window, cx| {
            window.set_content_zoom(zoom, cx);
            crate::screens::pass_through(window);
            crate::screens::move_to(window, corner);
            cx.new(|cx| GhostView {
                page,
                // The window the drag came from may close during it.
                _owner: cx
                    .observe_release_in(&owner, window, |_, _, window, _| window.remove_window()),
            })
        });
        opened
            .inspect_err(|error| log::warn!("Cannot show the dragged tab: {error}"))
            .ok()
    }
}

/// The page's corner with the pointer at `at`.
fn corner(at: Point<Pixels>, zoom: f32) -> Point<Pixels> {
    at + point(px(OFFSET.0 * zoom), px(OFFSET.1 * zoom))
}

pub(super) struct GhostView {
    page: GhostPage,
    _owner: Subscription,
}

impl Render for GhostView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .font_family(crate::fonts::UI)
            .text_color(content(1.))
            .child(ghost_page(&self.page))
    }
}

/// The page drawn in a window, beside the pointer at `position` in it.
pub(super) fn ghost_in_window(page: &GhostPage, position: Point<Pixels>) -> AnyElement {
    div()
        .absolute()
        .left(position.x + px(OFFSET.0))
        .top(position.y + px(OFFSET.1))
        .child(crate::browser::cover_element())
        .child(ghost_page(page))
        .into_any_element()
}

fn ghost_page(page: &GhostPage) -> AnyElement {
    let (tile, mark) = face_tile(&page.face.mark, None);
    let moves = page.hint.moves();
    let sheet = div()
        .debug_selector(|| "drag-ghost-page".into())
        .w_full()
        .h(px(PAGE.1))
        .rounded(px(10.))
        .border_1()
        .border_color(if moves { accent_color() } else { content(0.18) })
        // The pane's own fill is glass, which has nothing behind it here.
        .bg(crate::theme::floating_fill())
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(34.))
                .flex_none()
                .px(px(6.))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(content(0.08))
                .child(
                    div()
                        .max_w(px(200.))
                        .h(px(26.))
                        .px(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(TAB_TILE_GAP))
                        .rounded_md()
                        .bg(content(0.1))
                        .text_size(px(TITLE_TAB_TEXT_SIZE))
                        .child(crate::tab_tile::mark_tile(&TAB_TILE, tile, mark))
                        .child(
                            div()
                                .min_w_0()
                                .pr_1()
                                .truncate()
                                .child(page.face.title.clone()),
                        ),
                ),
        )
        .child(sketch(&page.face.mark));
    let body = div()
        .w(px(SIZE.0))
        .h(px(SIZE.1))
        .p(px(MARGIN))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .child(sheet)
        .children(page.hint.label().map(|label| {
            div()
                .debug_selector(|| "drag-ghost-hint".into())
                .h(px(24.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded_full()
                .border_1()
                .border_color(content(0.14))
                .bg(crate::theme::floating_fill())
                .text_size(px(11.5))
                .whitespace_nowrap()
                .child(label)
        }));
    let faint = if moves { 0.92 } else { FAINT };
    // Its own animation for each look: it comes in small and faint, and
    // lifts a little once letting go would move the tab.
    let from = if moves { FAINT } else { 0. };
    body.relative()
        .with_animation(
            ("drag-ghost", usize::from(moves)),
            Animation::new(APPEAR).with_easing(gpui::ease_out_quint()),
            move |body, t| {
                body.opacity(from + (faint - from) * t)
                    .top(px(8. * (1. - t)))
            },
        )
        .into_any_element()
}

/// A few bars and blocks that look like the tab's kind of content.
fn sketch(mark: &PaneMark) -> AnyElement {
    let bar = |width: f32, alpha: f32| {
        div()
            .h(px(6.))
            .w(gpui::relative(width))
            .rounded_full()
            .bg(content(alpha))
    };
    let column = || {
        div()
            .flex_1()
            .min_h_0()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(9.))
    };
    let lines = |widths: &'static [f32], alpha: f32| widths.iter().map(move |w| bar(*w, alpha));
    match mark {
        PaneMark::Session(..) | PaneMark::Mono(..) => column()
            .child(
                div()
                    .self_end()
                    .w(gpui::relative(0.5))
                    .h(px(18.))
                    .rounded_md()
                    .bg(content(0.12)),
            )
            .children(lines(&[0.85, 0.7, 0.45], 0.14))
            .child(div().flex_1())
            .child(
                div()
                    .h(px(24.))
                    .rounded_md()
                    .border_1()
                    .border_color(content(0.16)),
            ),
        PaneMark::Browser => column()
            .child(div().h(px(14.)).rounded_full().bg(content(0.12)))
            .child(div().h(px(40.)).rounded_md().bg(content(0.1)))
            .children(lines(&[0.9, 0.75, 0.5], 0.14)),
        PaneMark::View(_) => column()
            .flex_row()
            .child(
                div()
                    .w(gpui::relative(0.28))
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .children(lines(&[0.9, 0.7, 0.8, 0.6], 0.14)),
            )
            .child(div().w(px(1.)).h_full().bg(content(0.1)))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .children((0..6).map(|row| {
                        let alpha = if row == 0 { 0.18 } else { 0.08 };
                        div().h(px(12.)).rounded_sm().bg(content(alpha))
                    })),
            ),
        PaneMark::Terminal | PaneMark::File(_) => {
            column().children(lines(&[0.45, 0.7, 0.6, 0.85, 0.35, 0.55, 0.25], 0.15))
        }
    }
    .into_any_element()
}

impl Shell {
    /// Keeps the page of a tab dragged in the main window by the pointer.
    pub(super) fn schedule_drag_ghost(&mut self, cx: &mut Context<Self>) {
        let dragged = (self.pane_drag.as_ref())
            .is_some_and(|drag| drag.active && matches!(drag.source, DragSource::Pane(_)));
        if !GHOST_WINDOW || !(dragged || self.drag_ghost.read(cx).is_shown()) {
            return;
        }
        let (shell, main) = (cx.entity(), self.main_window);
        // The main window may be what is being updated.
        cx.defer(move |cx| {
            let frame = main.and_then(|main| {
                main.update(cx, |_, window, _| {
                    let inside = Bounds::new(Point::default(), window.viewport_size());
                    (crate::screens::Frame::of(window), inside, main)
                })
                .ok()
            });
            let (ghost, want) = shell.update(cx, |shell, cx| {
                let want = frame.and_then(|(frame, inside, main)| {
                    let drag = shell.pane_drag.as_ref().filter(|drag| drag.active)?;
                    let (source, position) = (drag.source, drag.position);
                    let screen = frame.to_screen(position);
                    let page = shell.ghost_of(
                        source,
                        (!inside.contains(&position)).then_some((screen, main)),
                        cx,
                    )?;
                    Some((page, screen))
                });
                (shell.drag_ghost.clone(), want)
            });
            DragGhost::follow(&ghost, want, cx);
        });
    }

    /// The page of a dragged tab. `outside` is the pointer's place on the
    /// screen and the window the drag came from, once it has left it.
    pub(super) fn ghost_of(
        &self,
        source: DragSource,
        outside: Option<(Point<Pixels>, gpui::AnyWindowHandle)>,
        cx: &mut Context<Self>,
    ) -> Option<GhostPage> {
        let DragSource::Pane(id) = source else {
            return None;
        };
        let hint = match (self.workspace.can_detach(id), outside) {
            (true, None) => GhostHint::DragOut,
            (false, None) => GhostHint::None,
            (false, Some(_)) => GhostHint::Stays,
            (true, Some((screen, from))) => match self.window_drop_at(screen, from, cx) {
                WindowDrop::Outside(_) => GhostHint::NewWindow,
                WindowDrop::Detached { .. } => GhostHint::ThisWindow,
                WindowDrop::Main(_) => GhostHint::MainWindow,
            },
        };
        Some(GhostPage {
            face: self.tab_face(id, cx)?,
            hint,
            zoom: self.workspace.preferences.ui_scale.clamp(50, 200) as f32 / 100.,
        })
    }
}
