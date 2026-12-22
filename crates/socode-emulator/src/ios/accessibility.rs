//! The simulator's accessibility tree through `AXPTranslator`, in the
//! helper (D8, D22).
//!
//! Ported from serve-sim 0.1.47 `Sources/SimNative/AccessibilityBridge.swift`
//! (Apache-2.0, github.com/EvanBacon/serve-sim), itself ported from idb's
//! `FBSimulatorAccessibilityCommands.m` (MIT, Copyright (c) Meta Platforms,
//! Inc. and affiliates); modified for SOCode: the token delegate is a class
//! built at run time with `define_class!`, its bridge block is an
//! autoreleased `RcBlock` with its type signature, the device's answer
//! arrives on a serial queue other than the walking thread and is awaited
//! for at most 5 s, every private selector is checked before it is called,
//! and the walk returns raw nodes in points that the app normalizes
//! ([`crate::ax`]).
//!
//! How it works: `AXPTranslator` turns the guest's accessibility objects
//! into `AXPMacPlatformElement`s (AppKit `NSAccessibilityElement`s) whose
//! properties fault in lazily. Each fault asks the delegate for a block
//! that carries one request to the device
//! (`-[SimDevice sendAccessibilityRequestAsync:completionQueue:completionHandler:]`)
//! and waits for the answer. Requests carry a token so one translator can
//! serve several devices.

use super::objc::{self, send, ApiError};
use crate::ax::{RawAxNode, Rect};
use block2::{ManualBlockEncoding, RcBlock};
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
use objc2::{define_class, msg_send, AnyThread};
use objc2_core_foundation::{CGPoint, CGRect};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_void, CStr};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

const APPKIT: &CStr = c"/System/Library/Frameworks/AppKit.framework/AppKit";
const AX_TRANSLATION: &CStr = c"/System/Library/PrivateFrameworks/AccessibilityPlatformTranslation.framework/AccessibilityPlatformTranslation";

/// Elements one walk reads at most (the app's budget is the same).
pub const MAX_ELEMENTS: usize = 500;
const MAX_DEPTH: usize = 80;
/// Grid discovery: a probe every 32 points, at most 600 probes.
const GRID_STEP: f64 = 32.0;
const GRID_PROBES: usize = 600;
/// An element at least this long is a container even without children.
const CONTAINER_SIZE: f64 = 250.0;
/// How long one request waits for the device (task.md: AX request 5 s).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Loads AppKit and AccessibilityPlatformTranslation (in the dyld shared
/// cache, no file on disk) once.
pub fn load_frameworks() -> Result<(), ApiError> {
    static LOADED: OnceLock<Result<(), ApiError>> = OnceLock::new();
    LOADED
        .get_or_init(|| {
            for path in [APPKIT, AX_TRANSLATION] {
                // SAFETY: a NUL-terminated path.
                let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW) };
                if handle.is_null() {
                    return Err(ApiError {
                        name: path
                            .to_string_lossy()
                            .rsplit('/')
                            .next()
                            .unwrap_or("framework")
                            .to_string(),
                        detail: "could not be loaded".into(),
                    });
                }
            }
            Ok(())
        })
        .clone()
}

// ---------------------------------------------------------------------------
// The token delegate

/// A retained object that may cross threads: the device and the answers are
/// thread-safe CoreSimulator objects.
struct Shared(Retained<AnyObject>);
// SAFETY: see above.
unsafe impl Send for Shared {}
// SAFETY: see above.
unsafe impl Sync for Shared {}

/// token → device of the requests in flight.
fn tokens() -> &'static Mutex<HashMap<String, Shared>> {
    static TOKENS: OnceLock<Mutex<HashMap<String, Shared>>> = OnceLock::new();
    TOKENS.get_or_init(Mutex::default)
}

