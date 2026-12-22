//! Keyboard input under Xcode 27's Device Hub (F1, task.md "Device Hub").
//!
//! Ported to Rust from serve-sim 0.1.47's
//! `Sources/SimNative/DeviceHubKeyboardBridge.swift` and
//! `Sources/SimNativeSupport/DeviceHubKeyboardRouting.swift`
//! (https://github.com/EvanBacon/serve-sim, Copyright 2026 Evan Bacon,
//! Apache-2.0); modified: no AppKit (Device Hub's processes are found by
//! their executable path), SOCode's environment switch, a [`HubSystem`] seam
//! so the routing runs in tests, and the reason kept for the app instead of
//! printed.
//!
//! While Device Hub holds a simulator's input, the guest ignores Indigo
//! keyboard messages; Device Hub forwards ordinary macOS key events that
//! reach its process to the simulator its focused window shows. So a key
//! goes there with `CGEventPostToPid`, but only after Accessibility shows
//! exactly one visible, focused, standard Device Hub window titled
//! `"<device> – <runtime>"` (a key posted to the process lands in whatever
//! window is focused, and simulator names are not unique). The route stays
//! latched until every key it pressed is up, so one chord never splits
//! between Device Hub and Indigo; a key-up whose key-down went through
//! Indigo stays on Indigo; anything that fails falls back to Indigo.
//!
//! Posting events and reading another app's windows need the macOS
//! Accessibility permission (`CGPreflightPostEventAccess`). TCC charges it
//! to the responsible process: the helper is spawned by SOCode, so it is
//! SOCode's permission (open question 10).

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

/// Device Hub's bundle identifier.
pub const BUNDLE_ID: &str = "com.apple.dt.Devices";
/// The first Xcode with Device Hub.
pub const MIN_XCODE_MAJOR: u32 = 27;
/// `1` turns the route off (only `1`: `0` or `false` leave it on).
pub const ENV_DISABLE: &str = "SOCODE_DISABLE_DEVICE_HUB_KEYBOARD";

/// Whether the environment turns the route off.
pub fn disabled_by(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Device Hub's window title for a simulator: `"<device> – <runtime>"`
/// (an en dash), e.g. `"iPhone 17 Pro – iOS 27.0"`.
pub fn window_title(device_name: &str, runtime_name: &str) -> String {
    format!("{device_name} \u{2013} {runtime_name}")
}

/// Xcode's major version from its `CFBundleShortVersionString` ("27.2"),
/// else its `DTXcode` ("2720"); 0 when neither reads.
pub fn xcode_major(short_version: Option<&str>, dtxcode: Option<&str>) -> u32 {
    if let Some(major) = short_version
        .and_then(|v| v.trim().split('.').next())
        .and_then(|m| m.parse().ok())
    {
        return major;
    }
    dtxcode
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map_or(0, |v| v / 100)
}

/// The `DeviceHub.app` of the Xcode whose developer directory is
/// `developer_dir` (`…/Xcode.app/Contents/Developer`).
pub fn device_hub_app(developer_dir: &Path) -> Option<PathBuf> {
    let contents = developer_dir.parent()?;
    Some(contents.join("Applications").join("DeviceHub.app"))
}

// ---------------------------------------------------------------------------
// Keys

/// USB HID keyboard usage (page 0x07) to macOS virtual key code
/// (`DeviceHubKeyboardRouting.swift:107-146`).
pub fn mac_key_code(usage: u32) -> Option<u16> {
    const LETTERS: [u16; 26] = [
        0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16,
        6,
    ];
    const DIGITS: [u16; 10] = [18, 19, 20, 21, 23, 22, 26, 28, 25, 29];
    const EDITING: [u16; 18] = [
        36, 53, 51, 48, 49, 27, 24, 33, 30, 42, 42, 41, 39, 50, 43, 47, 44, 57,
    ];
    const FUNCTION: [u16; 15] = [
        122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113,
    ];
    const NAVIGATION: [u16; 10] = [114, 115, 116, 117, 119, 121, 124, 123, 125, 126];
    const KEYPAD: [u16; 17] = [
        71, 75, 67, 78, 69, 76, 83, 84, 85, 86, 87, 88, 89, 91, 92, 82, 65,
    ];
    const MODIFIERS: [u16; 8] = [59, 56, 58, 55, 62, 60, 61, 54];
    let at = |table: &[u16], first: u32| table.get((usage - first) as usize).copied();
    match usage {
        0x04..=0x1D => at(&LETTERS, 0x04),
        0x1E..=0x27 => at(&DIGITS, 0x1E),
        0x28..=0x39 => at(&EDITING, 0x28),
        0x3A..=0x48 => at(&FUNCTION, 0x3A),
        0x49..=0x52 => at(&NAVIGATION, 0x49),
        0x53..=0x63 => at(&KEYPAD, 0x53),
        0x64 => Some(10),
        0x67 => Some(81),
        0x7F => Some(74),
        0x80 => Some(72),
        0x81 => Some(73),
        0xE0..=0xE7 => at(&MODIFIERS, 0xE0),
        _ => None,
    }
}

/// `CGEventFlags` bits of the modifiers.
pub const FLAG_SHIFT: u64 = 0x0002_0000;
pub const FLAG_CONTROL: u64 = 0x0004_0000;
pub const FLAG_OPTION: u64 = 0x0008_0000;
pub const FLAG_COMMAND: u64 = 0x0010_0000;

/// The modifier flag of a modifier usage (left or right), else 0.
pub fn modifier_flag(usage: u32) -> u64 {
    match usage {
        0xE0 | 0xE4 => FLAG_CONTROL,
        0xE1 | 0xE5 => FLAG_SHIFT,
        0xE2 | 0xE6 => FLAG_OPTION,
        0xE3 | 0xE7 => FLAG_COMMAND,
        _ => 0,
    }
}

/// The flags of every modifier held among `usages`.
pub fn event_flags<'a>(usages: impl IntoIterator<Item = &'a u32>) -> u64 {
    usages
        .into_iter()
        .fold(0, |flags, u| flags | modifier_flag(*u))
}

