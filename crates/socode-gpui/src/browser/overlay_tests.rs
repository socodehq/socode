//! Overlays GPUI paints on its own (deferred draws, tooltips) cover a page
//! without calling `cover`.
use super::*;
use gpui::{
    Modifiers, TestAppContext, VisualTestContext, anchored, deferred, div, point, px, size,
};

/// A page's place, an overlay above part of it, and a button with a tooltip.
struct Scene {
    overlay: bool,
    /// A notification: in a [`float_layer`], or in a deferred draw that is
    /// none.
    card: Option<bool>,
}

struct Tip;

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(80.)).h(px(24.)).bg(gpui::black()).child("tip")
    }
}

impl Render for Scene {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(
                div()
                    .id("button")
                    .absolute()
                    .left(px(300.))
                    .top(px(300.))
                    .w(px(40.))
                    .h(px(20.))
                    .tooltip(|_, cx| cx.new(|_| Tip).into()),
            )
            .when(self.overlay, |d| {
                d.child(deferred(
                    anchored()
                        .position(point(px(40.), px(30.)))
                        .child(div().w(px(120.)).h(px(60.)).bg(gpui::white())),
                ))
            })
            .when_some(self.card, |d, floats| {
                d.child(deferred(
                    div()
                        .absolute()
                        .left(px(200.))
                        .top(px(100.))
                        .when(floats, |d| d.child(float_layer()))
                        .child(
                            div()
                                .relative()
                                .w(px(100.))
                                .h(px(50.))
                                .border_1()
                                .border_color(gpui::black())
                                .overflow_hidden()
                                .rounded(px(12.))
                                .shadow_lg()
                                .child(crate::notifications::surface::backdrop(12.)),
                        ),
                ))
            })
            // Painting nothing, it covers nothing.
            .child(deferred(div().size_0()))
            .child(sweep())
    }
}

fn close(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    let near = |x: Pixels, y: Pixels| (x - y).abs() < px(1.);
    near(a.origin.x, b.origin.x)
        && near(a.origin.y, b.origin.y)
        && near(a.size.width, b.size.width)
        && near(a.size.height, b.size.height)
}

