//! The feature tour: a release's few steps in a modal before its What's New
//! tab (`socode_core::whats_new::Tour`). Each step has a title, a line of
//! text and an animated stage that `whats-new/<version>.tour.js` draws with
//! the `socode_visual` SDK: the script gets the seconds since the step
//! opened and the step's index, and returns an 800×450 canvas. Its images
//! are painted as elements between the canvas layers, so they can fade.
//! A step plays, holds its last frame and plays again; with reduced motion
//! it shows the last frame only. Skip, Esc, the close button and the last
//! step's button all finish the tour, which opens the What's New tab. A step
//! may have buttons of its own, which finish the tour and open their target.
use crate::modal;
use crate::theme::*;
use crate::visuals;
use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    Render, Window, canvas, div, img, prelude::*, px,
};
use socode_core::visual::{Node, Shape, VisualRuntime};
use socode_core::whats_new::{TOUR_STAGE, TourLink, TourStep, TourTarget};
use std::{collections::HashMap, path::PathBuf, time::Instant};

/// Seconds a step holds its last frame before it plays again.
const HOLD: f32 = 2.2;
/// The stage's widest, in points: one canvas unit per point.
const MAX_STAGE_WIDTH: f32 = 800.;
/// Room the card needs around the stage: padding, header, text and buttons.
const CHROME_WIDTH: f32 = 48.;
const CHROME_HEIGHT: f32 = 230.;
/// More of it on a step with buttons.
const LINKS_HEIGHT: f32 = 106.;

pub(crate) enum FeatureTourEvent {
    Finish,
    Open(TourTarget),
}

pub(crate) struct FeatureTourView {
    /// "SOCode 0.1.14".
    title: String,
    steps: Vec<TourStep>,
    /// Dropped after a script error; the steps then show their text only.
    runtime: Option<VisualRuntime>,
    images: HashMap<String, PathBuf>,
    step: usize,
    opened: Instant,
    /// A moment the stage stays at, for pictures of the tour (the
    /// development hook's `tour-at`).
    frozen: Option<f32>,
    focus: FocusHandle,
}

impl EventEmitter<FeatureTourEvent> for FeatureTourView {}

impl Focusable for FeatureTourView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FeatureTourView {
    /// `steps` is never empty (`whats_new::Tour` has one to six).
    pub(crate) fn new(
        title: String,
        steps: Vec<TourStep>,
        runtime: VisualRuntime,
        images: HashMap<String, PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        assert!(!steps.is_empty(), "a tour has steps");
        Self {
            title,
            steps,
            runtime: Some(runtime),
            images,
            step: 0,
            opened: Instant::now(),
            frozen: None,
            focus: cx.focus_handle(),
        }
    }

    #[cfg(test)]
    pub(crate) fn step(&self) -> usize {
        self.step
    }

    fn go(&mut self, step: usize, cx: &mut Context<Self>) {
        self.step = step.min(self.steps.len() - 1);
        self.opened = Instant::now();
        self.frozen = None;
        cx.notify();
    }

    /// Shows `step` stopped at `time` seconds, for pictures of the tour.
    pub(crate) fn hold(&mut self, step: usize, time: f32, cx: &mut Context<Self>) {
        self.go(step, cx);
        self.frozen = Some(time);
    }

    pub(crate) fn next(&mut self, cx: &mut Context<Self>) {
        if self.step + 1 >= self.steps.len() {
            self.finish(cx);
        } else {
            self.go(self.step + 1, cx);
        }
    }

    pub(crate) fn back(&mut self, cx: &mut Context<Self>) {
        if self.step > 0 {
            self.go(self.step - 1, cx);
        }
    }

