//! Loading CoreSimulator and SimulatorKit, and the `probe` report (A12).
//!
//! Ported from serve-sim 0.1.47 `Sources/SimNative/SimFrameworks.swift` and
//! `Xcode.swift` (Apache-2.0, github.com/EvanBacon/serve-sim); modified for
//! SOCode: handles are checked and `dlerror()` kept, `DEVELOPER_DIR` is
//! honoured, a developer directory without SimulatorKit (the Command Line
//! Tools) falls back to `/Applications/Xcode.app`, and every private class,
//! selector and symbol is checked before use.

use super::objc::{self, ApiError};
use objc2::runtime::{AnyObject, Sel};
use serde::Serialize;
use std::ffi::{c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub const DEFAULT_DEVELOPER_DIR: &str = "/Applications/Xcode.app/Contents/Developer";

const CORE_SIMULATOR_PATHS: [&str; 2] = [
    "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/CoreSimulator",
    "{dev}/Library/PrivateFrameworks/CoreSimulator.framework/CoreSimulator",
];
const SIMULATOR_KIT_PATHS: [&str; 2] = [
    // Xcode 27 and newer.
    "{dev}/../SharedFrameworks/SimulatorKit.framework/SimulatorKit",
    // Xcode 26 and older.
    "{dev}/Library/PrivateFrameworks/SimulatorKit.framework/SimulatorKit",
];

fn simulator_kit_in(dev: &Path) -> Option<PathBuf> {
    SIMULATOR_KIT_PATHS
        .iter()
        .map(|p| PathBuf::from(p.replace("{dev}", &dev.to_string_lossy())))
        .find(|p| p.exists())
}

/// The active developer directory: `DEVELOPER_DIR`, else `xcode-select -p`,
/// else Xcode's default place. One without SimulatorKit (the Command Line
/// Tools) falls back to `/Applications/Xcode.app`.
pub fn developer_dir() -> PathBuf {
    let chosen = std::env::var_os("DEVELOPER_DIR")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| {
            let output = Command::new("/usr/bin/xcode-select")
                .arg("-p")
                .output()
                .ok()?;
            output
                .status
                .success()
                .then(|| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim().to_string()))
        })
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DEVELOPER_DIR));
    if simulator_kit_in(&chosen).is_none()
        && simulator_kit_in(Path::new(DEFAULT_DEVELOPER_DIR)).is_some()
    {
        return PathBuf::from(DEFAULT_DEVELOPER_DIR);
    }
    chosen
}

/// Xcode's version and build from `<developer dir>/../version.plist`.
pub fn xcode_version(dev: &Path) -> (Option<String>, Option<String>) {
    let path = dev.join("../version.plist");
    let Some(plist) = super::plist::read(&path) else {
        return (None, None);
    };
    let get = |key: &str| plist.get(key).and_then(|v| v.as_str()).map(str::to_string);
    (
        get("CFBundleShortVersionString"),
        get("ProductBuildVersion"),
    )
}

/// What `dlopen` gave us.
#[derive(Debug)]
pub struct Loaded {
    pub developer_dir: PathBuf,
    pub core_simulator: PathBuf,
    pub simulator_kit: PathBuf,
    simulator_kit_handle: usize,
}

impl Loaded {
    /// A symbol from SimulatorKit, e.g. `IndigoHIDMessageForMouseNSEvent`.
    pub fn symbol(&self, name: &CStr) -> Result<*mut c_void, ApiError> {
        // SAFETY: a handle from dlopen and a NUL-terminated name.
        let sym = unsafe { libc::dlsym(self.simulator_kit_handle as *mut c_void, name.as_ptr()) };
        if sym.is_null() {
            Err(ApiError::missing(name.to_string_lossy().into_owned()))
        } else {
            Ok(sym)
        }
    }
}

fn dlopen(path: &Path) -> Result<usize, String> {
    let c = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: a NUL-terminated path.
    let handle = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW) };
    if handle.is_null() {
        // SAFETY: dlerror answers a thread-local string or null.
        let error = unsafe { libc::dlerror() };
        let text = if error.is_null() {
            "dlopen failed".to_string()
        } else {
            // SAFETY: a NUL-terminated string.
            unsafe { CStr::from_ptr(error) }
                .to_string_lossy()
                .into_owned()
        };
        Err(text)
    } else {
        Ok(handle as usize)
    }
}

