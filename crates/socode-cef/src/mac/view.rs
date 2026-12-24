//! Placing CEF's `NSView` inside its parent.

use std::ffi::c_void;

use objc2::{
    MainThreadMarker, MainThreadOnly,
    rc::{Retained, Weak},
};
use objc2_app_kit::NSView;
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::view::Frame;

fn view(native: *mut c_void) -> Option<Retained<NSView>> {
    MainThreadMarker::new()?;
    // SAFETY: `native` is the NSView CEF created for the browser; it lives as
    // long as the browser and is only touched on the main thread.
    unsafe { Retained::retain(native.cast::<NSView>()) }
}

/// `frame` is top-left based; AppKit views are bottom-left based unless the
/// parent is flipped.
pub(crate) fn set_frame(native: *mut c_void, frame: Frame) {
    let Some(view) = view(native) else { return };
    let y = match unsafe { view.superview() } {
        Some(parent) if !parent.isFlipped() => parent.bounds().size.height - frame.y - frame.height,
        _ => frame.y,
    };
    view.setFrame(NSRect::new(
        NSPoint::new(frame.x, y),
        NSSize::new(frame.width.max(1.0), frame.height.max(1.0)),
    ));
}

/// A hidden parent for a popup CEF creates before the host has a place for
/// it (crate::popup).
pub(crate) fn hidden_parent(width: f64, height: f64) -> Option<Retained<NSView>> {
    let mtm = MainThreadMarker::new()?;
    let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(width, height));
    let parent = NSView::initWithFrame(NSView::alloc(mtm), frame);
    parent.setHidden(true);
    Some(parent)
}

/// Moves CEF's view into `parent`, an `NSView*` of the host.
pub(crate) fn reparent(native: *mut c_void, parent: *mut c_void) {
    let Some(view) = view(native) else { return };
    // SAFETY: the host passes a live NSView, on the main thread.
    let Some(parent) = (unsafe { Retained::retain(parent.cast::<NSView>()) }) else {
        return;
    };
    // Moving keeps the view alive: it is retained here while it changes
    // superviews.
    parent.addSubview(&view);
}

/// CEF's view without keeping it alive: empty once the view is destroyed.
pub(crate) struct WeakView(Weak<NSView>);

impl WeakView {
    /// `native` is null or a live view, as in `OnAfterCreated`.
    pub(crate) fn new(native: *mut c_void) -> Self {
        Self(view(native).map_or_else(Weak::default, |view| Weak::from_retained(&view)))
    }

    pub(crate) fn load(&self) -> Option<Retained<NSView>> {
        self.0.load()
    }
}

pub(crate) fn set_hidden(native: *mut c_void, hidden: bool) {
    if let Some(view) = view(native) {
        view.setHidden(hidden);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::runtime::NSObject;

    #[test]
    fn weak_view_of_null_is_empty() {
        assert!(WeakView::new(std::ptr::null_mut()).load().is_none());
    }

    #[test]
    fn weak_reference_empties_with_its_object() {
        let object = NSObject::new();
        let weak = Weak::from_retained(&object);
        assert!(weak.load().is_some());
        drop(object);
        assert!(weak.load().is_none());
    }
}