// ---------------------------------------------------------------------------
// Choosing the window

/// One Device Hub window, as Accessibility shows it, key window first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubWindow {
    pub pid: i32,
    /// Identity within one snapshot.
    pub number: u32,
    pub title: String,
    pub layer: i32,
    pub on_screen: bool,
}

impl HubWindow {
    pub fn new(pid: i32, number: u32, title: &str) -> Self {
        HubWindow {
            pid,
            number,
            title: title.to_string(),
            layer: 0,
            on_screen: true,
        }
    }
}

/// Why no Device Hub window takes the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteFailure {
    NoEligibleWindows,
    TargetNotFound,
    Ambiguous(usize),
    TargetNotFocused(String),
}

impl fmt::Display for RouteFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RouteFailure::NoEligibleWindows => {
                write!(f, "Device Hub has no visible simulator window")
            }
            RouteFailure::TargetNotFound => {
                write!(f, "the simulator's Device Hub window is not visible")
            }
            RouteFailure::Ambiguous(count) => {
                write!(f, "the simulator's name matches {count} Device Hub windows")
            }
            RouteFailure::TargetNotFocused(focused) => write!(
                f,
                "another Device Hub window has keyboard focus ({focused})"
            ),
        }
    }
}

/// The window a key may go to: of `pid`, on screen, layer 0, titled; the
/// first of them is the focused one; exactly one must carry `title`
/// exactly (no prefix match: a longer simulator name must not win), and it
/// must be the focused one.
pub fn route(windows: &[HubWindow], pid: i32, title: &str) -> Result<HubWindow, RouteFailure> {
    let eligible: Vec<&HubWindow> = windows
        .iter()
        .filter(|w| w.pid == pid && w.layer == 0 && w.on_screen && !w.title.trim().is_empty())
        .collect();
    let focused = eligible.first().ok_or(RouteFailure::NoEligibleWindows)?;
    let matches: Vec<&&HubWindow> = eligible.iter().filter(|w| w.title == title).collect();
    match matches.as_slice() {
        [] => Err(RouteFailure::TargetNotFound),
        [one] if one.number == focused.number => Ok((**one).clone()),
        [_] => Err(RouteFailure::TargetNotFocused(focused.title.clone())),
        many => Err(RouteFailure::Ambiguous(many.len())),
    }
}

