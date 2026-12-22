//! `xcrun devicectl`: running it, the arguments of each call, and reading
//! the JSON it writes with `--json-output` (version 5 on devicectl 651,
//! Xcode 27). Standard output is for people and changes between releases;
//! only the JSON file is read.
//!
//! The parsers are lenient: devicectl moves fields between releases (651
//! marks `hardwareProperties`, `deviceProperties` and
//! `connectionProperties` deprecated in favour of `properties`), so every
//! field is looked up in `properties` first and in the old place second.

use crate::command;
use crate::contract::{Device, DeviceId, DeviceKind, DeviceState, FormFactor, Platform};
use crate::error::{EmulatorError, ErrorCode};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// How long a listing or a query may take.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(20);
/// Installing a large app over the network takes a while.
pub const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);
/// devicectl's own `--timeout`, a little under ours so it reports first.
const fn devicectl_timeout(ours: Duration) -> u64 {
    let secs = ours.as_secs();
    if secs > 5 {
        secs - 3
    } else {
        secs
    }
}

/// devicectl's CoreDevice error for a locked device.
pub const ERROR_DEVICE_LOCKED: i64 = 10003;

/// Runs one devicectl call and answers its JSON document's `result`.
///
/// `args` start after `devicectl` (`["list", "devices"]`); the runner adds
/// `--json-output`, `--quiet` and `--timeout`. A document whose `outcome`
/// is not `success` answers the error it carries ([`error_from_document`]).
pub trait DevicectlRunner: Send + Sync {
    fn run(&self, args: &[String], timeout: Duration) -> Result<Value, EmulatorError>;
}

/// The real runner: `xcrun devicectl … --json-output <temporary file>`.
#[derive(Clone, Debug)]
pub struct XcrunDevicectl {
    pub xcrun: PathBuf,
}

impl Default for XcrunDevicectl {
    fn default() -> Self {
        XcrunDevicectl {
            xcrun: PathBuf::from("/usr/bin/xcrun"),
        }
    }
}

/// A file name no other call of this process uses.
fn json_path() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("socode-devicectl-{}-{n}.json", std::process::id()))
}

impl XcrunDevicectl {
    /// `devicectl --version`, or why it cannot run.
    pub fn version(&self) -> Result<String, EmulatorError> {
        let out = command::run(
            &self.xcrun,
            &["devicectl", "--version"],
            Duration::from_secs(10),
            1 << 16,
        )?;
        if !out.success() {
            return Err(out.failure("xcrun devicectl --version"));
        }
        Ok(out.stdout_text().trim().to_string())
    }
}

impl DevicectlRunner for XcrunDevicectl {
    fn run(&self, args: &[String], timeout: Duration) -> Result<Value, EmulatorError> {
        let path = json_path();
        let mut full: Vec<String> = vec!["devicectl".into()];
        full.extend(args.iter().cloned());
        full.extend([
            "--json-output".into(),
            path.to_string_lossy().into_owned(),
            "--quiet".into(),
            "--timeout".into(),
            devicectl_timeout(timeout).to_string(),
        ]);
        let out = command::run(&self.xcrun, &full, timeout, command::DEFAULT_OUTPUT_CAP);
        let document = std::fs::read(&path).ok();
        let _ = std::fs::remove_file(&path);
        let out = out?;
        let what = format!(
            "devicectl {}",
            args.iter().take(3).cloned().collect::<Vec<_>>().join(" ")
        );
        match document.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()) {
            Some(document) => result_of(document, &what),
            None if out.success() => Err(EmulatorError::new(
                ErrorCode::CommandFailed,
                format!("{what} wrote no JSON result."),
            )),
            None => Err(out.failure(&what)),
        }
    }
}

/// The `result` of a document whose outcome is `success`, else its error.
pub fn result_of(document: Value, what: &str) -> Result<Value, EmulatorError> {
    let outcome = document
        .pointer("/info/outcome")
        .and_then(Value::as_str)
        .unwrap_or("");
    if outcome == "success" {
        return Ok(document.get("result").cloned().unwrap_or(Value::Null));
    }
    Err(error_from_document(&document, what))
}