/// The queue the device answers on: never the walking thread.
fn reply_queue() -> &'static DispatchRetained<DispatchQueue> {
    struct Queue(DispatchRetained<DispatchQueue>);
    // SAFETY: dispatch queues are thread-safe.
    unsafe impl Send for Queue {}
    // SAFETY: as above.
    unsafe impl Sync for Queue {}
    static QUEUE: OnceLock<Queue> = OnceLock::new();
    &QUEUE
        .get_or_init(|| Queue(DispatchQueue::new("dev.socode.sim-helper.ax-replies", None)))
        .0
}

/// `id (^)(id request)`
struct BridgeBlockEncoding;
// SAFETY: one object argument, an object result.
unsafe impl ManualBlockEncoding for BridgeBlockEncoding {
    type Arguments = (*mut AnyObject,);
    type Return = *mut AnyObject;
    const ENCODING_CSTR: &'static CStr = c"@16@?0@8";
}

/// `void (^)(id response)`
struct CompletionBlockEncoding;
// SAFETY: one object argument, no result.
unsafe impl ManualBlockEncoding for CompletionBlockEncoding {
    type Arguments = (*mut AnyObject,);
    type Return = ();
    const ENCODING_CSTR: &'static CStr = c"v16@?0@8";
}

fn empty_response() -> *mut AnyObject {
    objc::class(c"AXPTranslatorResponse")
        .ok()
        .and_then(|class| send!(class, c"emptyResponse", "@@:", fn() -> *mut AnyObject, ()).ok())
        .unwrap_or(std::ptr::null_mut())
}

/// One request to the device, answered within [`REQUEST_TIMEOUT`] or with
/// an empty response. Returns +0 (autoreleased).
fn run_request(token: &str, request: *mut AnyObject) -> *mut AnyObject {
    let device = tokens()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(token)
        .map(|d| d.0.clone());
    let Some(device) = device else {
        return empty_response();
    };
    if request.is_null() {
        return empty_response();
    }
    let slot: Arc<(Mutex<Option<Option<Shared>>>, Condvar)> = Arc::default();
    let answer = slot.clone();
    let completion = RcBlock::with_encoding::<_, _, _, CompletionBlockEncoding>(
        move |response: *mut AnyObject| {
            // SAFETY: a +0 object (or nil) valid for the call.
            let response = unsafe { objc::retain(response) }.map(Shared);
            let (lock, ready) = &*answer;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = Some(response);
            ready.notify_all();
        },
    );
    let queue = &**reply_queue() as *const DispatchQueue as *mut AnyObject;
    let sent = send!(
        objc::ptr(&device),
        c"sendAccessibilityRequestAsync:completionQueue:completionHandler:",
        "v@:@@@?",
        fn(*mut AnyObject, *mut AnyObject, *const c_void) -> (),
        (
            request,
            queue,
            RcBlock::as_ptr(&completion) as *const c_void
        )
    );
    if sent.is_err() {
        return empty_response();
    }
    let (lock, ready) = &*slot;
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let (mut guard, _) = ready
        .wait_timeout_while(guard, REQUEST_TIMEOUT, |answer| answer.is_none())
        .unwrap_or_else(|e| e.into_inner());
    match guard.take().flatten() {
        // SAFETY: hands our +1 over as an autoreleased +0 result.
        Some(response) => unsafe { objc2::ffi::objc_autorelease(Retained::into_raw(response.0)) },
        None => empty_response(),
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this class has
    // no Drop.
    #[unsafe(super(NSObject))]
    #[name = "SOCodeSimAccessibilityTokenDelegate"]
    struct TokenDelegate;

    impl TokenDelegate {
        /// AXPTranslationTokenDelegateHelper: a block that answers one
        /// request for `token`'s device.
        #[unsafe(method(accessibilityTranslationDelegateBridgeCallbackWithToken:))]
        fn bridge_callback(&self, token: *mut AnyObject) -> *mut AnyObject {
            // SAFETY: an NSString or nil.
            let token = (!token.is_null())
                .then(|| objc::string(unsafe { &*token }))
                .flatten()
                .unwrap_or_default();
            let block = RcBlock::with_encoding::<_, _, _, BridgeBlockEncoding>(
                move |request: *mut AnyObject| -> *mut AnyObject { run_request(&token, request) },
            );
            // SAFETY: a heap block is an object; our +1 becomes the
            // caller's autoreleased +0.
            unsafe { objc2::ffi::objc_autorelease(RcBlock::into_raw(block).cast::<AnyObject>()) }
        }

        /// Simulator frames are already in screen coordinates (idb does
        /// the same).
        #[unsafe(method(accessibilityTranslationConvertPlatformFrameToSystem:withToken:))]
        fn convert_frame(&self, rect: CGRect, _token: *mut AnyObject) -> CGRect {
            rect
        }

        /// The walk only descends.
        #[unsafe(method(accessibilityTranslationRootParentWithToken:))]
        fn root_parent(&self, _token: *mut AnyObject) -> *mut AnyObject {
            std::ptr::null_mut()
        }
    }
);

impl TokenDelegate {
    fn new() -> Retained<Self> {
        // SAFETY: plain NSObject initialization of our own class.
        unsafe { msg_send![Self::alloc(), init] }
    }
}

// ---------------------------------------------------------------------------
// Walking

/// Why a walk failed.
#[derive(Debug)]
pub enum AxError {
    Api(ApiError),
    /// No frontmost application yet (SpringBoard still starting): retry.
    Unavailable(String),
}

impl From<ApiError> for AxError {
    fn from(error: ApiError) -> Self {
        AxError::Api(error)
    }
}

impl std::fmt::Display for AxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AxError::Api(error) => write!(f, "a private accessibility API is unavailable: {error}"),
            AxError::Unavailable(why) => f.write_str(why),
        }
    }
}