// ---------------------------------------------------------------------------
// The route

/// What the route needs from macOS; tests give their own.
pub trait HubSystem {
    /// `CGPreflightPostEventAccess`: the Accessibility permission.
    fn post_access(&self) -> bool;
    /// Pids of the running Device Hubs of the selected Xcode.
    fn device_hubs(&self) -> Vec<i32>;
    /// The process's visible standard windows, focused first; empty when
    /// Accessibility cannot read them all (a partial snapshot could make
    /// another window look focused).
    fn windows(&self, pid: i32) -> Vec<HubWindow>;
    /// Posts one key event to the process; false when it could not.
    fn post(&self, pid: i32, key_code: u16, down: bool, flags: u64) -> bool;
}

/// The keyboard route of one simulator.
pub struct DeviceHubKeyboard<S: HubSystem> {
    system: S,
    title: String,
    /// The Device Hub the current key sequence goes to.
    active: Option<i32>,
    /// Usages pressed through Device Hub.
    pressed: BTreeSet<u32>,
    unavailable: Option<String>,
}

impl<S: HubSystem> DeviceHubKeyboard<S> {
    pub fn new(system: S, device_name: &str, runtime_name: &str) -> Self {
        DeviceHubKeyboard {
            system,
            title: window_title(device_name, runtime_name),
            active: None,
            pressed: BTreeSet::new(),
            unavailable: None,
        }
    }

    /// The window title keys must find.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Why the last key did not go through Device Hub, if it did not.
    pub fn unavailable(&self) -> Option<&str> {
        self.unavailable.as_deref()
    }

    /// Usages pressed through Device Hub now.
    pub fn pressed(&self) -> impl Iterator<Item = u32> + '_ {
        self.pressed.iter().copied()
    }

    fn fail(&mut self, reason: impl Into<String>) -> bool {
        self.unavailable = Some(reason.into());
        false
    }

    fn reset(&mut self) {
        self.active = None;
        self.pressed.clear();
    }

    fn running(&self, pid: i32) -> bool {
        self.system.device_hubs().contains(&pid)
    }

    fn resolve(&mut self) -> Option<i32> {
        let hubs = self.system.device_hubs();
        let pid = match hubs.as_slice() {
            [pid] => *pid,
            [] => {
                self.fail("Device Hub of the selected Xcode is not running");
                return None;
            }
            _ => {
                self.fail("several Device Hub processes are running");
                return None;
            }
        };
        match route(&self.system.windows(pid), pid, &self.title) {
            Ok(_) => Some(pid),
            Err(failure) => {
                self.fail(failure.to_string());
                None
            }
        }
    }

    /// Sends one key through Device Hub. True only when it went that way;
    /// false means the caller sends it through Indigo.
    pub fn send(&mut self, down: bool, usage: u32) -> bool {
        let Some(key_code) = mac_key_code(usage) else {
            return false;
        };
        if !self.system.post_access() {
            return self.fail(
                "SOCode has no Accessibility permission (System Settings > Privacy & Security > Accessibility)",
            );
        }
        let pid = if down {
            match self.active {
                Some(pid) if self.running(pid) => pid,
                Some(_) => {
                    self.reset();
                    return self.fail("Device Hub quit during a key sequence");
                }
                None => match self.resolve() {
                    Some(pid) => {
                        self.active = Some(pid);
                        pid
                    }
                    None => return false,
                },
            }
        } else {
            // A key-up whose key-down went through Indigo stays there.
            let Some(pid) = self.active.filter(|_| self.pressed.contains(&usage)) else {
                return false;
            };
            if !self.running(pid) {
                self.reset();
                return self.fail("Device Hub quit during a key sequence");
            }
            pid
        };
        let mut next = self.pressed.clone();
        if down {
            next.insert(usage);
        } else {
            next.remove(&usage);
        }
        if !self.system.post(pid, key_code, down, event_flags(&next)) {
            if self.pressed.is_empty() {
                self.reset();
            }
            return self.fail("CoreGraphics could not post a keyboard event");
        }
        self.pressed = next;
        self.unavailable = None;
        if self.pressed.is_empty() {
            self.reset();
        }
        true
    }
}

