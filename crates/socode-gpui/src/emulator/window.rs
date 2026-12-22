//! The emulator in a window of its own (B15): a plain GPUI window titled
//! "<device> - Mobile Emulator" holding the same [`EmulatorView`] the pane
//! would, so moving between pane and window keeps the stream running.
//! Closing the window is closing the tab; the shell decides what that
//! means (the 1.5 s close delay of B8).

use super::{EmulatorView, copy};
use crate::theme;
use gpui::{
    App, AppContext, Bounds, Context, Entity, Focusable, Pixels, Subscription, TitlebarOptions,
    Window, WindowBounds, WindowHandle, WindowOptions, div, point, prelude::*, px, size,
};

/// The window's title for `device`.
pub(crate) fn title(device: Option<&str>) -> String {
    match device {
        Some(name) if !name.is_empty() => format!("{name} - {}", copy::TITLE),
        _ => copy::TITLE.to_string(),
    }
}

/// Bounds as the workspace keeps them: `[x, y, width, height]`.
pub(crate) fn saved(bounds: Bounds<Pixels>) -> [f32; 4] {
    [
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    ]
}

/// What closing the window runs, with where the window was.
type OnClose = Box<dyn FnOnce(Bounds<Pixels>, &mut App)>;

/// The root of an emulator window.
pub(crate) struct EmulatorWindow {
    view: Entity<EmulatorView>,
    /// Called once when the user closes the window (not when the shell
    /// moves the view back into a pane).
    on_close: Option<OnClose>,
    _changed: Subscription,
}

impl EmulatorWindow {
    /// Takes the view away from the window without closing the tab.
    pub(crate) fn release(&mut self) {
        self.on_close = None;
    }
}

/// Opens `view` in a new window: `bounds` where it was last, else sized to
/// the device frame and the toolbar, centred. `focus` brings the window to
/// the front (an agent's background attach does not).
pub(crate) fn open(
    view: Entity<EmulatorView>,
    bounds: Option<[f32; 4]>,
    focus: bool,
    on_close: impl FnOnce(Bounds<Pixels>, &mut App) + 'static,
    cx: &mut App,
) -> Option<WindowHandle<EmulatorWindow>> {
    view.update(cx, |view, cx| view.set_in_window(true, cx));
    let (width, height) = view.read(cx).window_size();
    let name = view.read(cx).device_name();
    let bounds = match bounds {
        Some([x, y, w, h]) if w >= 200. && h >= 200. => {
            Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
        }
        _ => Bounds::centered(None, size(px(width), px(height)), cx),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(260.), px(360.))),
        app_id: Some("dev.socode.desktop".into()),
        focus,
        show: true,
        titlebar: Some(TitlebarOptions {
            title: Some(title(name.as_deref()).into()),
            ..Default::default()
        }),
        window_background: theme::window_backdrop(!theme::is_light()),
        ..Default::default()
    };
    let on_close: OnClose = Box::new(on_close);
    let opened = cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            // The title follows the device.
            let changed = cx.observe_in(&view, window, |_, view, window, cx| {
                let name = view.read(cx).device_name();
                window.set_window_title(&title(name.as_deref()));
            });
            EmulatorWindow {
                view,
                on_close: Some(on_close),
                _changed: changed,
            }
        })
    });
    let handle = match opened {
        Ok(handle) => handle,
        Err(error) => {
            log::warn!("emulator: could not open its window: {error}");
            return None;
        }
    };
    let _ = handle.update(cx, |this, window, cx| {
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let bounds = window.bounds();
            let close = entity
                .update(cx, |this, _| this.on_close.take())
                .ok()
                .flatten();
            if let Some(close) = close {
                close(bounds, cx);
            }
            true
        });
        if focus {
            let target = this.view.focus_handle(cx);
            window.focus(&target, cx);
            window.activate_window();
        }
    });
    Some(handle)
}

impl Render for EmulatorWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(theme::background_base())
            .text_color(theme::content(1.))
            .child(self.view.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_names_the_device() {
        assert_eq!(
            title(Some("iPhone 18 Pro")),
            "iPhone 18 Pro - Mobile Emulator"
        );
        assert_eq!(title(None), "Mobile Emulator");
        let bounds = Bounds::new(point(px(10.), px(20.)), size(px(300.), px(640.)));
        assert_eq!(saved(bounds), [10., 20., 300., 640.]);
    }
}