    pub(crate) fn finish(&mut self, cx: &mut Context<Self>) {
        cx.emit(FeatureTourEvent::Finish);
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "right" | "enter" => self.next(cx),
            "left" => self.back(cx),
            "escape" => self.finish(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn moment(&self, reduce_motion: bool) -> f32 {
        let duration = self.steps[self.step].duration_ms as f32 / 1000.;
        if let Some(time) = self.frozen {
            return time.min(duration);
        }
        step_time(self.opened.elapsed().as_secs_f32(), duration, reduce_motion)
    }

    /// The step's shapes at `time`; none once the script has failed.
    fn frame(&mut self, time: f32) -> Vec<Shape> {
        let Some(runtime) = self.runtime.as_mut() else {
            return Vec::new();
        };
        match runtime.render_frame(time as f64, self.step) {
            Ok(Node::Canvas { shapes, .. }) => shapes,
            Ok(_) => Vec::new(),
            Err(error) => {
                eprintln!("The feature tour's script stopped: {error}");
                self.runtime = None;
                Vec::new()
            }
        }
    }
}

/// A step's time in seconds `elapsed` after it opened: the animation, its
/// last frame held for [`HOLD`], then the animation again. Reduced motion
/// stays on the last frame.
fn step_time(elapsed: f32, duration: f32, reduce_motion: bool) -> f32 {
    if reduce_motion {
        return duration;
    }
    (elapsed % (duration + HOLD)).min(duration)
}

/// The stage: canvas layers for the shapes, with each image an element
/// between them so it keeps its place in the drawing order.
fn stage(
    shapes: Vec<Shape>,
    images: &HashMap<String, PathBuf>,
    scale: f32,
) -> gpui::Stateful<gpui::Div> {
    let mut layers: Vec<AnyElement> = Vec::new();
    let mut pending: Vec<Shape> = Vec::new();
    let flush = |pending: &mut Vec<Shape>, layers: &mut Vec<AnyElement>| {
        if pending.is_empty() {
            return;
        }
        let shapes = std::mem::take(pending);
        layers.push(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    visuals::paint_shapes(&shapes, bounds.origin, scale, window, cx)
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        );
    };
    for shape in shapes {
        let Shape::Image {
            name,
            x,
            y,
            width,
            height,
            opacity,
            radius,
            frame,
        } = &shape
        else {
            pending.push(shape);
            continue;
        };
        flush(&mut pending, &mut layers);
        let Some(path) = images.get(name) else {
            continue;
        };
        let radius = px(radius * scale);
        layers.push(
            div()
                .absolute()
                .left(px(x * scale))
                .top(px(y * scale))
                .w(px(width * scale))
                .h(px(height * scale))
                .rounded(radius)
                .opacity(opacity.clamp(0., 1.))
                .when(*frame, |d| {
                    d.border_1().border_color(content(0.1)).shadow(vec![
                        gpui::BoxShadow::new(px(0.), px(10. * scale), black(0.4))
                            .blur_radius(px(28. * scale)),
                    ])
                })
                .child(img(path.clone()).size_full().rounded(radius))
                .into_any_element(),
        );
    }
    flush(&mut pending, &mut layers);
    div()
        .id("feature-tour-stage")
        .debug_selector(|| "feature-tour-stage".into())
        .relative()
        .w(px(TOUR_STAGE.0 * scale))
        .h(px(TOUR_STAGE.1 * scale))
        .flex_shrink_0()
        .rounded(px(12.))
        .overflow_hidden()
        .border_1()
        .border_color(content(0.07))
        .bg(content(0.03))
        .children(layers)
}

/// A step's buttons: the first large and filled, the others in a row below.
fn links(open: &[TourLink], cx: &Context<FeatureTourView>) -> gpui::Div {
    let mut buttons = open.iter().enumerate().map(|(ix, link)| {
        let target = link.target.clone();
        let button = if ix == 0 {
            modal::primary_button(("feature-tour-open", ix), link.label.clone())
                .w_full()
                .h(px(44.))
                .rounded(px(12.))
                .text_size(px(15.))
        } else {
            modal::ghost_button(("feature-tour-open", ix), link.label.clone())
                .flex_1()
                .h(px(36.))
                .border_1()
                .border_color(content(0.1))
        };
        button
            .debug_selector(move || format!("feature-tour-open-{ix}"))
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(FeatureTourEvent::Open(target.clone()));
            }))
    });
    div()
        .mt(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .children(buttons.next())
        .child(div().flex().gap(px(10.)).children(buttons))
}