/// Loads CoreSimulator, then SimulatorKit (which depends on it), once per
/// process.
pub fn load() -> Result<&'static Loaded, ApiError> {
    static LOADED: OnceLock<Result<Loaded, ApiError>> = OnceLock::new();
    LOADED
        .get_or_init(|| {
            let dev = developer_dir();
            let candidates = |list: &[&str]| -> Vec<PathBuf> {
                list.iter()
                    .map(|p| PathBuf::from(p.replace("{dev}", &dev.to_string_lossy())))
                    .collect()
            };
            let mut errors = Vec::new();
            let mut open_first = |paths: Vec<PathBuf>| {
                for path in paths {
                    if !path.exists() {
                        continue;
                    }
                    match dlopen(&path) {
                        Ok(handle) => return Some((path, handle)),
                        Err(error) => errors.push(error),
                    }
                }
                None
            };
            let core = open_first(candidates(&CORE_SIMULATOR_PATHS));
            let kit = open_first(candidates(&SIMULATOR_KIT_PATHS));
            match (core, kit) {
                (Some((core, _)), Some((kit, handle))) => Ok(Loaded {
                    developer_dir: dev,
                    core_simulator: core,
                    simulator_kit: kit,
                    simulator_kit_handle: handle,
                }),
                (core, _) => Err(ApiError {
                    name: if core.is_none() {
                        "CoreSimulator.framework"
                    } else {
                        "SimulatorKit.framework"
                    }
                    .into(),
                    detail: if errors.is_empty() {
                        format!("not found for developer directory {}", dev.display())
                    } else {
                        errors.join("; ")
                    },
                }),
            }
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// One private API SOCode relies on.
pub enum Requirement {
    Class(&'static CStr),
    /// `+[class sel]` with its encoding.
    ClassMethod(&'static CStr, &'static CStr, &'static str),
    /// `-[class sel]` with its encoding.
    InstanceMethod(&'static CStr, &'static CStr, &'static str),
    /// A protocol's instance method with its encoding (descriptors are
    /// proxies that only declare protocols).
    ProtocolMethod(&'static CStr, &'static CStr, &'static str),
    Symbol(&'static CStr),
}

/// What the helper cannot work without: device lookup, capture and touch.
/// `serve` refuses to start when one is missing.
pub const REQUIREMENTS: &[Requirement] = &[
    Requirement::ClassMethod(
        c"SimServiceContext",
        c"sharedServiceContextForDeveloperDir:error:",
        "@@:@^@",
    ),
    Requirement::InstanceMethod(c"SimServiceContext", c"defaultDeviceSetWithError:", "@@:^@"),
    Requirement::InstanceMethod(c"SimDeviceSet", c"devices", "@@:"),
    Requirement::InstanceMethod(c"SimDevice", c"UDID", "@@:"),
    Requirement::InstanceMethod(c"SimDevice", c"name", "@@:"),
    Requirement::InstanceMethod(c"SimDevice", c"stateString", "@@:"),
    Requirement::InstanceMethod(c"SimDevice", c"io", "@@:"),
    Requirement::InstanceMethod(c"SimDevice", c"deviceType", "@@:"),
    Requirement::InstanceMethod(c"SimDevice", c"runtime", "@@:"),
    Requirement::InstanceMethod(c"SimDevice", c"lookup:error:", "I@:@^@"),
    Requirement::InstanceMethod(c"SimDeviceType", c"mainScreenSize", "{CGSize}@:"),
    Requirement::InstanceMethod(c"SimDeviceType", c"bundlePath", "@@:"),
    Requirement::InstanceMethod(c"SimRuntime", c"name", "@@:"),
    Requirement::InstanceMethod(c"SimDeviceIOClient", c"updateIOPorts", "v@:"),
    Requirement::ProtocolMethod(
        c"SimScreen",
        c"registerScreenCallbacksWithUUID:callbackQueue:frameCallback:surfacesChangedCallback:propertiesChangedCallback:",
        "v@:@@@?@?@?",
    ),
    Requirement::ProtocolMethod(c"SimScreen", c"unregisterScreenCallbacksWithUUID:", "v@:@"),
    Requirement::ProtocolMethod(c"SimDisplayIOSurfaceRenderable", c"framebufferSurface", "@@:"),
    Requirement::Class(c"_TtC12SimulatorKit24SimDeviceLegacyHIDClient"),
    Requirement::InstanceMethod(
        c"_TtC12SimulatorKit24SimDeviceLegacyHIDClient",
        c"initWithDevice:error:",
        "@@:@^@",
    ),
    Requirement::InstanceMethod(
        c"_TtC12SimulatorKit24SimDeviceLegacyHIDClient",
        c"sendWithMessage:freeWhenDone:completionQueue:completion:",
        "v@:^vB@@?",
    ),
    Requirement::Symbol(c"IndigoHIDMessageForMouseNSEvent"),
    Requirement::Symbol(c"IndigoHIDMessageForButton"),
];

/// A part of the helper that needs more private APIs; when one is missing
/// only that part answers `private_api_unavailable`.
pub struct Feature {
    pub name: &'static str,
    pub requirements: &'static [Requirement],
}

pub const FEATURE_KEYBOARD: &str = "keyboard";
pub const FEATURE_HARDWARE_BUTTONS: &str = "hardware_buttons";
pub const FEATURE_ACCESSIBILITY: &str = "accessibility";
pub const FEATURE_DEVICE_STATE: &str = "device_state";
pub const FEATURE_DEVICE_HUB_STATE: &str = "device_hub_state";
pub const FEATURE_MEMORY_WARNING: &str = "memory_warning";

/// Everything P3 added, by feature (F6: `probe` names each one that is
/// missing or changed).
pub const FEATURES: &[Feature] = &[
    Feature {
        name: FEATURE_KEYBOARD,
        requirements: &[Requirement::Symbol(c"IndigoHIDMessageForKeyboardArbitrary")],
    },
    Feature {
        name: FEATURE_HARDWARE_BUTTONS,
        requirements: &[Requirement::Symbol(c"IndigoHIDMessageForHIDArbitrary")],
    },
    Feature {
        name: FEATURE_DEVICE_STATE,
        requirements: &[
            Requirement::InstanceMethod(
                c"SimDevice",
                c"registerNotificationHandlerOnQueue:handler:",
                "Q@:@@?",
            ),
            Requirement::InstanceMethod(
                c"SimDevice",
                c"unregisterNotificationHandler:error:",
                "B@:Q^@",
            ),
        ],
    },
    Feature {
        name: FEATURE_DEVICE_HUB_STATE,
        requirements: &[
            Requirement::InstanceMethod(
                c"SimDevice",
                c"darwinNotificationGetState:name:error:",
                "B@:^Q@^@",
            ),
            Requirement::InstanceMethod(
                c"SimDevice",
                c"darwinNotificationSetState:name:error:",
                "B@:Q@^@",
            ),
        ],
    },
    Feature {
        name: FEATURE_MEMORY_WARNING,
        requirements: &[Requirement::InstanceMethod(
            c"SimDevice",
            c"simulateMemoryWarning",
            "v@:",
        )],
    },
    Feature {
        name: FEATURE_ACCESSIBILITY,
        requirements: &[
            Requirement::ClassMethod(c"AXPTranslator", c"sharedInstance", "@@:"),
            Requirement::InstanceMethod(c"AXPTranslator", c"setBridgeTokenDelegate:", "v@:@"),
            Requirement::InstanceMethod(c"AXPTranslator", c"setSupportsDelegateTokens:", "v@:B"),
            Requirement::InstanceMethod(c"AXPTranslator", c"setAccessibilityEnabled:", "v@:B"),
            Requirement::InstanceMethod(
                c"AXPTranslator",
                c"frontmostApplicationWithDisplayId:bridgeDelegateToken:",
                "@@:I@",
            ),
            Requirement::InstanceMethod(
                c"AXPTranslator",
                c"macPlatformElementFromTranslation:",
                "@@:@",
            ),
            Requirement::InstanceMethod(
                c"AXPTranslator",
                c"objectAtPoint:displayId:bridgeDelegateToken:",
                "@@:{CGPoint}I@",
            ),
            Requirement::ClassMethod(c"AXPTranslatorResponse", c"emptyResponse", "@@:"),
            Requirement::InstanceMethod(
                c"AXPTranslationObject",
                c"setBridgeDelegateToken:",
                "v@:@",
            ),
            Requirement::InstanceMethod(c"AXPTranslationObject", c"pid", "i@:"),
            Requirement::InstanceMethod(c"AXPMacPlatformElement", c"translation", "@@:"),
            Requirement::InstanceMethod(
                c"AXPMacPlatformElement",
                c"accessibilityFrame",
                "{CGRect}@:",
            ),
            Requirement::InstanceMethod(c"AXPMacPlatformElement", c"accessibilityRole", "@@:"),
            Requirement::InstanceMethod(c"AXPMacPlatformElement", c"accessibilityLabel", "@@:"),
            Requirement::InstanceMethod(c"AXPMacPlatformElement", c"accessibilityValue", "@@:"),
            Requirement::InstanceMethod(
                c"AXPMacPlatformElement",
                c"accessibilityIdentifier",
                "@@:",
            ),
            Requirement::InstanceMethod(
                c"AXPMacPlatformElement",
                c"accessibilityRoleDescription",
                "@@:",
            ),
            Requirement::InstanceMethod(c"AXPMacPlatformElement", c"isAccessibilityEnabled", "B@:"),
            Requirement::InstanceMethod(c"AXPMacPlatformElement", c"isAccessibilityFocused", "B@:"),
            Requirement::InstanceMethod(c"AXPMacPlatformElement", c"accessibilityChildren", "@@:"),
            Requirement::InstanceMethod(
                c"SimDevice",
                c"sendAccessibilityRequestAsync:completionQueue:completionHandler:",
                "v@:@@@?",
            ),
        ],
    },
];

fn check_method(
    class: &CStr,
    sel: &CStr,
    expected: &str,
    class_method: bool,
) -> Result<(), ApiError> {
    let receiver = objc::class(class)?;
    let sel = Sel::register(sel);
    let label = format!(
        "{}[{} {}]",
        if class_method { '+' } else { '-' },
        class.to_string_lossy(),
        sel.name().to_string_lossy()
    );
    let encoding = if class_method {
        // SAFETY: a class object.
        unsafe { objc::runtime_encoding(receiver, sel) }
    } else {
        // SAFETY: a class pointer and a registered selector.
        unsafe {
            let method = objc2::ffi::class_getInstanceMethod(receiver as *const _, sel);
            if method.is_null() {
                None
            } else {
                let types = objc2::ffi::method_getTypeEncoding(method);
                (!types.is_null()).then(|| CStr::from_ptr(types).to_string_lossy().into_owned())
            }
        }
    };
    match encoding {
        None => Err(ApiError::missing(label)),
        Some(actual) if objc::encoding_matches(expected, &actual) => Ok(()),
        Some(actual) => Err(ApiError {
            name: label,
            detail: format!(
                "signature changed: expected {}, found {}",
                objc::normalize_encoding(expected),
                objc::normalize_encoding(&actual)
            ),
        }),
    }
}

/// Checks the core requirements; answers the ones that fail.
pub fn check(loaded: &Loaded) -> Vec<ApiError> {
    check_list(loaded, REQUIREMENTS)
}

/// Checks one feature's requirements (the accessibility frameworks are
/// loaded first).
pub fn check_feature(loaded: &Loaded, feature: &Feature) -> Vec<ApiError> {
    if feature.name == FEATURE_ACCESSIBILITY {
        if let Err(error) = super::accessibility::load_frameworks() {
            return vec![error];
        }
    }
    check_list(loaded, feature.requirements)
}

/// Every feature with what it misses; features that work are left out.
pub fn check_features(loaded: &Loaded) -> Vec<(&'static str, Vec<ApiError>)> {
    FEATURES
        .iter()
        .map(|feature| (feature.name, check_feature(loaded, feature)))
        .filter(|(_, missing)| !missing.is_empty())
        .collect()
}

fn check_list(loaded: &Loaded, list: &[Requirement]) -> Vec<ApiError> {
    list.iter()
        .filter_map(|requirement| {
            let result = match requirement {
                Requirement::Class(name) => objc::class(name).map(|_| ()),
                Requirement::ClassMethod(class, sel, enc) => check_method(class, sel, enc, true),
                Requirement::InstanceMethod(class, sel, enc) => {
                    check_method(class, sel, enc, false)
                }
                Requirement::ProtocolMethod(protocol, sel, enc) => {
                    let label =
                        format!("<{}> {}", protocol.to_string_lossy(), sel.to_string_lossy());
                    match objc::protocol_encoding(protocol, Sel::register(sel)) {
                        None => Err(ApiError::missing(label)),
                        Some(actual) if objc::encoding_matches(enc, &actual) => Ok(()),
                        Some(actual) => Err(ApiError {
                            name: label,
                            detail: format!(
                                "signature changed: expected {}, found {}",
                                objc::normalize_encoding(enc),
                                objc::normalize_encoding(&actual)
                            ),
                        }),
                    }
                }
                Requirement::Symbol(name) => loaded.symbol(name).map(|_| ()),
            };
            result.err()
        })
        .collect()
}

/// What `socode-sim-helper probe` prints (A12 step 3).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeReport {
    pub xcode_version: Option<String>,
    pub xcode_build: Option<String>,
    pub developer_dir: String,
    pub core_simulator_path: Option<String>,
    pub simulator_kit_path: Option<String>,
    /// Names of private APIs that are missing or changed; empty when this
    /// Xcode works.
    pub missing: Vec<String>,
    /// Why each one failed, in the same order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
    /// Features that do not work on this Xcode, with the private APIs each
    /// one misses (the rest of the helper works without them).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub unavailable_features: std::collections::BTreeMap<String, Vec<String>>,
}

pub fn probe() -> ProbeReport {
    let dev = developer_dir();
    let (xcode_version, xcode_build) = xcode_version(&dev);
    let mut report = ProbeReport {
        xcode_version,
        xcode_build,
        developer_dir: dev.display().to_string(),
        core_simulator_path: None,
        simulator_kit_path: None,
        missing: Vec::new(),
        details: Vec::new(),
        unavailable_features: Default::default(),
    };
    match load() {
        Ok(loaded) => {
            report.core_simulator_path = Some(loaded.core_simulator.display().to_string());
            report.simulator_kit_path = Some(loaded.simulator_kit.display().to_string());
            for error in check(loaded) {
                report.missing.push(error.name.clone());
                report.details.push(error.to_string());
            }
            for (feature, missing) in check_features(loaded) {
                report
                    .details
                    .extend(missing.iter().map(ToString::to_string));
                report.unavailable_features.insert(
                    feature.to_string(),
                    missing.into_iter().map(|e| e.name).collect(),
                );
            }
        }
        Err(error) => {
            report.missing.push(error.name.clone());
            report.details.push(error.to_string());
        }
    }
    report
}

/// `[SimServiceContext sharedServiceContextForDeveloperDir:error:]` and its
/// default device set's device with this UDID (`FrameCapture.swift:411-424`).
pub fn find_device(
    loaded: &Loaded,
    udid: &str,
) -> Result<Option<objc2::rc::Retained<AnyObject>>, ApiError> {
    use objc::send;
    let dev = objc::ns_string(&loaded.developer_dir.to_string_lossy())
        .ok_or_else(|| ApiError::missing("NSString"))?;
    let mut error: *mut AnyObject = std::ptr::null_mut();
    let context: *mut AnyObject = send!(
        objc::class(c"SimServiceContext")?,
        c"sharedServiceContextForDeveloperDir:error:",
        "@@:@^@",
        fn(*mut AnyObject, *mut *mut AnyObject) -> *mut AnyObject,
        (objc::ptr(&dev), &mut error)
    )?;
    if context.is_null() {
        return Err(ApiError {
            name: "SimServiceContext".into(),
            detail: objc::error_text(error),
        });
    }
    let set: *mut AnyObject = send!(
        context,
        c"defaultDeviceSetWithError:",
        "@@:^@",
        fn(*mut *mut AnyObject) -> *mut AnyObject,
        (&mut error)
    )?;
    if set.is_null() {
        return Err(ApiError {
            name: "SimDeviceSet".into(),
            detail: objc::error_text(error),
        });
    }
    let devices: *mut AnyObject = send!(set, c"devices", "@@:", fn() -> *mut AnyObject, ())?;
    if devices.is_null() {
        return Ok(None);
    }
    // SAFETY: a valid NSArray.
    for device in objc::array(unsafe { &*devices })? {
        let uuid: *mut AnyObject = send!(
            objc::ptr(&device),
            c"UDID",
            "@@:",
            fn() -> *mut AnyObject,
            ()
        )?;
        if uuid.is_null() {
            continue;
        }
        let text: *mut AnyObject = send!(uuid, c"UUIDString", "@@:", fn() -> *mut AnyObject, ())?;
        // SAFETY: a valid NSString or null.
        if !text.is_null()
            && objc::string(unsafe { &*text }).is_some_and(|s| s.eq_ignore_ascii_case(udid))
        {
            return Ok(Some(device));
        }
    }
    Ok(None)
}

/// A device's string property (`name`, `stateString`).
pub fn device_string(device: &AnyObject, sel: &'static CStr) -> Option<String> {
    let value: *mut AnyObject =
        objc::send!(objc::ptr(device), sel, "@@:", fn() -> *mut AnyObject, ()).ok()?;
    // SAFETY: a valid NSString or null.
    (!value.is_null())
        .then(|| objc::string(unsafe { &*value }))
        .flatten()
}

/// The runtime's name, "iOS 27.0".
pub fn runtime_name(device: &AnyObject) -> Option<String> {
    let runtime: *mut AnyObject = objc::send!(
        objc::ptr(device),
        c"runtime",
        "@@:",
        fn() -> *mut AnyObject,
        ()
    )
    .ok()?;
    // SAFETY: a valid object or null.
    (!runtime.is_null())
        .then(|| device_string(unsafe { &*runtime }, c"name"))
        .flatten()
}