/// The error a failed devicectl document carries, as an `EmulatorError`.
///
/// CoreDevice nests errors (`NSUnderlyingError`); the innermost description
/// names the cause ("The device is currently locked.") and its recovery
/// suggestion says what to do. A locked device answers
/// `emulator_device_unavailable`; everything else `emulator_command_failed`.
pub fn error_from_document(document: &Value, what: &str) -> EmulatorError {
    let Some(mut error) = document.get("error") else {
        return EmulatorError::new(
            ErrorCode::CommandFailed,
            format!("{what} failed without saying why."),
        );
    };
    let mut codes = Vec::new();
    let mut descriptions = Vec::new();
    let mut suggestion = None;
    loop {
        if let Some(code) = error.get("code").and_then(Value::as_i64) {
            codes.push(code);
        }
        let info = error.get("userInfo");
        let text = |key: &str| {
            info.and_then(|i| i.get(key))
                .and_then(|v| v.get("string").or(Some(v)))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        if let Some(text) = text("NSLocalizedDescription") {
            descriptions.push(text);
        }
        if let Some(text) = text("NSLocalizedRecoverySuggestion") {
            suggestion = Some(text);
        }
        match info
            .and_then(|i| i.get("NSUnderlyingError"))
            .and_then(|u| u.get("error"))
        {
            Some(inner) => error = inner,
            None => break,
        }
    }
    let locked = codes.contains(&ERROR_DEVICE_LOCKED);
    let mut message = match (descriptions.first(), descriptions.last()) {
        (Some(outer), Some(inner)) if outer != inner => format!("{what}: {outer} {inner}"),
        (Some(only), _) => format!("{what}: {only}"),
        _ => format!(
            "{what} failed (CoreDevice error {}).",
            codes.first().unwrap_or(&0)
        ),
    };
    if let Some(suggestion) = suggestion {
        message.push(' ');
        message.push_str(&suggestion);
    }
    let code = if locked {
        ErrorCode::DeviceUnavailable
    } else {
        ErrorCode::CommandFailed
    };
    EmulatorError::new(code, message)
}

// ---------------------------------------------------------------------------
// Arguments

fn strings<const N: usize>(parts: [&str; N]) -> Vec<String> {
    parts.into_iter().map(str::to_string).collect()
}

pub fn list_devices_args() -> Vec<String> {
    strings(["list", "devices"])
}

pub fn details_args(udid: &str) -> Vec<String> {
    strings(["device", "info", "details", "--device", udid])
}

pub fn lock_state_args(udid: &str) -> Vec<String> {
    strings(["device", "info", "lockState", "--device", udid])
}

/// The apps the user installed (devicectl's default: developer apps and
/// removable apps, no App Clips).
pub fn apps_args(udid: &str) -> Vec<String> {
    strings(["device", "info", "apps", "--device", udid])
}

pub fn processes_args(udid: &str) -> Vec<String> {
    strings(["device", "info", "processes", "--device", udid])
}

pub fn install_args(udid: &str, app: &Path) -> Vec<String> {
    let mut args = strings(["device", "install", "app", "--device", udid]);
    args.push(app.to_string_lossy().into_owned());
    args
}

pub fn uninstall_args(udid: &str, bundle_id: &str) -> Vec<String> {
    strings(["device", "uninstall", "app", "--device", udid, bundle_id])
}

/// Launches `bundle_id`, ending a running copy first so it starts fresh
/// like `simctl launch --terminate-running-process`. Everything after `--`
/// goes to the app.
pub fn launch_args(udid: &str, bundle_id: &str, app_args: &[String]) -> Vec<String> {
    let mut args = strings([
        "device",
        "process",
        "launch",
        "--device",
        udid,
        "--terminate-existing",
        bundle_id,
    ]);
    if !app_args.is_empty() {
        args.push("--".into());
        args.extend(app_args.iter().cloned());
    }
    args
}

pub fn terminate_args(udid: &str, pid: u32) -> Vec<String> {
    strings([
        "device",
        "process",
        "terminate",
        "--device",
        udid,
        "--pid",
        &pid.to_string(),
    ])
}

pub fn open_url_args(udid: &str, url: &str) -> Vec<String> {
    strings(["device", "process", "openURL", "--device", udid, url])
}

pub fn screenshot_args(udid: &str, destination: &Path) -> Vec<String> {
    let mut args = strings(["device", "capture", "screenshot", "--device", udid]);
    args.push("--destination".into());
    args.push(destination.to_string_lossy().into_owned());
    args
}

/// devicectl's orientation names: portrait, portraitUpsideDown,
/// landscapeLeft, landscapeRight.
pub fn orientation_args(udid: &str, orientation: &str) -> Vec<String> {
    strings([
        "device",
        "orientation",
        "set",
        "--device",
        udid,
        orientation,
    ])
}

// ---------------------------------------------------------------------------
// Devices

/// How the Mac reaches a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// A cable: the screen can be mirrored.
    Usb,
    /// Wi-Fi or another network: apps work, the screen does not.
    Network,
    /// Paired but not reachable now.
    None,
}

