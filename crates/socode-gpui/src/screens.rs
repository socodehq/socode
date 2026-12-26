//! Window places in one coordinate space across every display: points from
//! the primary display's top left corner, y down. GPUI reports a macOS
//! window's bounds relative to the display it is on, so two windows on two
//! displays could not be compared, nor a place saved for the next launch.
use gpui::{App, Bounds, DisplayId, Pixels, Point, Size, Window, point, px, size};

/// Where a window draws its content, and how much it is scaled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    content: Bounds<Pixels>,
    zoom: f32,
}

impl Frame {
    pub(crate) fn of(window: &Window) -> Self {
        Self {
            content: content_bounds(window),
            zoom: window.content_zoom(),
        }
    }
    /// A position in the window (as events carry it) on the screen.
    pub(crate) fn to_screen(self, position: Point<Pixels>) -> Point<Pixels> {
        self.content.origin + position * self.zoom
    }
    /// A place on the screen as a position in the window.
    pub(crate) fn to_window(self, screen: Point<Pixels>) -> Point<Pixels> {
        (screen - self.content.origin) / self.zoom
    }
    pub(crate) fn contains(self, screen: Point<Pixels>) -> bool {
        self.content.contains(&screen)
    }
}

/// One display: its place among the others, and the part no menu bar or
/// dock covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Screen {
    pub id: DisplayId,
    pub bounds: Bounds<Pixels>,
    pub visible: Bounds<Pixels>,
}

/// The displays, the primary one first.
pub(crate) fn screens(cx: &App) -> Vec<Screen> {
    let primary = cx.primary_display().map(|display| display.id());
    let mut screens: Vec<Screen> = (cx.displays().iter())
        .map(|display| {
            let bounds = display.bounds();
            let origin = display_origin(display.id()).unwrap_or(bounds.origin);
            // Both are relative to the same corner as the display's bounds.
            let mut visible = display.visible_bounds();
            visible.origin = visible.origin - bounds.origin + origin;
            Screen {
                id: display.id(),
                bounds: Bounds::new(origin, bounds.size),
                visible,
            }
        })
        .collect();
    screens.sort_by_key(|screen| Some(screen.id) != primary);
    screens
}

/// A window with less than this on every display counts as out of reach.
const REACHABLE: (f32, f32) = (80., 40.);