// ---------------------------------------------------------------------------
// macOS

#[cfg(target_os = "macos")]
pub use mac::{post_event_access, request_post_event_access, MacSystem};

#[cfg(target_os = "macos")]
mod mac {
    use super::{HubSystem, HubWindow};
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    type CFTypeRef = *const c_void;

    const UTF8: u32 = 0x0800_0100;
    const HID_SYSTEM_STATE: i32 = 1;
    const AX_SUCCESS: i32 = 0;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: CFTypeRef);
        fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
        fn CFGetTypeID(value: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFArrayGetTypeID() -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(value: CFTypeRef) -> u8;
        fn CFArrayGetCount(array: CFTypeRef) -> isize;
        fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
        fn CFStringCreateWithBytes(
            alloc: CFTypeRef,
            bytes: *const u8,
            len: isize,
            encoding: u32,
            external: u8,
        ) -> CFTypeRef;
        fn CFStringGetLength(value: CFTypeRef) -> isize;
        fn CFStringGetMaximumSizeForEncoding(len: isize, encoding: u32) -> isize;
        fn CFStringGetCString(value: CFTypeRef, buffer: *mut u8, size: isize, encoding: u32) -> u8;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
        fn AXUIElementCopyAttributeValue(
            element: CFTypeRef,
            attribute: CFTypeRef,
            value: *mut CFTypeRef,
        ) -> i32;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightPostEventAccess() -> bool;
        fn CGRequestPostEventAccess() -> bool;
        fn CGEventSourceCreate(state: i32) -> CFTypeRef;
        fn CGEventCreateKeyboardEvent(source: CFTypeRef, key: u16, down: bool) -> CFTypeRef;
        fn CGEventSetFlags(event: CFTypeRef, flags: u64);
        fn CGEventPostToPid(pid: i32, event: CFTypeRef);
    }

    /// Whether this process (or its responsible app) may post events: the
    /// Accessibility permission.
    pub fn post_event_access() -> bool {
        // SAFETY: no arguments.
        unsafe { CGPreflightPostEventAccess() }
    }

    /// Asks macOS for the permission: the first time it shows the system's
    /// prompt and lists the app under Privacy & Security > Accessibility.
    pub fn request_post_event_access() -> bool {
        // SAFETY: no arguments.
        unsafe { CGRequestPostEventAccess() }
    }

    /// An owned Core Foundation object.
    struct Owned(CFTypeRef);

    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: an object this code created or copied (+1).
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn cf_string(text: &str) -> Owned {
        // SAFETY: a UTF-8 buffer of the given length.
        Owned(unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                text.as_ptr(),
                text.len() as isize,
                UTF8,
                0,
            )
        })
    }

    fn rust_string(value: CFTypeRef) -> Option<String> {
        // SAFETY: `value` is a live CF object; the buffer has the size given.
        unsafe {
            if value.is_null() || CFGetTypeID(value) != CFStringGetTypeID() {
                return None;
            }
            let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(value), UTF8) + 1;
            let mut buffer = vec![0u8; size.max(1) as usize];
            if CFStringGetCString(value, buffer.as_mut_ptr(), size, UTF8) == 0 {
                return None;
            }
            let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
            buffer.truncate(end);
            String::from_utf8(buffer).ok()
        }
    }

    fn attribute(element: CFTypeRef, name: &str) -> Option<Owned> {
        let name = cf_string(name);
        let mut value: CFTypeRef = std::ptr::null();
        // SAFETY: a live AX element and attribute name; the value is +1.
        let error = unsafe { AXUIElementCopyAttributeValue(element, name.0, &mut value) };
        (error == AX_SUCCESS && !value.is_null()).then(|| Owned(value))
    }

    fn string_attribute(element: CFTypeRef, name: &str) -> Option<String> {
        rust_string(attribute(element, name)?.0)
    }

    fn bool_attribute(element: CFTypeRef, name: &str) -> Option<bool> {
        let value = attribute(element, name)?;
        // SAFETY: a live CF object.
        unsafe {
            (CFGetTypeID(value.0) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(value.0) != 0)
        }
    }

    /// `Some(true)` for a visible standard window, `None` when unreadable.
    fn visible_standard(window: CFTypeRef) -> Option<bool> {
        let role = string_attribute(window, "AXRole")?;
        let subrole = string_attribute(window, "AXSubrole")?;
        let minimized = bool_attribute(window, "AXMinimized")?;
        Some(role == "AXWindow" && subrole == "AXStandardWindow" && !minimized)
    }

    /// The running Device Hubs of one Xcode, found by their executable
    /// inside `<DeviceHub.app>/Contents/MacOS/`.
    pub struct MacSystem {
        executables: PathBuf,
    }

    impl MacSystem {
        pub fn new(device_hub_app: &Path) -> Self {
            let app = device_hub_app
                .canonicalize()
                .unwrap_or_else(|_| device_hub_app.to_path_buf());
            MacSystem {
                executables: app.join("Contents").join("MacOS"),
            }
        }
    }

    fn pid_path(pid: i32) -> Option<PathBuf> {
        let mut buffer = vec![0u8; 4 * 1024];
        // SAFETY: a buffer of the size given.
        let len =
            unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
        (len > 0).then(|| PathBuf::from(String::from_utf8_lossy(&buffer[..len as usize]).as_ref()))
    }

    fn all_pids() -> Vec<i32> {
        let mut pids = vec![0i32; 8192];
        // SAFETY: a buffer of the byte size given.
        let count = unsafe {
            libc::proc_listallpids(
                pids.as_mut_ptr().cast(),
                (pids.len() * std::mem::size_of::<i32>()) as i32,
            )
        };
        pids.truncate(count.max(0) as usize);
        pids.retain(|pid| *pid > 0);
        pids
    }

    impl HubSystem for MacSystem {
        fn post_access(&self) -> bool {
            post_event_access()
        }

        fn device_hubs(&self) -> Vec<i32> {
            all_pids()
                .into_iter()
                .filter(|pid| {
                    pid_path(*pid).is_some_and(|path| {
                        path.canonicalize().unwrap_or(path).parent() == Some(&self.executables)
                    })
                })
                .collect()
        }

        fn windows(&self, pid: i32) -> Vec<HubWindow> {
            // SAFETY: AX elements are +1 and released by `Owned`; array
            // items are borrowed from their live array.
            unsafe {
                let app = Owned(AXUIElementCreateApplication(pid));
                let Some(windows) = attribute(app.0, "AXWindows") else {
                    return Vec::new();
                };
                let Some(focused) = attribute(app.0, "AXFocusedWindow") else {
                    return Vec::new();
                };
                if CFGetTypeID(windows.0) != CFArrayGetTypeID() {
                    return Vec::new();
                }
                let all: Vec<CFTypeRef> = (0..CFArrayGetCount(windows.0))
                    .map(|i| CFArrayGetValueAtIndex(windows.0, i))
                    .collect();
                if !all.iter().any(|w| CFEqual(*w, focused.0) != 0)
                    || visible_standard(focused.0) != Some(true)
                {
                    return Vec::new();
                }
                let ordered = std::iter::once(focused.0)
                    .chain(all.into_iter().filter(|w| CFEqual(*w, focused.0) == 0));
                let mut snapshot = Vec::new();
                for (index, window) in ordered.enumerate() {
                    let (Some(visible), Some(title)) = (
                        visible_standard(window),
                        string_attribute(window, "AXTitle"),
                    ) else {
                        return Vec::new();
                    };
                    if visible {
                        snapshot.push(HubWindow::new(pid, index as u32 + 1, &title));
                    }
                }
                snapshot
            }
        }

        fn post(&self, pid: i32, key_code: u16, down: bool, flags: u64) -> bool {
            // SAFETY: CG objects created here and released by `Owned`.
            unsafe {
                let source = Owned(CGEventSourceCreate(HID_SYSTEM_STATE));
                if source.0.is_null() {
                    return false;
                }
                let event = Owned(CGEventCreateKeyboardEvent(source.0, key_code, down));
                if event.0.is_null() {
                    return false;
                }
                CGEventSetFlags(event.0, flags);
                CGEventPostToPid(pid, event.0);
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const PID: i32 = 4242;

    /// A Device Hub with windows and a log of posted keys.
    #[derive(Default)]
    struct FakeHub {
        access: bool,
        hubs: RefCell<Vec<i32>>,
        windows: RefCell<Vec<HubWindow>>,
        posted: RefCell<Vec<(i32, u16, bool, u64)>>,
        fail_post: bool,
    }

    impl HubSystem for &FakeHub {
        fn post_access(&self) -> bool {
            self.access
        }
        fn device_hubs(&self) -> Vec<i32> {
            self.hubs.borrow().clone()
        }
        fn windows(&self, pid: i32) -> Vec<HubWindow> {
            let windows = self.windows.borrow();
            windows.iter().filter(|w| w.pid == pid).cloned().collect()
        }
        fn post(&self, pid: i32, key: u16, down: bool, flags: u64) -> bool {
            if self.fail_post {
                return false;
            }
            self.posted.borrow_mut().push((pid, key, down, flags));
            true
        }
    }

    fn hub_with(titles: &[&str]) -> FakeHub {
        FakeHub {
            access: true,
            hubs: RefCell::new(vec![PID]),
            windows: RefCell::new(
                titles
                    .iter()
                    .enumerate()
                    .map(|(i, t)| HubWindow::new(PID, i as u32 + 1, t))
                    .collect(),
            ),
            ..FakeHub::default()
        }
    }

    const TITLE: &str = "iPhone 17 Pro \u{2013} iOS 27.0";

    // Ported from serve-sim's DeviceHubKeyboardRoutingTests.swift.

    #[test]
    fn the_focused_exact_title_is_chosen() {
        let windows = vec![
            HubWindow::new(PID, 1, TITLE),
            HubWindow::new(PID, 2, "iPad Air \u{2013} iOS 27.0"),
        ];
        assert_eq!(route(&windows, PID, TITLE).unwrap().number, 1);
    }

    #[test]
    fn a_longer_name_is_no_match() {
        let windows = vec![HubWindow::new(
            PID,
            1,
            "iPhone 17 Pro Max \u{2013} iOS 27.0",
        )];
        assert_eq!(
            route(&windows, PID, TITLE),
            Err(RouteFailure::TargetNotFound)
        );
    }

    #[test]
    fn duplicates_and_unfocused_targets_are_refused() {
        let twice = vec![HubWindow::new(PID, 1, TITLE), HubWindow::new(PID, 2, TITLE)];
        assert_eq!(route(&twice, PID, TITLE), Err(RouteFailure::Ambiguous(2)));
        let behind = vec![
            HubWindow::new(PID, 1, "iPad Air \u{2013} iOS 27.0"),
            HubWindow::new(PID, 2, TITLE),
        ];
        assert_eq!(
            route(&behind, PID, TITLE),
            Err(RouteFailure::TargetNotFocused(
                "iPad Air \u{2013} iOS 27.0".into()
            ))
        );
    }

    #[test]
    fn only_visible_titled_windows_of_the_process_count() {
        let mut hidden = HubWindow::new(PID, 1, TITLE);
        hidden.on_screen = false;
        let mut floating = HubWindow::new(PID, 2, TITLE);
        floating.layer = 3;
        let other = HubWindow::new(7, 3, TITLE);
        let blank = HubWindow::new(PID, 4, "  ");
        assert_eq!(
            route(&[hidden, floating, other, blank], PID, TITLE),
            Err(RouteFailure::NoEligibleWindows)
        );
        assert_eq!(route(&[], PID, TITLE), Err(RouteFailure::NoEligibleWindows));
    }

    #[test]
    fn key_codes_and_flags_follow_serve_sim() {
        assert_eq!(mac_key_code(0x04), Some(0)); // a
        assert_eq!(mac_key_code(0x1D), Some(6)); // z
        assert_eq!(mac_key_code(0x1E), Some(18)); // 1
        assert_eq!(mac_key_code(0x27), Some(29)); // 0
        assert_eq!(mac_key_code(0x28), Some(36)); // Return
        assert_eq!(mac_key_code(0x2A), Some(51)); // Backspace
        assert_eq!(mac_key_code(0x2C), Some(49)); // Space
        assert_eq!(mac_key_code(0x31), Some(42));
        assert_eq!(mac_key_code(0x32), Some(42));
        assert_eq!(mac_key_code(0x39), Some(57)); // Caps Lock
        assert_eq!(mac_key_code(0x3A), Some(122)); // F1
        assert_eq!(mac_key_code(0x45), Some(111)); // F12
        assert_eq!(mac_key_code(0x48), Some(113));
        assert_eq!(mac_key_code(0x4F), Some(124)); // Right
        assert_eq!(mac_key_code(0x52), Some(126)); // Up
        assert_eq!(mac_key_code(0x53), Some(71));
        assert_eq!(mac_key_code(0x63), Some(65));
        assert_eq!(mac_key_code(0x64), Some(10));
        assert_eq!(mac_key_code(0x67), Some(81));
        assert_eq!(mac_key_code(0x7F), Some(74));
        assert_eq!(mac_key_code(0x81), Some(73));
        assert_eq!(mac_key_code(0xE0), Some(59));
        assert_eq!(mac_key_code(0xE3), Some(55)); // Command
        assert_eq!(mac_key_code(0xE7), Some(54));
        for unmapped in [0x00, 0x03, 0x65, 0x66, 0x68, 0x7E, 0x82, 0xDF, 0xE8] {
            assert_eq!(mac_key_code(unmapped), None, "{unmapped:#x}");
        }
        assert_eq!(event_flags(&[0xE1, 0x04]), FLAG_SHIFT);
        assert_eq!(event_flags(&[0xE3, 0xE5, 0xE6, 0xE4]), {
            FLAG_COMMAND | FLAG_SHIFT | FLAG_OPTION | FLAG_CONTROL
        });
    }

    #[test]
    fn titles_versions_and_the_switch() {
        assert_eq!(window_title("iPhone 17 Pro", "iOS 27.0"), TITLE);
        assert_eq!(xcode_major(Some("27.2"), None), 27);
        assert_eq!(xcode_major(Some("26"), Some("2720")), 26);
        assert_eq!(xcode_major(None, Some("2720")), 27);
        assert_eq!(xcode_major(Some("beta"), None), 0);
        assert!(disabled_by(Some("1")));
        assert!(!disabled_by(Some("0")) && !disabled_by(Some("false")) && !disabled_by(None));
        assert_eq!(
            device_hub_app(Path::new("/Applications/Xcode.app/Contents/Developer")),
            Some(PathBuf::from(
                "/Applications/Xcode.app/Contents/Applications/DeviceHub.app"
            ))
        );
    }

    #[test]
    fn a_chord_goes_through_device_hub_with_its_modifiers() {
        let hub = hub_with(&[TITLE]);
        let mut route = DeviceHubKeyboard::new(&hub, "iPhone 17 Pro", "iOS 27.0");
        assert!(route.send(true, 0xE3)); // Command down
        assert!(route.send(true, 0x19)); // v down
        assert!(route.send(false, 0x19));
        assert!(route.send(false, 0xE3));
        assert_eq!(
            *hub.posted.borrow(),
            vec![
                (PID, 55, true, FLAG_COMMAND),
                (PID, 9, true, FLAG_COMMAND),
                (PID, 9, false, FLAG_COMMAND),
                (PID, 55, false, 0),
            ]
        );
        assert_eq!(route.unavailable(), None);
        assert_eq!(route.pressed().count(), 0);
    }

    #[test]
    fn without_permission_or_window_keys_stay_on_indigo() {
        let mut hub = hub_with(&[TITLE]);
        hub.access = false;
        let mut route = DeviceHubKeyboard::new(&hub, "iPhone 17 Pro", "iOS 27.0");
        assert!(!route.send(true, 0x04));
        assert!(route.unavailable().unwrap().contains("Accessibility"));

        let hub = hub_with(&["iPad Air \u{2013} iOS 27.0"]);
        let mut route = DeviceHubKeyboard::new(&hub, "iPhone 17 Pro", "iOS 27.0");
        assert!(!route.send(true, 0x04));
        assert_eq!(
            route.unavailable(),
            Some("the simulator's Device Hub window is not visible")
        );

        let hub = hub_with(&[TITLE]);
        hub.hubs.borrow_mut().clear();
        let mut route = DeviceHubKeyboard::new(&hub, "iPhone 17 Pro", "iOS 27.0");
        assert!(!route.send(true, 0x04));
        assert!(route.unavailable().unwrap().contains("not running"));
        hub.hubs.borrow_mut().extend([PID, PID + 1]);
        assert!(!route.send(true, 0x04));
        assert!(route.unavailable().unwrap().contains("several"));
        // Unmapped usages never take the route.
        let hub = hub_with(&[TITLE]);
        let mut route = DeviceHubKeyboard::new(&hub, "iPhone 17 Pro", "iOS 27.0");
        assert!(!route.send(true, 0x65));
        assert!(hub.posted.borrow().is_empty());
    }

    #[test]
    fn the_route_stays_latched_until_every_key_is_up() {
        let hub = hub_with(&[TITLE]);
        let mut route = DeviceHubKeyboard::new(&hub, "iPhone 17 Pro", "iOS 27.0");
        assert!(route.send(true, 0xE1)); // Shift
                                         // The window loses focus mid-chord: the chord still finishes there.
        hub.windows
            .borrow_mut()
            .insert(0, HubWindow::new(PID, 9, "iPad Air \u{2013} iOS 27.0"));
        assert!(route.send(true, 0x04));
        assert!(route.send(false, 0x04));
        assert!(route.send(false, 0xE1));
        // The next sequence resolves again and fails on the new focus.
        assert!(!route.send(true, 0x05));
        assert!(route.unavailable().unwrap().contains("iPad Air"));
    }

    #[test]
    fn an_up_whose_down_used_indigo_stays_on_indigo() {
        let hub = hub_with(&["iPad Air \u{2013} iOS 27.0"]);
        let mut route = DeviceHubKeyboard::new(&hub, "iPhone 17 Pro", "iOS 27.0");
        assert!(!route.send(true, 0x04)); // went through Indigo
                                          // The right window comes to the front before the key-up.
        hub.windows
            .borrow_mut()
            .insert(0, HubWindow::new(PID, 5, TITLE));
        assert!(!route.send(false, 0x04));
        assert!(hub.posted.borrow().is_empty());
    }

    #[test]
    fn device_hub_quitting_mid_sequence_resets_the_route() {
        let hub = hub_with(&[TITLE]);
        let mut route = DeviceHubKeyboard::new(&hub, "iPhone 17 Pro", "iOS 27.0");
        assert!(route.send(true, 0xE1));
        hub.hubs.borrow_mut().clear();
        assert!(!route.send(true, 0x04));
        assert_eq!(
            route.unavailable(),
            Some("Device Hub quit during a key sequence")
        );
        assert_eq!(route.pressed().count(), 0);
        // The release of the Shift pressed before goes through Indigo.
        assert!(!route.send(false, 0xE1));
    }

    #[test]
    fn a_failed_post_falls_back() {
        let mut hub = hub_with(&[TITLE]);
        hub.fail_post = true;
        let mut route = DeviceHubKeyboard::new(&hub, "iPhone 17 Pro", "iOS 27.0");
        assert!(!route.send(true, 0x04));
        assert!(route.unavailable().unwrap().contains("CoreGraphics"));
        assert_eq!(route.pressed().count(), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_mac_system_finds_no_device_hub_in_a_missing_xcode() {
        let system = MacSystem::new(Path::new(
            "/nonexistent/Xcode.app/Contents/Applications/DeviceHub.app",
        ));
        assert!(system.device_hubs().is_empty());
        // Our own process has no Accessibility windows to read.
        assert!(system.windows(std::process::id() as i32).is_empty());
    }
}