/// What `ax_tree` answers: the raw nodes in points and the screen (the
/// application element's frame).
#[derive(Clone, Debug, Default, Serialize)]
pub struct AxWalk {
    pub screen: Option<Rect>,
    pub nodes: Vec<RawAxNode>,
}

/// D22: the frontmost app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Frontmost {
    pub bundle_id: Option<String>,
    pub pid: Option<i32>,
}

/// `AXPTranslator` with our delegate installed.
pub struct Accessibility {
    translator: Retained<AnyObject>,
    _delegate: Retained<TokenDelegate>,
}

// SAFETY: used from the helper's accessibility thread only.
unsafe impl Send for Accessibility {}

/// Unregisters a token when the walk ends.
struct TokenGuard(String);

impl Drop for TokenGuard {
    fn drop(&mut self) {
        tokens()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

fn rect(r: CGRect) -> Rect {
    Rect {
        x: r.origin.x,
        y: r.origin.y,
        width: r.size.width,
        height: r.size.height,
    }
}

fn is_kind_of(object: *mut AnyObject, class: &CStr) -> bool {
    let Some(class) = AnyClass::get(class) else {
        return false;
    };
    send!(
        object,
        c"isKindOfClass:",
        "B@:#",
        fn(*const AnyClass) -> Bool,
        (class as *const AnyClass)
    )
    .is_ok_and(Bool::as_bool)
}

/// An NSString, an NSAttributedString's text, or another object's
/// description; `None` for nil or empty text.
fn object_text(object: *mut AnyObject) -> Option<String> {
    if object.is_null() {
        return None;
    }
    let text = if is_kind_of(object, c"NSString") {
        // SAFETY: a valid NSString.
        objc::string(unsafe { &*object })
    } else {
        let sel = if is_kind_of(object, c"NSAttributedString") {
            c"string"
        } else {
            c"description"
        };
        let string: *mut AnyObject = send!(object, sel, "@@:", fn() -> *mut AnyObject, ()).ok()?;
        // SAFETY: an NSString or nil.
        (!string.is_null())
            .then(|| objc::string(unsafe { &*string }))
            .flatten()
    };
    text.filter(|t| !t.trim().is_empty())
}

fn get_object(object: *mut AnyObject, sel: &CStr) -> *mut AnyObject {
    send!(object, sel, "@@:", fn() -> *mut AnyObject, ()).unwrap_or(std::ptr::null_mut())
}

fn get_text(object: *mut AnyObject, sel: &CStr) -> Option<String> {
    object_text(get_object(object, sel))
}

fn get_bool(object: *mut AnyObject, sel: &CStr) -> Option<bool> {
    send!(object, sel, "B@:", fn() -> Bool, ())
        .ok()
        .map(Bool::as_bool)
}

fn frame_of(element: *mut AnyObject) -> CGRect {
    send!(
        element,
        c"accessibilityFrame",
        "{CGRect}@:",
        fn() -> CGRect,
        ()
    )
    .unwrap_or_default()
}

/// Frames already read, so the grid skips points inside known leaves and
/// elements already serialized (`AccessibilityCoverage` in serve-sim).
#[derive(Default)]
struct Coverage {
    leaves: Vec<CGRect>,
    keys: HashSet<(i64, i64, i64, i64)>,
}

impl Coverage {
    fn key(r: &CGRect) -> (i64, i64, i64, i64) {
        (
            r.origin.x.round() as i64,
            r.origin.y.round() as i64,
            r.size.width.round() as i64,
            r.size.height.round() as i64,
        )
    }

    fn insert_leaf(&mut self, r: CGRect) {
        if self.keys.insert(Self::key(&r)) {
            self.leaves.push(r);
        }
    }

    fn insert_container(&mut self, r: CGRect) {
        self.keys.insert(Self::key(&r));
    }

    fn contains_rect(&self, r: &CGRect) -> bool {
        self.keys.contains(&Self::key(r))
    }

    fn contains_point(&self, p: CGPoint) -> bool {
        self.leaves.iter().any(|r| {
            p.x >= r.origin.x
                && p.x < r.origin.x + r.size.width
                && p.y >= r.origin.y
                && p.y < r.origin.y + r.size.height
        })
    }
}

struct Walker<'a> {
    token: &'a AnyObject,
    visited: HashSet<usize>,
    left: usize,
    coverage: Coverage,
}

impl Walker<'_> {
    /// Stamps the token on an element's translation (the framework makes
    /// fresh translation objects as the walk touches children).
    fn stamp(&self, element: *mut AnyObject) {
        let translation = get_object(element, c"translation");
        if !translation.is_null() {
            stamp_token(translation, self.token);
        }
    }