impl Transport {
    fn parse(value: Option<&str>) -> Transport {
        match value {
            Some("wired" | "usb" | "USB") => Transport::Usb,
            Some("") | None => Transport::None,
            Some(_) => Transport::Network,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Transport::Usb => "usb",
            Transport::Network => "network",
            Transport::None => "none",
        }
    }
}

/// One paired iPhone or iPad as devicectl lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalDevice {
    /// The hardware UDID (`00008140-…`), SOCode's device id.
    pub udid: String,
    /// CoreDevice's own identifier (a UUID).
    pub identifier: String,
    pub name: String,
    /// "iPhone" or "iPad".
    pub device_type: String,
    /// "iPhone 16 Pro".
    pub model: Option<String>,
    /// "iPhone17,1".
    pub product_type: Option<String>,
    /// "27.0".
    pub os_version: Option<String>,
    pub transport: Transport,
    /// "paired" when the Mac trusts the device.
    pub pairing_state: String,
    /// "booted" when on; missing for some devices.
    pub boot_state: Option<String>,
    /// `Some(false)` when Developer Mode is off (devicectl apps need it).
    pub developer_mode: Option<bool>,
}

/// The first string at any of `pointers`.
fn first_str<'a>(value: &'a Value, pointers: &[&str]) -> Option<&'a str> {
    pointers
        .iter()
        .find_map(|p| value.pointer(p).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
}

impl PhysicalDevice {
    /// Reads one entry of `result.devices`; `None` for simulators, watches,
    /// Macs and anything else that is not a physical iPhone or iPad.
    pub fn parse(entry: &Value) -> Option<PhysicalDevice> {
        let reality = first_str(
            entry,
            &[
                "/properties/hardware/reality",
                "/hardwareProperties/reality",
            ],
        );
        if reality != Some("physical") {
            return None;
        }
        let platform = first_str(
            entry,
            &[
                "/properties/hardware/platform",
                "/hardwareProperties/platform",
            ],
        )?;
        if !matches!(platform, "iOS" | "iPadOS") {
            return None;
        }
        let identifier = first_str(entry, &["/identifier"])?.to_string();
        let udid = first_str(
            entry,
            &["/properties/hardware/udid", "/hardwareProperties/udid"],
        )
        .unwrap_or(&identifier)
        .to_string();
        let device_type = first_str(
            entry,
            &[
                "/properties/hardware/deviceType",
                "/hardwareProperties/deviceType",
            ],
        )
        .unwrap_or("iPhone")
        .to_string();
        let model = first_str(
            entry,
            &[
                "/properties/hardware/marketingName",
                "/hardwareProperties/marketingName",
            ],
        )
        .map(str::to_string);
        let name = first_str(entry, &["/properties/state/name", "/deviceProperties/name"])
            .map(str::to_string)
            .or_else(|| model.clone())
            .unwrap_or_else(|| device_type.clone());
        let developer_mode = match entry.pointer("/properties/state/developerModeStatus") {
            Some(Value::Object(map)) => Some(map.contains_key("enabled")),
            _ => {
                first_str(entry, &["/deviceProperties/developerModeStatus"]).map(|s| s == "enabled")
            }
        };
        Some(PhysicalDevice {
            udid,
            identifier,
            name,
            device_type,
            model,
            product_type: first_str(
                entry,
                &[
                    "/properties/hardware/productType",
                    "/hardwareProperties/productType",
                ],
            )
            .map(str::to_string),
            os_version: first_str(
                entry,
                &[
                    "/properties/software/osVersionNumber/stringValue",
                    "/deviceProperties/osVersionNumber",
                ],
            )
            .map(str::to_string),
            transport: Transport::parse(first_str(
                entry,
                &[
                    "/properties/connection/transportType",
                    "/connectionProperties/transportType",
                ],
            )),
            pairing_state: first_str(
                entry,
                &[
                    "/properties/connection/pairingState",
                    "/connectionProperties/pairingState",
                ],
            )
            .unwrap_or("unknown")
            .to_string(),
            boot_state: first_str(
                entry,
                &["/properties/state/bootState", "/deviceProperties/bootState"],
            )
            .map(str::to_string),
            developer_mode,
        })
    }

    pub fn is_ipad(&self) -> bool {
        self.device_type.eq_ignore_ascii_case("ipad")
    }

    /// Why the device cannot be used now, if so.
    pub fn unavailable_reason(&self) -> Option<String> {
        if self.pairing_state != "paired" {
            return Some(format!(
                "{} is not paired with this Mac: connect it, unlock it and tap Trust.",
                self.device_type
            ));
        }
        if self.transport == Transport::None {
            return Some(format!(
                "{} is not connected: connect it with a cable, or put it on the same network as this Mac.",
                self.device_type
            ));
        }
        if self.boot_state.as_deref().is_some_and(|s| s != "booted") {
            return Some(format!("{} is turned off.", self.device_type));
        }
        None
    }