/// Saved `[x, y, width, height]` as bounds, with the index of the display
/// showing most of it. `None` when no display shows enough to grab.
pub(crate) fn bounds_on_screen(
    [x, y, width, height]: [f32; 4],
    displays: &[Bounds<Pixels>],
) -> Option<(usize, Bounds<Pixels>)> {
    let bounds = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
    let shown = |display: &Bounds<Pixels>| {
        let part = display.intersect(&bounds).size;
        let (w, h) = (part.width.as_f32(), part.height.as_f32());
        (w >= REACHABLE.0 && h >= REACHABLE.1).then_some(w * h)
    };
    (displays.iter().enumerate())
        .filter_map(|(ix, display)| Some((ix, shown(display)?)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(ix, _)| (ix, bounds))
}

/// Bounds of `size` near `corner`, moved so that they are inside the display
/// holding the corner (or the primary one).
pub(crate) fn bounds_near(corner: Point<Pixels>, size: Size<Pixels>, cx: &App) -> Bounds<Pixels> {
    let screens = screens(cx);
    let Some(area) = (screens.iter())
        .find(|screen| screen.bounds.contains(&corner))
        .or(screens.first())
        .map(|screen| screen.visible)
    else {
        return Bounds::new(corner, size);
    };
    let size = size.min(&area.size);
    let last = area.bottom_right() - point(size.width, size.height);
    Bounds::new(corner.max(&area.origin).min(&last), size)
}

/// What `WindowOptions` wants for `bounds`: the display, and the bounds in
/// the coordinates GPUI opens windows in.
pub(crate) fn placed(bounds: [f32; 4], cx: &App) -> (Option<DisplayId>, Bounds<Pixels>) {
    let screens = screens(cx);
    let areas: Vec<_> = screens.iter().map(|screen| screen.visible).collect();
    match bounds_on_screen(bounds, &areas) {
        Some((ix, mut bounds)) => {
            let screen = screens[ix];
            if cfg!(target_os = "macos") {
                bounds.origin -= screen.bounds.origin;
            }
            (Some(screen.id), bounds)
        }
        None => {
            let wanted = size(px(bounds[2]), px(bounds[3]));
            let fits = (screens.first()).map_or(wanted, |s| wanted.min(&s.visible.size));
            (None, Bounds::centered(None, fits, cx))
        }
    }
}

/// `window`'s place to save: its outer corner, and its content's size, which
/// is what a window is opened with (a native title bar is added to it).
pub(crate) fn saved_bounds(window: &Window) -> [f32; 4] {
    let content = content_bounds(window);
    let corner = native::frame(window).map_or(window.bounds().origin, |frame| frame.origin);
    [
        corner.x.as_f32(),
        corner.y.as_f32(),
        content.size.width.as_f32(),
        content.size.height.as_f32(),
    ]
}

/// Puts `window`'s outer corner at `corner`, on any display.
pub(crate) fn move_to(window: &Window, corner: Point<Pixels>) {
    native::move_to(window, corner);
}

/// Makes `window` a picture over the others: no buttons, no shadow, and
/// the pointer goes to what is under it.
pub(crate) fn pass_through(window: &Window) {
    native::pass_through(window);
}

fn content_bounds(window: &Window) -> Bounds<Pixels> {
    let outer = native::frame(window).unwrap_or_else(|| window.bounds());
    let (viewport, zoom) = (window.viewport_size(), window.content_zoom());
    let size = size(
        px(viewport.width.as_f32() * zoom),
        px(viewport.height.as_f32() * zoom),
    );
    // A native title bar is above the content; nothing is below it.
    let bar = (outer.size.height - size.height).max(px(0.));
    Bounds::new(outer.origin + point(px(0.), bar), size)
}

fn display_origin(id: DisplayId) -> Option<Point<Pixels>> {
    native::display_origin(id)
}

#[cfg(all(target_os = "macos", not(test)))]
mod native {
    use gpui::{Bounds, DisplayId, Pixels, Point, Window, point, px, size};
    use objc2_foundation::{NSPoint, NSRect};

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGDisplayBounds(display: u32) -> NSRect;
        fn CGMainDisplayID() -> u32;
    }

    pub(super) fn display_origin(id: DisplayId) -> Option<Point<Pixels>> {
        let id = u32::try_from(u64::from(id)).ok()?;
        // SAFETY: takes any id; an unknown display answers an empty rect.
        let bounds = unsafe { CGDisplayBounds(id) };
        Some(point(
            px(bounds.origin.x as f32),
            px(bounds.origin.y as f32),
        ))
    }

    /// AppKit's frame counts from the primary display's bottom left, y up.
    pub(super) fn frame(window: &Window) -> Option<Bounds<Pixels>> {
        let frame = crate::traffic_lights::ns_window(window)?.frame();
        // SAFETY: plain queries without arguments to get wrong.
        let primary = unsafe { CGDisplayBounds(CGMainDisplayID()) };
        let top = primary.size.height - frame.origin.y - frame.size.height;
        Some(Bounds::new(
            point(px(frame.origin.x as f32), px(top as f32)),
            size(px(frame.size.width as f32), px(frame.size.height as f32)),
        ))
    }

    pub(super) fn move_to(window: &Window, corner: Point<Pixels>) {
        let Some(window) = crate::traffic_lights::ns_window(window) else {
            return;
        };
        // SAFETY: as in `frame`.
        let primary = unsafe { CGDisplayBounds(CGMainDisplayID()) };
        window.setFrameTopLeftPoint(NSPoint::new(
            f64::from(corner.x.as_f32()),
            primary.size.height - f64::from(corner.y.as_f32()),
        ));
    }

    pub(super) fn pass_through(window: &Window) {
        use objc2_app_kit::NSWindowButton;
        let Some(window) = crate::traffic_lights::ns_window(window) else {
            return;
        };
        for kind in [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ] {
            if let Some(button) = window.standardWindowButton(kind) {
                button.setHidden(true);
            }
        }
        window.setIgnoresMouseEvents(true);
        window.setHasShadow(false);
    }
}

/// Elsewhere GPUI's bounds already share one space.
#[cfg(not(all(target_os = "macos", not(test))))]
mod native {
    use gpui::{Bounds, DisplayId, Pixels, Point, Window};

    pub(super) fn display_origin(_: DisplayId) -> Option<Point<Pixels>> {
        None
    }
    pub(super) fn frame(_: &Window) -> Option<Bounds<Pixels>> {
        None
    }
    pub(super) fn move_to(_: &Window, _: Point<Pixels>) {}
    pub(super) fn pass_through(_: &Window) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    #[test]
    fn a_place_on_a_missing_display_is_refused() {
        let one = [display(0., 0., 1920., 1080.)];
        assert_eq!(bounds_on_screen([3000., 100., 900., 640.], &one), None);
        assert_eq!(
            bounds_on_screen([100., 100., 900., 640.], &one),
            Some((0, display(100., 100., 900., 640.)))
        );
        // Only a sliver shows: nothing to grab it by.
        assert_eq!(bounds_on_screen([1890., 100., 900., 640.], &one), None);
    }

    #[test]
    fn a_place_belongs_to_the_display_showing_most_of_it() {
        let two = [
            display(0., 0., 1920., 1080.),
            display(1920., -200., 2560., 1440.),
        ];
        let at = |x| bounds_on_screen([x, 100., 900., 640.], &two).map(|(ix, _)| ix);
        assert_eq!(at(1200.), Some(0));
        assert_eq!(at(1800.), Some(1));
        assert_eq!(at(3000.), Some(1));
    }

    #[test]
    fn a_scaled_window_maps_positions_both_ways() {
        let frame = Frame {
            content: display(2000., 50., 1000., 800.),
            zoom: 1.25,
        };
        let screen = frame.to_screen(point(px(100.), px(40.)));
        assert_eq!(screen, point(px(2125.), px(100.)));
        assert_eq!(frame.to_window(screen), point(px(100.), px(40.)));
        assert!(frame.contains(screen) && !frame.contains(point(px(1999.), px(100.))));
    }
}