    fn serialize(&mut self, element: *mut AnyObject, depth: usize) -> Option<RawAxNode> {
        if element.is_null() || self.left == 0 || depth > MAX_DEPTH {
            return None;
        }
        if !self.visited.insert(element as usize) {
            return None;
        }
        self.left -= 1;
        self.stamp(element);
        let frame = frame_of(element);
        let mut node = RawAxNode {
            role: get_text(element, c"accessibilityRole").unwrap_or_default(),
            role_description: get_text(element, c"accessibilityRoleDescription"),
            label: get_text(element, c"accessibilityLabel"),
            value: get_text(element, c"accessibilityValue"),
            id: get_text(element, c"accessibilityIdentifier"),
            enabled: get_bool(element, c"isAccessibilityEnabled").filter(|e| !e),
            clickable: None,
            focused: get_bool(element, c"isAccessibilityFocused").filter(|f| *f),
            frame: rect(frame),
            children: Vec::new(),
        };
        let children = get_object(element, c"accessibilityChildren");
        if !children.is_null() {
            // SAFETY: an NSArray.
            if let Ok(children) = objc::array(unsafe { &*children }) {
                for child in children {
                    if self.left == 0 {
                        break;
                    }
                    if let Some(child) = self.serialize(objc::ptr(&child), depth + 1) {
                        node.children.push(child);
                    }
                }
            }
        }
        // Only leaves block grid probes; containers (and anything too large
        // to be one tappable element) stay probe-able, since iOS hides
        // content under childless groups (navigation and tab bars, scroll
        // views).
        if !node.children.is_empty() || frame.size.width.max(frame.size.height) >= CONTAINER_SIZE {
            self.coverage.insert_container(frame);
        } else {
            self.coverage.insert_leaf(frame);
        }
        Some(node)
    }
}

