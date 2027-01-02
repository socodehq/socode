//! A notification over a live browser page, in the real window: the page
//! goes on drawing around the card, what the screen shows is read back from
//! the window server, and clicks go through AppKit's own hit test. Then a
//! dialog over the page, whose picture must stand in for it.
use super::*;
use crate::browser::BrowserPage;
use objc2::{msg_send, rc::Retained};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSEvent, NSEventModifierFlags, NSEventType, NSView,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize};

/// Blue all over; it counts its frames and the clicks.
const PAGE: &str = "data:text/html,<body style='margin:0;height:100vh;background:rgb(0,0,255)'><script>window.n={frames:0,clicks:0};(function f(){n.frames++;requestAnimationFrame(f)})();onmousedown=()=>n.clicks++</script>";

/// The AppKit view GPUI draws `window` in.
fn native(window: &Window) -> Option<Retained<NSView>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    // SAFETY: GPUI's live content view, on the main thread.
    unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }
}

/// What the window server shows of `window`, pages included. An app may
/// read its own windows without the screen recording permission.
fn on_screen(window: &Window) -> Option<Retained<NSBitmapImageRep>> {
    use objc2::AnyThread;
    type Create = unsafe extern "C" fn(NSRect, u32, u32, u32) -> *mut CGImage;
    let number = native(window)?.window()?.windowNumber();
    let null = NSRect::new(NSPoint::new(f64::INFINITY, f64::INFINITY), NSSize::ZERO);
    // SAFETY: CoreGraphics' function, looked up because newer SDKs hide it;
    // the initializer takes its image.
    unsafe {
        let found = libc::dlsym(libc::RTLD_DEFAULT, c"CGWindowListCreateImage".as_ptr());
        if found.is_null() {
            return None;
        }
        let create: Create = std::mem::transmute(found);
        // Only this window (1 << 3), without its shadow (1 << 0).
        // Never released: a self-test takes a handful.
        let image = create(null, 8, number as u32, 1).as_ref()?;
        msg_send![NSBitmapImageRep::alloc(), initWithCGImage: image]
    }
}

/// Whether the picture is the page's blue at `at`, in points from the
/// window's top left.
fn blue(picture: &NSBitmapImageRep, width: f64, at: (f64, f64)) -> Option<bool> {
    let scale = picture.pixelsWide() as f64 / width;
    let color = picture.colorAtX_y((at.0 * scale) as isize, (at.1 * scale) as isize)?;
    let (r, g, b) = (
        color.redComponent(),
        color.greenComponent(),
        color.blueComponent(),
    );
    Some(b > 0.85 && r < 0.3 && g < 0.3)
}

/// A mouse event at `at`, in points from the window's top left.
fn mouse(window: &Window, kind: NSEventType, at: (f64, f64)) -> Option<Retained<NSEvent>> {
    let view = native(window)?;
    let home = view.window()?;
    let place = NSPoint::new(at.0, view.bounds().size.height - at.1);
    let time = objc2_foundation::NSProcessInfo::processInfo().systemUptime();
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind, place, NSEventModifierFlags::empty(), time, home.windowNumber(), None, 0, 1, 1.,
    )
}

impl Driver {
    /// The page's own counts.
    async fn counts(&self, cx: &mut Cx, page: &Entity<BrowserPage>) -> Value {
        let Some(cdp) = self.app(cx, |_, cx| page.read(cx).cdp()).flatten() else {
            return Value::Null;
        };
        let answer = cdp
            .call(
                "Runtime.evaluate",
                json!({ "expression": "window.n", "returnByValue": true }),
                None,
            )
            .await;
        answer.map_or(Value::Null, |answer| answer["result"]["value"].clone())
    }

    fn float_probe(&self, cx: &mut Cx, page: &Entity<BrowserPage>) -> Value {
        self.app(cx, |_, cx| page.read(cx).place_probe())
            .unwrap_or_default()
    }