#[gpui::test]
fn a_deferred_overlay_over_a_page_covers_it(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| Scene {
        overlay: true,
        card: None,
    });
    cx.run_until_parked();
    let swept = take_swept();
    let menu = Bounds::new(point(px(40.), px(30.)), size(px(120.), px(60.)));
    assert_eq!(swept.len(), 1, "{swept:?}");
    assert!(close(swept[0], menu), "{swept:?}");
    let page = Bounds::new(point(px(100.), px(50.)), size(px(400.), px(300.)));
    assert_eq!(shown(true, page, &swept, false), Placement::Covered);
    let beside = Bounds::new(point(px(200.), px(0.)), size(px(80.), px(80.)));
    assert_eq!(shown(true, beside, &swept, false), Placement::Shown);

    view.update(cx, |scene, cx| {
        scene.overlay = false;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(take_swept(), []);
}

#[gpui::test]
fn a_tooltip_over_a_page_covers_it(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| Scene {
        overlay: false,
        card: None,
    });
    cx.run_until_parked();
    let cx: &mut VisualTestContext = cx;
    let mouse = point(px(310.), px(310.));
    cx.simulate_mouse_move(mouse, None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    let swept = take_swept();
    assert_eq!(swept.len(), 1, "{swept:?}");
    let tip = swept[0];
    assert_eq!(tip.size, size(px(80.), px(24.)));
    assert!(tip.origin.x > mouse.x && tip.origin.y > mouse.y, "{tip:?}");
    let page = Bounds::new(point(px(300.), px(320.)), size(px(200.), px(200.)));
    assert_eq!(shown(true, page, &swept, false), Placement::Covered);
}

#[gpui::test]
fn a_notification_floats_over_a_page_and_a_menu_still_covers_it(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| Scene {
        overlay: false,
        card: Some(true),
    });
    cx.run_until_parked();
    // The card with its border, and nothing of its shadow.
    let card = Bounds::new(point(px(200.), px(100.)), size(px(100.), px(50.)));
    assert_eq!(take_swept(), []);
    let floated = take_floated();
    assert_eq!(floated.len(), 1, "{floated:?}");
    assert!(close(floated[0], card), "{floated:?}");

    view.update(cx, |scene, cx| {
        scene.overlay = true;
        cx.notify();
    });
    cx.run_until_parked();
    let menu = Bounds::new(point(px(40.), px(30.)), size(px(120.), px(60.)));
    let swept = take_swept();
    assert_eq!(swept.len(), 1, "{swept:?}");
    assert!(close(swept[0], menu), "{swept:?}");
    assert_eq!(take_floated().len(), 1);

    view.update(cx, |scene, cx| {
        (scene.overlay, scene.card) = (false, None);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!((take_swept(), take_floated()), (vec![], vec![]));
}

#[gpui::test]
fn a_card_outside_the_float_layer_covers_a_page(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| Scene {
        overlay: false,
        card: Some(false),
    });
    cx.run_until_parked();
    assert!(!take_swept().is_empty());
    assert!(take_floated().is_empty());
}

#[test]
fn a_hole_has_the_cards_shape_in_the_pages_points() {
    let page = Bounds::new(point(px(100.), px(40.)), size(px(400.), px(300.)));
    let float = |x: f32, y: f32, w: f32, h: f32| Float {
        bounds: Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
        radius: px(12.),
    };
    let floats = [
        // Half outside the page, beside it, and lower than its corners.
        float(300., 240., 360., 80.),
        float(520., 0., 100., 30.),
        float(100., 40., 200., 16.),
    ];
    let holes = holes(page, &floats, 0.5);
    let hole = |x, y, width, height, radius| Hole {
        x,
        y,
        width,
        height,
        radius,
    };
    assert_eq!(
        holes,
        [hole(100., 100., 180., 40., 6.), hole(0., 0., 100., 8., 4.)]
    );
    assert!(holes[0].contains(100., 100.) && holes[0].contains(279., 139.));
    assert!(!holes[0].contains(99., 120.) && !holes[0].contains(150., 140.));
}

struct NoView;
impl NativeView for NoView {
    fn set_frame(&self, _: socode_cef::Frame) {}
    fn set_visible(&self, _: bool) {}
    fn capture(&self, _: Box<dyn FnOnce(Result<Vec<u8>, String>)>) {}
}

#[gpui::test]
fn a_page_with_no_picture_waits_only_a_moment_for_one(cx: &mut TestAppContext) {
    let host = Host::<NoView>::with_shared(Rc::default());
    host.shown.set(Placement::Covered);
    cx.update(|cx| host.linger(cx));
    cx.run_until_parked();
    assert!(host.lingers.get());
    cx.executor().advance_clock(PICTURE_HOLD);
    cx.run_until_parked();
    assert!(!host.lingers.get());
}

struct Edited {
    focus: FocusHandle,
    ran: Rc<RefCell<Vec<socode_cef::EditCommand>>>,
}

impl Render for Edited {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ran = self.ran.clone();
        edit_commands(
            div().size_full().track_focus(&self.focus),
            Rc::new(move |command| ran.borrow_mut().push(command)),
        )
    }
}

/// Chromium hands the editing keys a page leaves alone to the app's menu: a
/// plugin's page gets them back while it has focus.
#[gpui::test]
fn an_embedded_page_gets_the_edit_menu(cx: &mut TestAppContext) {
    use socode_cef::EditCommand as E;
    let ran = Rc::<RefCell<Vec<E>>>::default();
    let (page, cx) = cx.add_window_view(|_, cx| Edited {
        focus: cx.focus_handle(),
        ran: ran.clone(),
    });
    cx.dispatch_action(input::SelectAll);
    assert!(ran.borrow().is_empty(), "another field has the keyboard");
    page.update_in(cx, |page, window, cx| window.focus(&page.focus, cx));
    cx.run_until_parked();
    cx.dispatch_action(input::SelectAll);
    cx.dispatch_action(input::Copy);
    cx.dispatch_action(input::Cut);
    cx.dispatch_action(input::Paste);
    cx.dispatch_action(input::Undo);
    cx.dispatch_action(input::Redo);
    assert_eq!(
        *ran.borrow(),
        [E::SelectAll, E::Copy, E::Cut, E::Paste, E::Undo, E::Redo]
    );
}