fn stamp_token(translation: *mut AnyObject, token: &AnyObject) {
    let _ = send!(
        translation,
        c"setBridgeDelegateToken:",
        "v@:@",
        fn(*mut AnyObject) -> (),
        (objc::ptr(token))
    );
}

fn new_token() -> Result<(String, Retained<AnyObject>), ApiError> {
    let uuid: *mut AnyObject = send!(
        objc::class(c"NSUUID")?,
        c"UUID",
        "@@:",
        fn() -> *mut AnyObject,
        ()
    )?;
    let text: *mut AnyObject = send!(uuid, c"UUIDString", "@@:", fn() -> *mut AnyObject, ())?;
    // SAFETY: an NSString or nil.
    let string = (!text.is_null())
        .then(|| objc::string(unsafe { &*text }))
        .flatten()
        .ok_or_else(|| ApiError::missing("-[NSUUID UUIDString]"))?;
    let token = objc::ns_string(&string).ok_or_else(|| ApiError::missing("NSString"))?;
    Ok((string, token))
}

impl Accessibility {
    /// Loads the frameworks and installs the token delegate (idempotent per
    /// process: the translator is a singleton).
    pub fn new() -> Result<Accessibility, ApiError> {
        load_frameworks()?;
        let class = objc::class(c"AXPTranslator")?;
        let translator: *mut AnyObject =
            send!(class, c"sharedInstance", "@@:", fn() -> *mut AnyObject, ())?;
        // SAFETY: a +0 singleton.
        let translator = unsafe { objc::retain(translator) }
            .ok_or_else(|| ApiError::missing("+[AXPTranslator sharedInstance]"))?;
        let delegate = TokenDelegate::new();
        let t = objc::ptr(&translator);
        send!(
            t,
            c"setBridgeTokenDelegate:",
            "v@:@",
            fn(*mut AnyObject) -> (),
            (Retained::as_ptr(&delegate) as *mut AnyObject)
        )?;
        send!(
            t,
            c"setSupportsDelegateTokens:",
            "v@:B",
            fn(Bool) -> (),
            (Bool::YES)
        )?;
        send!(
            t,
            c"setAccessibilityEnabled:",
            "v@:B",
            fn(Bool) -> (),
            (Bool::YES)
        )?;
        Ok(Accessibility {
            translator,
            _delegate: delegate,
        })
    }

    fn register(&self, device: &AnyObject) -> Result<(TokenGuard, Retained<AnyObject>), ApiError> {
        let (string, token) = new_token()?;
        // SAFETY: a valid object, retained for the map.
        let device = unsafe { objc::retain(objc::ptr(device)) }
            .ok_or_else(|| ApiError::missing("SimDevice"))?;
        tokens()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(string.clone(), Shared(device));
        Ok((TokenGuard(string), token))
    }

    fn frontmost_translation(&self, token: &AnyObject) -> Result<*mut AnyObject, AxError> {
        let translation: *mut AnyObject = send!(
            objc::ptr(&self.translator),
            c"frontmostApplicationWithDisplayId:bridgeDelegateToken:",
            "@@:I@",
            fn(u32, *mut AnyObject) -> *mut AnyObject,
            (0, objc::ptr(token))
        )?;
        if translation.is_null() {
            return Err(AxError::Unavailable(
                "The simulator has no frontmost application yet (still starting).".into(),
            ));
        }
        stamp_token(translation, token);
        Ok(translation)
    }

    fn element(&self, translation: *mut AnyObject, token: &AnyObject) -> *mut AnyObject {
        let element: *mut AnyObject = send!(
            objc::ptr(&self.translator),
            c"macPlatformElementFromTranslation:",
            "@@:@",
            fn(*mut AnyObject) -> *mut AnyObject,
            (translation)
        )
        .unwrap_or(std::ptr::null_mut());
        if !element.is_null() {
            let translation = get_object(element, c"translation");
            if !translation.is_null() {
                stamp_token(translation, token);
            }
        }
        element
    }

