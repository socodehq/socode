//! Touch, keys, buttons and rotation into the simulator, in the helper
//! (C1, C2, C4, C6, C8, C11, C12, D3–D7).
//!
//! Ported from serve-sim 0.1.47 `Sources/SimNative/HIDInjector.swift`
//! (Apache-2.0, github.com/EvanBacon/serve-sim), whose button and
//! orientation constants come from idb (MIT,
//! github.com/facebook/idb); modified for SOCode: the `NSEventType`
//! argument is a `NSUInteger`, the `initWithDevice:error:` and
//! `sendWithMessage:...` signatures are checked before use, a null message
//! is skipped, the looked-up `PurpleWorkspacePort` right is released, the
//! swipe home follows the screen's orientation, and the message layouts
//! and sequences are pure functions with tests.

use super::frameworks::Loaded;
use super::objc::{self, send, ApiError};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use std::ffi::c_void;

/// The digitizer of the main display.
pub const TARGET_DIGITIZER: u32 = 0x32;
/// Hardware buttons.
pub const TARGET_BUTTONS: i32 = 0x33;

pub const BUTTON_HOME: i32 = 0x0;
pub const BUTTON_LOCK: i32 = 0x1;
pub const BUTTON_SIDE: i32 = 0xbb8;
pub const BUTTON_SIRI: i32 = 0x0040_0002;
/// Simulator.app's Cmd-K: show or hide the software keyboard (C11).
pub const BUTTON_SOFTWARE_KEYBOARD: i32 = 0x3f0;

const DOWN: i32 = 1;
const UP: i32 = 2;

/// Edges of `IndigoHIDMessageForMouseNSEvent` (serve-sim found them by
/// disassembly): 0 none, 1 left, 2 top, 3 bottom (home indicator), 4 right.
pub const EDGE_NONE: u32 = 0;
pub const EDGE_LEFT: u32 = 1;
pub const EDGE_TOP: u32 = 2;
pub const EDGE_BOTTOM: u32 = 3;
pub const EDGE_RIGHT: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGPoint {
    x: f64,
    y: f64,
}

type IndigoMouse =
    unsafe extern "C" fn(*const CGPoint, *const CGPoint, u32, u64, f64, f64, u32) -> *mut c_void;
type IndigoButton = unsafe extern "C" fn(i32, i32, i32) -> *mut c_void;
type IndigoHidArbitrary = unsafe extern "C" fn(u32, u32, u32, u32) -> *mut c_void;
type IndigoKeyboard = unsafe extern "C" fn(u32, u32) -> *mut c_void;

/// A touch phase as Indigo knows it: begin and move are "down" (1), end is
/// "up" (2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchPhase {
    Begin,
    Move,
    End,
}

impl TouchPhase {
    fn event_type(self) -> u64 {
        match self {
            TouchPhase::Begin | TouchPhase::Move => 1,
            TouchPhase::End => 2,
        }
    }
}

/// `SimDeviceLegacyHIDClient` for one device.
pub struct Hid {
    client: Retained<AnyObject>,
    mouse: IndigoMouse,
    button: Option<IndigoButton>,
    arbitrary: Option<IndigoHidArbitrary>,
    keyboard: Option<IndigoKeyboard>,
    /// The digitizer touches go to: the main display's, or on an iPhone
    /// Duo the panel the capture shows (L5, [`digitizer_target`]).
    digitizer: std::sync::atomic::AtomicU32,
}

/// The digitizer for a captured screen of `width` x `height` pixels: an
/// iPhone Duo's cover or inner panel has its own touch target (R3,
/// `guest::duo::touch_target`); every other screen uses the main display's.
/// Unverified on a real Duo (it needs an iOS 27.1 runtime).
pub fn digitizer_target(width: u32, height: u32) -> u32 {
    #[cfg(unix)]
    if let Some(target) = super::guest::duo::touch_target(width, height) {
        return target;
    }
    let _ = (width, height);
    TARGET_DIGITIZER
}