    /// The row the device picker and `emulator_list` show.
    pub fn to_device(&self) -> Device {
        let reason = self.unavailable_reason();
        let os = if self.is_ipad() { "iPadOS" } else { "iOS" };
        Device {
            platform: Platform::Ios,
            id: DeviceId::new(&self.udid),
            name: self.name.clone(),
            kind: DeviceKind::Physical,
            state: if reason.is_some() {
                DeviceState::Unavailable
            } else {
                DeviceState::Booted
            },
            unavailable_reason: reason,
            os_version: self.os_version.as_ref().map(|v| format!("{os} {v}")),
            api_level: None,
            runtime_id: None,
            last_used_at: None,
            form_factor: if self.is_ipad() {
                FormFactor::Tablet
            } else {
                FormFactor::Phone
            },
        }
    }
}

/// The physical iPhones and iPads of a `list devices` result.
pub fn parse_devices(result: &Value) -> Vec<PhysicalDevice> {
    result
        .get("devices")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(PhysicalDevice::parse).collect())
        .unwrap_or_default()
}

/// Whether `text` looks like a physical device's hardware UDID: the
/// 25-character form of 2018 and later (`00008140-0000…`, 8 + 16 hex
/// digits) or the 40-hex-digit form of older devices. Simulator UDIDs are
/// 36-character UUIDs and never match.
pub fn is_hardware_udid(text: &str) -> bool {
    let bytes = text.as_bytes();
    match bytes.len() {
        25 => bytes.iter().enumerate().all(|(i, b)| match i {
            8 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        }),
        40 => bytes.iter().all(u8::is_ascii_hexdigit),
        _ => false,
    }
}

/// The UDID with dashes removed, upper case: how AVFoundation's screen
/// capture devices spell a device's unique id.
pub fn normalized_udid(udid: &str) -> String {
    udid.chars()
        .filter(|c| *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

// ---------------------------------------------------------------------------
// Apps and processes

/// One installed app (`device info apps`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppInfo {
    pub bundle_id: String,
    pub name: Option<String>,
    pub version: Option<String>,
    /// The app bundle on the device (`file:///private/var/containers/…/X.app/`).
    pub url: Option<String>,
}

pub fn parse_apps(result: &Value) -> Vec<AppInfo> {
    result
        .get("apps")
        .and_then(Value::as_array)
        .map(|apps| {
            apps.iter()
                .filter_map(|app| {
                    Some(AppInfo {
                        bundle_id: first_str(app, &["/bundleIdentifier"])?.to_string(),
                        name: first_str(app, &["/name"]).map(str::to_string),
                        version: first_str(app, &["/version", "/bundleVersion"])
                            .map(str::to_string),
                        url: first_str(app, &["/url"]).map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One running process (`device info processes`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    /// `file:///private/var/containers/Bundle/Application/…/X.app/X`.
    pub executable: Option<String>,
}

pub fn parse_processes(result: &Value) -> Vec<ProcessInfo> {
    result
        .get("runningProcesses")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|p| {
                    Some(ProcessInfo {
                        pid: p
                            .get("processIdentifier")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())?,
                        executable: first_str(p, &["/executable"]).map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The pid of `app` among `processes`: the process whose executable lies in
/// the app's bundle.
pub fn pid_of_app(app: &AppInfo, processes: &[ProcessInfo]) -> Option<u32> {
    let bundle = app.url.as_deref()?;
    let bundle = if bundle.ends_with('/') {
        bundle.to_string()
    } else {
        format!("{bundle}/")
    };
    // `/private/var` and `/var` name the same folder on the device.
    let canonical = |path: &str| path.replacen("file:///private/var/", "file:///var/", 1);
    let bundle = canonical(&bundle);
    processes
        .iter()
        .find(|p| {
            p.executable
                .as_deref()
                .is_some_and(|e| canonical(e).starts_with(&bundle))
        })
        .map(|p| p.pid)
}

/// The pid a `process launch` result names.
pub fn parse_launched_pid(result: &Value) -> Option<u32> {
    result
        .pointer("/process/processIdentifier")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
}

/// `device info lockState`: whether a passcode is needed now.
pub fn parse_locked(result: &Value) -> Option<bool> {
    result.get("passcodeRequired").and_then(Value::as_bool)
}

/// Width and height of a PNG from its IHDR chunk.
pub fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != SIGNATURE || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((width, height))
}