    /// Walks the frontmost app: the child walk to depth 80, then grid
    /// discovery for what the walk misses, at most [`MAX_ELEMENTS`] in
    /// all. Run inside an autorelease pool.
    pub fn tree(&self, device: &AnyObject, max_elements: usize) -> Result<AxWalk, AxError> {
        let (_guard, token) = self.register(device)?;
        let translation = self.frontmost_translation(&token)?;
        let root = self.element(translation, &token);
        if root.is_null() {
            return Err(AxError::Unavailable(
                "The simulator's frontmost application has no accessibility element yet.".into(),
            ));
        }
        let mut walker = Walker {
            token: &token,
            visited: HashSet::new(),
            left: max_elements.clamp(1, MAX_ELEMENTS),
            coverage: Coverage::default(),
        };
        let screen = frame_of(root);
        let mut root_node = walker.serialize(root, 0).ok_or_else(|| {
            AxError::Unavailable("The simulator's accessibility tree is empty.".into())
        })?;
        if screen.size.width > 1.0 && screen.size.height > 1.0 {
            let found = self.discover_by_grid(&mut walker, screen);
            root_node.children.extend(found);
        }
        Ok(AxWalk {
            screen: Some(rect(screen)).filter(Rect::is_usable),
            nodes: vec![root_node],
        })
    }

    /// Probes a grid across the screen for elements the child walk missed
    /// (containers that hide their children from it).
    fn discover_by_grid(&self, walker: &mut Walker<'_>, bounds: CGRect) -> Vec<RawAxNode> {
        let mut found = Vec::new();
        let mut probes = GRID_PROBES;
        let token = walker.token;
        let mut y = bounds.origin.y + GRID_STEP / 2.0;
        while y < bounds.origin.y + bounds.size.height && probes > 0 && walker.left > 0 {
            let mut x = bounds.origin.x + GRID_STEP / 2.0;
            while x < bounds.origin.x + bounds.size.width && probes > 0 && walker.left > 0 {
                let point = CGPoint { x, y };
                x += GRID_STEP;
                if walker.coverage.contains_point(point) {
                    continue;
                }
                probes -= 1;
                let translation: *mut AnyObject = send!(
                    objc::ptr(&self.translator),
                    c"objectAtPoint:displayId:bridgeDelegateToken:",
                    "@@:{CGPoint}I@",
                    fn(CGPoint, u32, *mut AnyObject) -> *mut AnyObject,
                    (point, 0, objc::ptr(token))
                )
                .unwrap_or(std::ptr::null_mut());
                if translation.is_null() {
                    continue;
                }
                stamp_token(translation, token);
                let element = self.element(translation, token);
                if element.is_null() {
                    continue;
                }
                let frame = frame_of(element);
                if walker.coverage.contains_rect(&frame) {
                    continue;
                }
                // The application itself is too coarse to help.
                if (frame.size.width - bounds.size.width).abs() < 1.0
                    && (frame.size.height - bounds.size.height).abs() < 1.0
                {
                    walker.coverage.insert_container(frame);
                    continue;
                }
                if let Some(node) = walker.serialize(element, 0) {
                    found.push(node);
                }
            }
            y += GRID_STEP;
        }
        found
    }

    /// D22: the frontmost app's pid and bundle id (the translation's pid,
    /// then the enclosing `.app`'s Info.plist).
    pub fn frontmost(&self, device: &AnyObject) -> Result<Frontmost, AxError> {
        let (_guard, token) = self.register(device)?;
        let translation = self.frontmost_translation(&token)?;
        let pid = send!(translation, c"pid", "i@:", fn() -> i32, ())
            .ok()
            .filter(|p| *p > 0);
        let bundle_id = pid.and_then(bundle_id_for_pid);
        if bundle_id.is_none() && pid.is_none() {
            return Err(AxError::Unavailable(
                "The simulator has no frontmost application yet.".into(),
            ));
        }
        Ok(Frontmost { bundle_id, pid })
    }
}