// SAFETY: the client is used from one thread at a time (the helper's
// command thread); SimulatorKit's HID client is thread-safe for sends.
unsafe impl Send for Hid {}

impl Hid {
    pub fn new(loaded: &Loaded, device: &AnyObject) -> Result<Self, ApiError> {
        let mouse = loaded.symbol(c"IndigoHIDMessageForMouseNSEvent")?;
        let button = loaded.symbol(c"IndigoHIDMessageForButton").ok();
        let arbitrary = loaded.symbol(c"IndigoHIDMessageForHIDArbitrary").ok();
        let keyboard = loaded.symbol(c"IndigoHIDMessageForKeyboardArbitrary").ok();
        let class = objc::class(c"_TtC12SimulatorKit24SimDeviceLegacyHIDClient")?;
        let allocated: *mut AnyObject = send!(class, c"alloc", "@@:", fn() -> *mut AnyObject, ())?;
        let mut error: *mut AnyObject = std::ptr::null_mut();
        let client: *mut AnyObject = send!(
            allocated,
            c"initWithDevice:error:",
            "@@:@^@",
            fn(*mut AnyObject, *mut *mut AnyObject) -> *mut AnyObject,
            (objc::ptr(device), &mut error)
        )?;
        // SAFETY: init answers a +1 object or nil (and consumed `allocated`).
        let client = unsafe { Retained::from_raw(client) }.ok_or_else(|| ApiError {
            name: "-[SimDeviceLegacyHIDClient initWithDevice:error:]".into(),
            detail: objc::error_text(error),
        })?;
        // Check the send signature now, so a changed one fails here.
        // SAFETY: a valid object.
        unsafe {
            objc::verify(
                objc::ptr(&client),
                objc2::runtime::Sel::register(
                    c"sendWithMessage:freeWhenDone:completionQueue:completion:",
                ),
                "v@:^vB@@?",
            )?;
        }
        // SAFETY (all four): exported C functions with these signatures
        // (task.md, "HID"); only their presence can be checked.
        Ok(Hid {
            client,
            mouse: unsafe { std::mem::transmute::<*mut c_void, IndigoMouse>(mouse) },
            button: button.map(|b| unsafe { std::mem::transmute::<*mut c_void, IndigoButton>(b) }),
            arbitrary: arbitrary
                .map(|f| unsafe { std::mem::transmute::<*mut c_void, IndigoHidArbitrary>(f) }),
            keyboard: keyboard
                .map(|f| unsafe { std::mem::transmute::<*mut c_void, IndigoKeyboard>(f) }),
            digitizer: std::sync::atomic::AtomicU32::new(TARGET_DIGITIZER),
        })
    }