impl Render for FeatureTourView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reduce_motion = cx.reduce_motion();
        let time = self.moment(reduce_motion);
        let shapes = self.frame(time);
        if !reduce_motion && self.runtime.is_some() {
            window.request_animation_frame();
        }
        // The stage is as wide as the window allows, at most a point per unit.
        let viewport = window.viewport_size();
        let has_links = !self.steps[self.step].open.is_empty();
        let chrome = CHROME_HEIGHT + if has_links { LINKS_HEIGHT } else { 0. };
        let by_width = (viewport.width.as_f32() - CHROME_WIDTH - 48.) / TOUR_STAGE.0;
        let by_height = (viewport.height.as_f32() - chrome - 48.) / TOUR_STAGE.1;
        let scale = by_width
            .min(by_height)
            .min(MAX_STAGE_WIDTH / TOUR_STAGE.0)
            .max(0.4);
        let count = self.steps.len();
        let step = &self.steps[self.step];
        let last = self.step + 1 == count;
        let next = if last { "See what's new" } else { "Next" };
        let dots = (0..count).map(|ix| {
            let on = ix == self.step;
            div()
                .id(("feature-tour-dot", ix))
                .h(px(6.))
                .w(px(if on { 18. } else { 6. }))
                .rounded_full()
                .bg(if on { accent_color() } else { content(0.18) })
                .cursor_pointer()
                .tooltip(tip(format!("Step {}: {}", ix + 1, self.steps[ix].title)))
                .on_click(cx.listener(move |this, _, _, cx| this.go(ix, cx)))
        });
        let card = modal::card()
            .w(px(TOUR_STAGE.0 * scale + CHROME_WIDTH))
            .child(
                div()
                    .relative()
                    .px(px(24.))
                    .pt(px(14.))
                    .pb(px(20.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(32.))
                            .mb(px(10.))
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .debug_selector(|| "feature-tour-kicker".into())
                                    .text_size(px(12.))
                                    .text_color(content(0.5))
                                    .child(format!(
                                        "What's new in {} · {} of {count}",
                                        self.title,
                                        self.step + 1
                                    )),
                            )
                            .child(div().flex_1())
                            .child(
                                icon_button("feature-tour-close", "Close the tour", "close")
                                    .on_click(cx.listener(|this, _, _, cx| this.finish(cx))),
                            ),
                    )
                    .child(stage(shapes, &self.images, scale))
                    .child(
                        div()
                            .debug_selector(|| "feature-tour-title".into())
                            .mt(px(18.))
                            .text_size(px(19.))
                            .line_height(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(content(1.))
                            .child(step.title.clone()),
                    )
                    .child(
                        div()
                            .mt(px(6.))
                            .min_h(px(40.))
                            .text_size(px(13.5))
                            .line_height(px(20.))
                            .text_color(content(0.6))
                            .child(step.text.clone()),
                    )
                    .when(has_links, |d| d.child(links(&step.open, cx)))
                    .child(
                        div()
                            .mt(px(18.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex().items_center().gap(px(6.)).children(dots))
                            .child(div().flex_1())
                            .child(
                                modal::ghost_button("feature-tour-skip", "Skip")
                                    .debug_selector(|| "feature-tour-skip".into())
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.finish(cx))),
                            )
                            .child(
                                modal::disabled(
                                    modal::ghost_button("feature-tour-back", "Back"),
                                    self.step == 0,
                                )
                                .debug_selector(|| "feature-tour-back".into())
                                .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                            )
                            .child(
                                // One filled button at a time.
                                if has_links {
                                    modal::ghost_button("feature-tour-next", next)
                                } else {
                                    modal::primary_button("feature-tour-next", next)
                                }
                                .debug_selector(|| "feature-tour-next".into())
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.next(cx))),
                            ),
                    ),
            );
        div()
            .size_full()
            .track_focus(&self.focus)
            .key_context("FeatureTour")
            .on_key_down(cx.listener(Self::key))
            .child(modal::overlay("feature-tour", card, |_, _| {}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    const SCRIPT: &str = "return (t, step) => visual.canvas([
        visual.rect(10, 10, 100 * Math.min(1, t), 20, {color: 'accent', radius: 6, opacity: .5}),
        visual.image('pic', 40, 40, 200, 100, {frame: true, radius: 10}),
        visual.label(400, 300, 'Step ' + step, {align: 'center', background: 'accent', color: 'surface'}),
    ], {width: 800, height: 450});";

    fn steps() -> Vec<TourStep> {
        ["One", "Two", "Three"]
            .into_iter()
            .map(|title| TourStep {
                title: title.into(),
                text: format!("{title}'s text"),
                duration_ms: 1500,
                open: Vec::new(),
            })
            .collect()
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let at = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_click(at, Default::default());
    }

    fn open(
        cx: &mut TestAppContext,
    ) -> (
        gpui::Entity<FeatureTourView>,
        &mut VisualTestContext,
        std::rc::Rc<std::cell::Cell<usize>>,
    ) {
        let finished = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = finished.clone();
        let (view, cx) = cx.add_window_view(|_, cx| {
            let runtime = VisualRuntime::new(SCRIPT).unwrap();
            FeatureTourView::new("SOCode 9.9.9".into(), steps(), runtime, HashMap::new(), cx)
        });
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, _: &FeatureTourEvent, _| {
                count.set(count.get() + 1)
            })
            .detach();
        });
        (view, cx, finished)
    }

    #[gpui::test]
    fn steps_go_forward_and_back_and_the_last_one_finishes(cx: &mut TestAppContext) {
        let (view, cx, finished) = open(cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("feature-tour-stage").is_some());
        click(cx, "feature-tour-next");
        assert_eq!(view.read_with(cx, |v, _| v.step()), 1);
        click(cx, "feature-tour-back");
        assert_eq!(view.read_with(cx, |v, _| v.step()), 0);
        // Back does nothing on the first step.
        click(cx, "feature-tour-back");
        assert_eq!(view.read_with(cx, |v, _| v.step()), 0);
        view.update(cx, |v, cx| {
            v.next(cx);
            v.next(cx);
        });
        assert_eq!(view.read_with(cx, |v, _| v.step()), 2);
        assert_eq!(finished.get(), 0);
        click(cx, "feature-tour-next");
        assert_eq!(
            finished.get(),
            1,
            "the last step's button finishes the tour"
        );
    }

    #[gpui::test]
    fn skip_and_escape_finish(cx: &mut TestAppContext) {
        let (view, cx, finished) = open(cx);
        cx.run_until_parked();
        click(cx, "feature-tour-skip");
        assert_eq!(finished.get(), 1);
        cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
        cx.simulate_keystrokes("right");
        assert_eq!(view.read_with(cx, |v, _| v.step()), 1);
        cx.simulate_keystrokes("left");
        assert_eq!(view.read_with(cx, |v, _| v.step()), 0);
        cx.simulate_keystrokes("escape");
        assert_eq!(finished.get(), 2);
    }

    #[gpui::test]
    fn a_steps_buttons_open_their_target(cx: &mut TestAppContext) {
        let page = TourTarget::Page("https://socode.dev/docs".into());
        let mut steps = steps();
        steps[0].open = vec![
            TourLink {
                label: "Open Plugins".into(),
                target: TourTarget::Plugins,
            },
            TourLink {
                label: "Docs".into(),
                target: page.clone(),
            },
        ];
        let (view, cx) = cx.add_window_view(|_, cx| {
            let runtime = VisualRuntime::new(SCRIPT).unwrap();
            FeatureTourView::new("SOCode 9.9.9".into(), steps, runtime, HashMap::new(), cx)
        });
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &FeatureTourEvent, _| {
                if let FeatureTourEvent::Open(target) = event {
                    seen.borrow_mut().push(target.clone());
                }
            })
            .detach();
        });
        cx.run_until_parked();
        click(cx, "feature-tour-open-0");
        click(cx, "feature-tour-open-1");
        assert_eq!(*opened.borrow(), [TourTarget::Plugins, page]);
        // The next step has none.
        click(cx, "feature-tour-next");
        assert!(cx.debug_bounds("feature-tour-open-0").is_none());
    }

    #[gpui::test]
    fn a_failing_script_leaves_the_text(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let runtime =
                VisualRuntime::new("return () => { throw new Error('broken'); };").unwrap();
            FeatureTourView::new("SOCode 9.9.9".into(), steps(), runtime, HashMap::new(), cx)
        });
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.runtime.is_none()));
        assert!(cx.debug_bounds("feature-tour-title").is_some());
    }

    #[test]
    fn a_step_plays_holds_and_loops_or_rests_on_its_last_frame() {
        assert_eq!(step_time(0.5, 1.5, false), 0.5);
        assert_eq!(step_time(2.5, 1.5, false), 1.5, "holds");
        assert!(
            step_time(1.5 + HOLD + 0.25, 1.5, false) < 0.3,
            "plays again"
        );
        assert_eq!(step_time(0.1, 1.5, true), 1.5);
    }
}