/// The bundle id of the `.app` that holds `pid`'s executable (simulator
/// apps run as host processes, so `proc_pidpath` sees the host path).
pub fn bundle_id_for_pid(pid: i32) -> Option<String> {
    let mut buffer = vec![0u8; 4 * 1024];
    // SAFETY: a buffer of the size given.
    let len = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if len <= 0 {
        return None;
    }
    let path = String::from_utf8_lossy(&buffer[..len as usize]).into_owned();
    let app = app_bundle_of(std::path::Path::new(&path))?;
    let plist = super::plist::read(&app.join("Info.plist"))?;
    plist
        .get("CFBundleIdentifier")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The nearest enclosing `.app` directory, at most eight levels up.
pub fn app_bundle_of(executable: &std::path::Path) -> Option<std::path::PathBuf> {
    executable
        .ancestors()
        .skip(1)
        .take(8)
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(std::path::Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn finds_the_enclosing_app() {
        assert_eq!(
            app_bundle_of(Path::new("/R/Applications/Preferences.app/Preferences")).unwrap(),
            Path::new("/R/Applications/Preferences.app")
        );
        assert_eq!(
            app_bundle_of(Path::new("/D/My.app/Frameworks/X.framework/X")).unwrap(),
            Path::new("/D/My.app")
        );
        assert_eq!(app_bundle_of(Path::new("/usr/bin/true")), None);
    }

    #[test]
    fn coverage_blocks_points_inside_leaves_only() {
        let mut coverage = Coverage::default();
        let leaf = CGRect::new(
            CGPoint::new(10.0, 10.0),
            objc2_core_foundation::CGSize::new(20.0, 20.0),
        );
        let container = CGRect::new(
            CGPoint::new(0.0, 0.0),
            objc2_core_foundation::CGSize::new(400.0, 400.0),
        );
        coverage.insert_leaf(leaf);
        coverage.insert_container(container);
        assert!(coverage.contains_point(CGPoint::new(15.0, 15.0)));
        assert!(!coverage.contains_point(CGPoint::new(100.0, 100.0)));
        assert!(coverage.contains_rect(&container));
        assert!(coverage.contains_rect(&CGRect::new(
            CGPoint::new(10.2, 9.8),
            objc2_core_foundation::CGSize::new(20.0, 20.4)
        )));
    }

    #[test]
    fn the_delegate_class_answers_the_translator_selectors() {
        let delegate = TokenDelegate::new();
        let object: &AnyObject = &delegate;
        for sel in [
            c"accessibilityTranslationDelegateBridgeCallbackWithToken:",
            c"accessibilityTranslationConvertPlatformFrameToSystem:withToken:",
            c"accessibilityTranslationRootParentWithToken:",
        ] {
            assert!(objc::responds(object, sel), "{sel:?}");
        }
        // The frame passes through unchanged.
        let rect = CGRect::new(
            CGPoint::new(1.0, 2.0),
            objc2_core_foundation::CGSize::new(3.0, 4.0),
        );
        let back: CGRect = send!(
            objc::ptr(object),
            c"accessibilityTranslationConvertPlatformFrameToSystem:withToken:",
            "{CGRect}@:{CGRect}@",
            fn(CGRect, *mut AnyObject) -> CGRect,
            (rect, std::ptr::null_mut())
        )
        .unwrap();
        assert_eq!(back, rect);
        // A bridge block for an unknown token answers without a device.
        objc2::rc::autoreleasepool(|_| {
            let block: *mut AnyObject = send!(
                objc::ptr(object),
                c"accessibilityTranslationDelegateBridgeCallbackWithToken:",
                "@@:@",
                fn(*mut AnyObject) -> *mut AnyObject,
                (std::ptr::null_mut())
            )
            .unwrap();
            assert!(!block.is_null());
            // SAFETY: the block we built, with this signature.
            let block = unsafe {
                &*(block as *const block2::Block<dyn Fn(*mut AnyObject) -> *mut AnyObject>)
            };
            let _ = block.call((std::ptr::null_mut(),));
        });
    }
}