    /// Follows the captured screen's size (see [`digitizer_target`]).
    pub fn set_screen(&self, width: u32, height: u32) {
        self.digitizer.store(
            digitizer_target(width, height),
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    fn digitizer(&self) -> u32 {
        self.digitizer.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Hands a factory-made message to the guest; the client frees it.
    fn send(&self, message: *mut c_void) -> Result<(), String> {
        if message.is_null() {
            return Err("SimulatorKit made no HID message".into());
        }
        let sent = send!(
            objc::ptr(&self.client),
            c"sendWithMessage:freeWhenDone:completionQueue:completion:",
            "v@:^vB@@?",
            fn(*mut c_void, Bool, *mut AnyObject, *const c_void) -> (),
            (message, Bool::YES, std::ptr::null_mut(), std::ptr::null())
        );
        sent.map_err(|e| {
            // SAFETY: not handed over, so still ours.
            unsafe { libc::free(message) };
            e.to_string()
        })
    }

    /// One touch at normalized coordinates (0..1 from the top-left of the
    /// portrait framebuffer), on the main display's digitizer.
    pub fn touch(&self, phase: TouchPhase, x: f64, y: f64, edge: u32) -> Result<(), String> {
        check_point(x, y)?;
        let point = CGPoint { x, y };
        // SAFETY: the factory reads the point and answers a malloc'd
        // message or null.
        let message = unsafe {
            (self.mouse)(
                &point,
                std::ptr::null(),
                self.digitizer(),
                phase.event_type(),
                1.0,
                1.0,
                edge,
            )
        };
        self.send(message)
    }

    /// Two fingers in one message (a pinch, C8).
    pub fn multi_touch(
        &self,
        phase: TouchPhase,
        first: (f64, f64),
        second: (f64, f64),
    ) -> Result<(), String> {
        check_point(first.0, first.1)?;
        check_point(second.0, second.1)?;
        let a = CGPoint {
            x: first.0,
            y: first.1,
        };
        let b = CGPoint {
            x: second.0,
            y: second.1,
        };
        // SAFETY: as in `touch`, with a second point.
        let message = unsafe {
            (self.mouse)(
                &a,
                &b,
                self.digitizer(),
                phase.event_type(),
                1.0,
                1.0,
                EDGE_NONE,
            )
        };
        self.send(message)
    }

    /// A hardware button press (down or up) by its idb event source.
    pub fn button(&self, source: i32, down: bool) -> Result<(), String> {
        let factory = self
            .button
            .ok_or_else(|| "IndigoHIDMessageForButton is missing".to_string())?;
        // SAFETY: plain integer arguments; answers a malloc'd message or null.
        let message = unsafe { factory(source, if down { DOWN } else { UP }, TARGET_BUTTONS) };
        self.send(message)
    }

    /// A (page, usage) HID button on the digitizer target, the way the
    /// chrome's power and volume buttons are delivered (C12).
    pub fn hid_button(&self, page: u32, usage: u32, down: bool) -> Result<(), String> {
        let factory = self
            .arbitrary
            .ok_or_else(|| "IndigoHIDMessageForHIDArbitrary is missing".to_string())?;
        // SAFETY: plain integer arguments; answers a malloc'd message or null.
        let message = unsafe {
            factory(
                TARGET_DIGITIZER,
                page,
                usage,
                if down { DOWN as u32 } else { UP as u32 },
            )
        };
        self.send(message)
    }

    /// A key on the HID keyboard page (0x07) going down or up (C4).
    pub fn key(&self, usage: u32, down: bool) -> Result<(), String> {
        let factory = self
            .keyboard
            .ok_or_else(|| "IndigoHIDMessageForKeyboardArbitrary is missing".to_string())?;
        // SAFETY: plain integer arguments; answers a malloc'd message or null.
        let message = unsafe { factory(usage, if down { DOWN as u32 } else { UP as u32 }) };
        self.send(message)
    }

    pub fn has_keyboard(&self) -> bool {
        self.keyboard.is_some()
    }
}

fn check_point(x: f64, y: f64) -> Result<(), String> {
    if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
        Ok(())
    } else {
        Err(format!("touch at ({x}, {y}) is outside 0..1"))
    }
}

/// One step of a scripted touch sequence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub phase: TouchPhase,
    pub x: f64,
    pub y: f64,
    pub edge: u32,
}

/// Steps of the swipe home (`HIDInjector.swift:597-619`): a begin 5% in
/// from the home indicator's edge, ten moves 60% across the screen, an
/// end, all tagged with that edge; meant 16 ms apart.
///
/// The framebuffer stays portrait when the device turns (P1, question 4),
/// so the edge follows the screen's `uiOrientation` (1 portrait, 2 upside
/// down, 3 landscape left, 4 landscape right): bottom, top, right, left.
pub fn swipe_home_steps(ui_orientation: Option<u32>) -> Vec<Step> {
    // (edge, start, end) along the axis that crosses the edge.
    let (edge, vertical, start, end) = match ui_orientation {
        Some(2) => (EDGE_TOP, true, 0.05, 0.65),
        Some(3) => (EDGE_RIGHT, false, 0.95, 0.35),
        Some(4) => (EDGE_LEFT, false, 0.05, 0.65),
        _ => (EDGE_BOTTOM, true, 0.95, 0.35),
    };
    let at = |along: f64| if vertical { (0.5, along) } else { (along, 0.5) };
    let mut steps = Vec::with_capacity(12);
    let (x, y) = at(start);
    steps.push(Step {
        phase: TouchPhase::Begin,
        x,
        y,
        edge,
    });
    for i in 1..=10 {
        let t = f64::from(i) / 10.0;
        let (x, y) = at(start + (end - start) * t);
        steps.push(Step {
            phase: TouchPhase::Move,
            x,
            y,
            edge,
        });
    }
    let (x, y) = at(end);
    steps.push(Step {
        phase: TouchPhase::End,
        x,
        y,
        edge,
    });
    steps
}

/// UIDeviceOrientation values GSEvent understands.
pub fn orientation_code(name: &str) -> Option<u32> {
    Some(match name {
        "portrait" => 1,
        "portrait_upside_down" => 2,
        "landscape_right" => 3,
        "landscape_left" => 4,
        _ => return None,
    })
}

/// The GSEvent "device orientation changed" message for `port` (idb's
/// constants through serve-sim, `HIDInjector.swift:631-705`): a zeroed
/// 112-byte buffer holding a 108-byte message.
pub fn orientation_message(port: u32, orientation: u32) -> [u8; 112] {
    let mut message = [0u8; 112];
    let mut put = |at: usize, value: u32| message[at..at + 4].copy_from_slice(&value.to_ne_bytes());
    put(0x00, mach2::message::MACH_MSG_TYPE_COPY_SEND);
    put(0x04, 108);
    put(0x08, port);
    put(0x14, 0x7B);
    put(0x18, 50 | 0x20000);
    put(0x48, 4);
    put(0x4C, orientation);
    message
}

/// Rotates the device with a GSEvent on `PurpleWorkspacePort`.
pub fn rotate(device: &AnyObject, orientation: u32) -> Result<(), String> {
    let name = objc::ns_string("PurpleWorkspacePort").ok_or("no NSString")?;
    let mut error: *mut AnyObject = std::ptr::null_mut();
    let port: u32 = send!(
        objc::ptr(device),
        c"lookup:error:",
        "I@:@^@",
        fn(*mut AnyObject, *mut *mut AnyObject) -> u32,
        (objc::ptr(&name), &mut error)
    )
    .map_err(|e| e.to_string())?;
    if port == 0 {
        return Err(format!(
            "PurpleWorkspacePort is not available ({})",
            objc::error_text(error)
        ));
    }
    let mut message = orientation_message(port, orientation);
    // SAFETY: a 112-byte buffer holding a header-led message of 108 bytes.
    let kr = unsafe {
        mach2::message::mach_msg(
            message.as_mut_ptr().cast(),
            mach2::message::MACH_SEND_MSG,
            108,
            0,
            0,
            mach2::message::MACH_MSG_TIMEOUT_NONE,
            0,
        )
    };
    // SAFETY: the right lookup:error: gave us.
    unsafe { mach2::mach_port::mach_port_deallocate(mach2::traps::mach_task_self(), port) };
    if kr != mach2::message::MACH_MSG_SUCCESS {
        return Err(format!("the orientation message failed with {kr:#x}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duo_panel_gets_its_own_digitizer() {
        assert_eq!(digitizer_target(1206, 2622), TARGET_DIGITIZER);
        assert_eq!(digitizer_target(1398, 2034), 0x4000_0001);
        assert_eq!(digitizer_target(2853, 2007), 0x4000_0003);
    }

    fn word(buffer: &[u8; 112], at: usize) -> u32 {
        u32::from_ne_bytes(buffer[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn gsevent_buffer_layout() {
        let message = orientation_message(0x1234, 4);
        assert_eq!(word(&message, 0x00), 19, "MACH_MSG_TYPE_COPY_SEND");
        assert_eq!(word(&message, 0x04), 108);
        assert_eq!(word(&message, 0x08), 0x1234);
        assert_eq!(word(&message, 0x0C), 0, "no local port");
        assert_eq!(word(&message, 0x14), 0x7B);
        assert_eq!(word(&message, 0x18), 50 | 0x20000);
        assert_eq!(word(&message, 0x48), 4);
        assert_eq!(word(&message, 0x4C), 4);
        let set: Vec<usize> = (0..112).filter(|i| message[*i] != 0).collect();
        assert!(
            set.iter()
                .all(|i| [0x00, 0x04, 0x05, 0x08, 0x09, 0x14, 0x18, 0x1A, 0x48, 0x4C].contains(i)),
            "everything else stays zero: {set:x?}"
        );
    }

    #[test]
    fn orientation_codes_are_ui_device_orientations() {
        assert_eq!(orientation_code("portrait"), Some(1));
        assert_eq!(orientation_code("portrait_upside_down"), Some(2));
        assert_eq!(orientation_code("landscape_right"), Some(3));
        assert_eq!(orientation_code("landscape_left"), Some(4));
        assert_eq!(orientation_code("sideways"), None);
    }

    #[test]
    fn the_swipe_home_sequence() {
        let steps = swipe_home_steps(None);
        assert_eq!(steps.len(), 12);
        assert_eq!(
            steps[0],
            Step {
                phase: TouchPhase::Begin,
                x: 0.5,
                y: 0.95,
                edge: EDGE_BOTTOM
            }
        );
        assert!(steps[1..11].iter().all(|s| s.phase == TouchPhase::Move));
        assert!(steps.iter().all(|s| s.edge == EDGE_BOTTOM && s.x == 0.5));
        assert!((steps[1].y - 0.89).abs() < 1e-9);
        assert!((steps[10].y - 0.35).abs() < 1e-9);
        assert_eq!(steps[11].phase, TouchPhase::End);
        assert!((steps[11].y - 0.35).abs() < 1e-9);
        assert!(steps.windows(2).all(|w| w[1].y <= w[0].y), "always upwards");
    }

    #[test]
    fn home_edges_follow_the_orientation() {
        let edge = |o| swipe_home_steps(o)[0].edge;
        assert_eq!(edge(Some(1)), EDGE_BOTTOM);
        assert_eq!(edge(Some(2)), EDGE_TOP);
        assert_eq!(edge(Some(3)), EDGE_RIGHT);
        assert_eq!(edge(Some(4)), EDGE_LEFT);
        let right = swipe_home_steps(Some(3));
        assert_eq!((right[0].x, right[0].y), (0.95, 0.5));
        assert!((right[11].x - 0.35).abs() < 1e-9);
        let left = swipe_home_steps(Some(4));
        assert_eq!((left[0].x, left[0].y), (0.05, 0.5));
        assert!((left[11].x - 0.65).abs() < 1e-9);
        let top = swipe_home_steps(Some(2));
        assert_eq!((top[0].x, top[0].y), (0.5, 0.05));
        // The contract's edge numbers are Indigo's.
        use crate::contract::TouchPoint;
        assert_eq!(u32::from(TouchPoint::EDGE_BOTTOM), EDGE_BOTTOM);
        assert_eq!(u32::from(TouchPoint::EDGE_LEFT), EDGE_LEFT);
        assert_eq!(u32::from(TouchPoint::EDGE_TOP), EDGE_TOP);
        assert_eq!(u32::from(TouchPoint::EDGE_RIGHT), EDGE_RIGHT);
    }

    #[test]
    fn points_outside_the_screen_are_refused() {
        assert!(check_point(0.0, 1.0).is_ok());
        assert!(check_point(-0.01, 0.5).is_err());
        assert!(check_point(0.5, f64::NAN).is_err());
    }
}