    /// A click sent to the window as AppKit would, outside any update.
    async fn native_click(&self, cx: &mut Cx, at: (f64, f64)) {
        for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
            let found = self.app(cx, |window, _| {
                Some((native(window)?.window()?, mouse(window, kind, at)?))
            });
            if let Some((home, event)) = found.flatten() {
                home.sendEvent(&event);
            }
            self.pause(cx, 120).await;
        }
        self.pause(cx, 400).await;
    }

    async fn screen(&mut self, cx: &mut Cx, name: &str) -> Option<Retained<NSBitmapImageRep>> {
        let picture = self.app(cx, |window, _| on_screen(window)).flatten()?;
        if let Some(folder) = &self.shots {
            let path = folder.join(format!("{:02}-{name}.png", self.pictures.len() + 1));
            // SAFETY: no properties.
            let png = unsafe {
                picture.representationUsingType_properties(
                    NSBitmapImageFileType::PNG,
                    &NSDictionary::new(),
                )
            };
            let saved = png.is_some_and(|png| std::fs::write(&path, png.to_vec()).is_ok());
            self.pictures.push(match saved {
                true => json!({ "file": path }),
                false => json!({ "file": path, "error": "not written" }),
            });
        }
        Some(picture)
    }

    pub(super) async fn floats(&mut self, cx: &mut Cx) {
        self.shell(cx, |shell, window, cx| {
            shell.onboarding = None;
            shell.set_right_panel_open(false, window, cx);
            shell.new_browser_pane(Some(PAGE.into()), window, cx);
        });
        self.pause(cx, 5000).await;
        self.calm(cx).await;
        // Only the card of this test, and its button.
        self.until(cx, 5_000, |window, _| {
            window.debug_bounds("tools-notice-mute").is_some()
        })
        .await;
        self.click_on(cx, "tools-notice-mute").await;
        self.pause(cx, 500).await;
        let page = self
            .shell(cx, |shell, _, _| {
                let pane = shell.focused_browser_pane()?;
                Some(shell.browser_pages.get(&pane)?.0.clone())
            })
            .flatten();
        let Some(page) = page else {
            self.record("f1", "a browser page opens", false, Value::Null);
            return;
        };

        self.shell(cx, |shell, _, cx| {
            shell.error = Some("A card over a live page".into());
            cx.notify();
        });
        self.pause(cx, 1000).await;
        let (zoom, width) = self
            .app(cx, |window, _| {
                let zoom = f64::from(window.content_zoom());
                (zoom, f64::from(window.viewport_size().width) * zoom)
            })
            .unwrap_or((1., 1.));
        let before = self.counts(cx, &page).await;
        self.pause(cx, 1000).await;
        let after = self.counts(cx, &page).await;
        let probe = self.float_probe(cx, &page);
        // The card: the largest hole, in points of the window.
        let number = |v: &Value| v.as_f64().unwrap_or(0.);
        let card = (probe["holes"].as_array().into_iter().flatten())
            .map(|hole| [0, 1, 2, 3].map(|at| number(&hole[at])))
            .max_by(|a, b| (a[2] * a[3]).total_cmp(&(b[2] * b[3])))
            .unwrap_or_default();
        let (x, y) = (
            card[0] + number(&probe["bounds"][0]) * zoom,
            card[1] + number(&probe["bounds"][1]) * zoom,
        );
        let (w, h) = (card[2], card[3]);
        let picture = self.screen(cx, "notice-over-page").await;
        let sees = |at| picture.as_ref().and_then(|p| blue(p, width, at));
        let colors = json!({
            "inside_left": sees((x + 5., y + h / 2.)),
            "inside_bottom": sees((x + w / 2., y + h - 4.)),
            "beside": sees((x - 6., y + h / 2.)),
            "above": sees((x + w / 2., y - 6.)),
            "corner": sees((x + 1., y + 1.)),
        });
        let drew = number(&after["frames"]) - number(&before["frames"]);
        self.record(
            "f1",
            "a notification shows over a page that stays live around it",
            probe["placement"] == "Shown"
                && drew > 10.
                && colors
                    == json!({
                        "inside_left": false, "inside_bottom": false,
                        "beside": true, "above": true, "corner": true,
                    }),
            json!({ "probe": probe, "frames_in_a_second": drew, "blue": colors }),
        );

        let start = number(&self.counts(cx, &page).await["clicks"]);
        let beside = (x - 40., y - 40.);
        self.native_click(cx, beside).await;
        let on_page = number(&self.counts(cx, &page).await["clicks"]);

        // The mouse over the card: the page's tracking area tells its view
        // of it all the same.
        let over = (x + w / 2., y + h / 2.);
        let mut moved = |kind_at: (f64, f64)| {
            self.app(cx, |window, _| {
                let view = native(window)?;
                // A press: moves are ignored anywhere in a window that is not key.
                let event = mouse(window, NSEventType::LeftMouseDown, kind_at)?;
                let at = mouse(window, NSEventType::MouseMoved, beside)?.locationInWindow();
                // SAFETY: main thread; the content view has a superview.
                let at = unsafe { view.superview() }?.convertPoint_fromView(at, None);
                Some((view.hitTest(at)?, event))
            })
            .flatten()
        };
        // Chromium's own question for each mouse event of its view.
        let ignored = [moved(over), moved(beside)].map(|found| {
            let (view, event) = found?;
            let asks = objc2::sel!(shouldIgnoreMouseEvent:);
            if !view.class().responds_to(asks) {
                return None;
            }
            // SAFETY: it takes an event and answers a BOOL.
            let ignored: bool = unsafe { msg_send![&*view, shouldIgnoreMouseEvent: &*event] };
            Some(ignored)
        });
        self.record(
            "f2",
            "the page ignores the mouse over the card, and not beside it",
            ignored == [Some(true), Some(false)],
            json!({ "ignored": ignored }),
        );

        let close = self.bounds(cx, "dismiss-error").map(|b| b.center());
        if let Some(close) = close {
            let at = (f64::from(close.x) * zoom, f64::from(close.y) * zoom);
            self.native_click(cx, at).await;
        }
        let on_card = number(&self.counts(cx, &page).await["clicks"]);
        let closed = self.shell(cx, |shell, _, _| shell.error.is_none());
        let left = self.float_probe(cx, &page);
        let picture = self.screen(cx, "notice-closed").await;
        let healed = picture.as_ref().and_then(|p| blue(p, width, over));
        self.record(
            "f3",
            "a click beside the card is the page's, one on its button the card's; closed, it leaves no hole",
            on_page == start + 1.
                && on_card == on_page
                && closed == Some(true)
                && left["holes"] == json!([])
                && healed == Some(true),
            json!({
                "clicks": [start, on_page, on_card], "button": format!("{close:?}"),
                "closed": closed, "after": left, "page_where_the_card_was": healed,
            }),
        );

        // A dialog covers the page: its picture stands in, and soon.
        self.shell(cx, |shell, window, cx| shell.open_palette(window, cx));
        let mut waited = None;
        for tenths in 0..50 {
            let now = self.float_probe(cx, &page);
            if now["placement"] == "Covered" && now["picture"] == true {
                waited = Some(tenths * 100);
                break;
            }
            self.pause(cx, 100).await;
        }
        self.pause(cx, 500).await;
        let covered = self.float_probe(cx, &page);
        let picture = self.screen(cx, "dialog-over-page").await;
        let stands = picture.as_ref().and_then(|p| blue(p, width, over));
        self.keys(cx, "escape").await;
        self.pause(cx, 800).await;
        let back = self.float_probe(cx, &page);
        self.record(
            "f4",
            "under a dialog the page's picture stands in, and the page comes back",
            waited.is_some() && back["placement"] == "Shown",
            json!({
                "picture_after_ms": waited, "covered": covered,
                "page_colour_under_dialog": stands, "back": back,
            }),
        );
    }
}
