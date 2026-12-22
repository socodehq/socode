//! `xcrun simctl`: the device list, selector resolution, and the commands
//! the iOS backend runs (A1, A2, A6, A22, A26, A27, D10–D14).
//!
//! What to run and how to read the answers follows Orca's
//! `simctl-simulator-devices.ts` (rules only, no code copied), with SOCode's
//! decisions from task.md ("simctl"): only iOS runtimes, readable runtime
//! names, "Shutting Down" shown as booting, the same name in two runtimes
//! refused with the candidates, and `emulator_exec` limited to the
//! session's device.

use crate::command::{self, Output};
use crate::contract::{
    Device, DeviceId, DeviceKind, DeviceState, FormFactor, PermissionOp, Platform,
};
use crate::error::{EmulatorError, ErrorCode};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const LIST_TIMEOUT: Duration = Duration::from_secs(15);
pub const CENSUS_TIMEOUT: Duration = Duration::from_secs(5);
pub const BOOT_TIMEOUT: Duration = Duration::from_secs(45);
pub const BOOTSTATUS_TIMEOUT: Duration = Duration::from_secs(60);
pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(30);
pub const INSTALL_TIMEOUT: Duration = Duration::from_secs(120);
pub const SHORT_TIMEOUT: Duration = Duration::from_secs(15);
pub const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);
pub const LOG_TIMEOUT: Duration = Duration::from_secs(20);
pub const EXEC_TIMEOUT: Duration = Duration::from_secs(60);
pub const DEVICE_HUB_TIMEOUT: Duration = Duration::from_secs(5);
/// `emulator_exec` keeps this much output (D14).
pub const EXEC_OUTPUT_CAP: usize = 64 << 10;
/// Ordinary commands keep this much of each stream.
pub const OUTPUT_CAP: usize = 4 << 20;

/// The runtime keys this backend shows (watchOS, tvOS and visionOS are out
/// of v1, A26).
pub const IOS_RUNTIME_PREFIX: &str = "com.apple.CoreSimulator.SimRuntime.iOS-";

/// The Device Hub flag (F1).
pub const DEVICE_HUB_KEY: &str = "com.apple.coredevice.dtuhidd.active";

// ---------------------------------------------------------------------------
// `simctl list -j`

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimDeviceEntry {
    pub udid: String,
    pub name: String,
    pub state: String,
    #[serde(default = "yes")]
    pub is_available: bool,
    #[serde(default)]
    pub availability_error: Option<String>,
    #[serde(default)]
    pub device_type_identifier: Option<String>,
    #[serde(default)]
    pub last_used_at: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimRuntimeEntry {
    pub identifier: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub buildversion: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default = "yes")]
    pub is_available: bool,
    #[serde(default)]
    pub availability_error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimDeviceTypeEntry {
    pub identifier: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub product_family: Option<String>,
    #[serde(default)]
    pub bundle_path: Option<String>,
}

/// `xcrun simctl list -j` (any of its sections may be missing).
#[derive(Clone, Debug, Default, Deserialize)]
pub struct SimList {
    #[serde(default)]
    pub devicetypes: Vec<SimDeviceTypeEntry>,
    #[serde(default)]
    pub runtimes: Vec<SimRuntimeEntry>,
    #[serde(default)]
    pub devices: BTreeMap<String, Vec<SimDeviceEntry>>,
}

impl SimList {
    pub fn parse(json: &[u8]) -> Result<SimList, EmulatorError> {
        serde_json::from_slice(json).map_err(|e| {
            EmulatorError::new(
                ErrorCode::CommandFailed,
                format!("simctl list printed something unreadable: {e}."),
            )
        })
    }

    pub fn runtime(&self, key: &str) -> Option<&SimRuntimeEntry> {
        self.runtimes.iter().find(|r| r.identifier == key)
    }

    /// Installed iOS runtimes that work.
    pub fn available_ios_runtimes(&self) -> impl Iterator<Item = &SimRuntimeEntry> {
        self.runtimes
            .iter()
            .filter(|r| is_ios_runtime(&r.identifier) && r.is_available)
    }

    pub fn device_type(&self, identifier: &str) -> Option<&SimDeviceTypeEntry> {
        self.devicetypes.iter().find(|t| t.identifier == identifier)
    }

    /// The iOS devices as the contract's [`Device`]s, newest runtime first.
    pub fn ios_devices(&self) -> Vec<Device> {
        let mut keys: Vec<&String> = self.devices.keys().filter(|k| is_ios_runtime(k)).collect();
        keys.sort_by_key(|k| std::cmp::Reverse(runtime_order(k)));
        let mut out = Vec::new();
        for key in keys {
            let runtime = self.runtime(key);
            let label = runtime_label(key, runtime);
            for entry in &self.devices[key] {
                out.push(self.device(entry, key, runtime, &label));
            }
        }
        out
    }

    fn device(
        &self,
        entry: &SimDeviceEntry,
        key: &str,
        runtime: Option<&SimRuntimeEntry>,
        label: &str,
    ) -> Device {
        let runtime_problem = runtime.filter(|r| !r.is_available).map(|r| {
            r.availability_error.clone().unwrap_or_else(|| {
                format!("{label} is not available; reinstall it in Xcode Settings > Components.")
            })
        });
        let (state, unavailable_reason) = if !entry.is_available || runtime_problem.is_some() {
            (
                DeviceState::Unavailable,
                Some(
                    entry
                        .availability_error
                        .clone()
                        .filter(|e| !e.trim().is_empty())
                        .or(runtime_problem)
                        .unwrap_or_else(|| "This simulator is unavailable.".to_string()),
                ),
            )
        } else {
            (device_state(&entry.state), None)
        };
        Device {
            platform: Platform::Ios,
            id: DeviceId::new(entry.udid.clone()),
            name: entry.name.clone(),
            kind: DeviceKind::Simulator,
            state,
            unavailable_reason,
            os_version: Some(label.to_string()),
            api_level: None,
            runtime_id: Some(key.to_string()),
            last_used_at: entry.last_used_at.clone(),
            form_factor: self.form_factor(entry),
        }
    }

    /// Phone or tablet from the device type's `productFamily`, else from its
    /// identifier (`list -j devices` has no device types).
    pub fn form_factor(&self, entry: &SimDeviceEntry) -> FormFactor {
        let Some(identifier) = entry.device_type_identifier.as_deref() else {
            return FormFactor::Unknown;
        };
        let family = self
            .device_type(identifier)
            .and_then(|t| t.product_family.as_deref());
        match family {
            Some(family) => form_factor_of_family(family),
            None => {
                let tail = identifier.rsplit('.').next().unwrap_or(identifier);
                if tail.starts_with("iPad") {
                    FormFactor::Tablet
                } else if tail.starts_with("iPhone") {
                    FormFactor::Phone
                } else {
                    FormFactor::Unknown
                }
            }
        }
    }

    /// The raw entry of a device.
    pub fn entry(&self, udid: &str) -> Option<(&str, &SimDeviceEntry)> {
        self.devices.iter().find_map(|(key, list)| {
            list.iter()
                .find(|d| d.udid.eq_ignore_ascii_case(udid))
                .map(|d| (key.as_str(), d))
        })
    }
}

/// A device type's `productFamily` ("iPhone", "iPad", "Apple TV", ...).
pub fn form_factor_of_family(family: &str) -> FormFactor {
    match family {
        "iPhone" | "iPod" => FormFactor::Phone,
        "iPad" => FormFactor::Tablet,
        _ => FormFactor::Unknown,
    }
}

pub fn is_ios_runtime(key: &str) -> bool {
    key.starts_with(IOS_RUNTIME_PREFIX)
}

/// The version numbers in a runtime key, for sorting (`iOS-27-0` → [27, 0]).
fn runtime_order(key: &str) -> Vec<u32> {
    key.rsplit('.')
        .next()
        .unwrap_or("")
        .split('-')
        .filter_map(|part| part.parse().ok())
        .collect()
}

/// "iOS 27.0 (24A434)" from the runtime entry, else from the key
/// (`com.apple.CoreSimulator.SimRuntime.iOS-27-0` → "iOS 27.0").
pub fn runtime_label(key: &str, runtime: Option<&SimRuntimeEntry>) -> String {
    if let Some(runtime) = runtime {
        if let Some(name) = runtime.name.as_deref().filter(|n| !n.is_empty()) {
            return match runtime.buildversion.as_deref().filter(|b| !b.is_empty()) {
                Some(build) => format!("{name} ({build})"),
                None => name.to_string(),
            };
        }
    }
    let tail = key.rsplit('.').next().unwrap_or(key);
    let mut parts = tail.split('-');
    let platform = parts.next().unwrap_or(tail);
    let version: Vec<&str> = parts.collect();
    if version.is_empty() {
        platform.to_string()
    } else {
        format!("{platform} {}", version.join("."))
    }
}

/// simctl's state names as the contract's states.
pub fn device_state(state: &str) -> DeviceState {
    match state {
        "Booted" => DeviceState::Booted,
        "Booting" | "Shutting Down" | "Creating" => DeviceState::Booting,
        _ => DeviceState::Shutdown,
    }
}

/// `^[0-9A-F]{8}-([0-9A-F]{4}-){3}[0-9A-F]{12}$`, any case (A22).
pub fn is_udid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn several(selector: &str, matches: &[&Device]) -> EmulatorError {
    EmulatorError::new(
        ErrorCode::DeviceNotFound,
        format!(
            "\"{selector}\" names several simulators: {}. Pass one of their UDIDs.",
            matches
                .iter()
                .map(|d| format!(
                    "{} ({}, {})",
                    d.name,
                    d.os_version.as_deref().unwrap_or("iOS"),
                    d.id
                ))
                .collect::<Vec<_>>()
                .join("; ")
        ),
    )
}

/// A UDID, else an exact name (any case) before a name that contains the
/// selector (A22). The same name in two runtimes fails with the candidates
/// (A27): Orca takes the first silently.
pub fn resolve(selector: &str, devices: &[Device]) -> Result<DeviceId, EmulatorError> {
    let wanted = selector.trim();
    if wanted.is_empty() {
        return Err(EmulatorError::invalid_argument(
            "The device selector is empty.",
        ));
    }
    if let Some(device) = devices
        .iter()
        .find(|d| d.id.as_str().eq_ignore_ascii_case(wanted))
    {
        return Ok(device.id.clone());
    }
    let lower = wanted.to_lowercase();
    let exact: Vec<&Device> = devices
        .iter()
        .filter(|d| d.name.to_lowercase() == lower)
        .collect();
    match exact.len() {
        1 => return Ok(exact[0].id.clone()),
        0 => {}
        _ => return Err(several(wanted, &exact)),
    }
    let partial: Vec<&Device> = devices
        .iter()
        .filter(|d| d.name.to_lowercase().contains(&lower))
        .collect();
    match partial.len() {
        1 => Ok(partial[0].id.clone()),
        0 => Err(EmulatorError::new(
            ErrorCode::DeviceNotFound,
            format!("No iOS simulator matches \"{wanted}\"."),
        )),
        _ => Err(several(wanted, &partial)),
    }
}

// ---------------------------------------------------------------------------
// Answers

/// `simctl boot` printed that the device already runs.
pub fn already_booted(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("current state: booted") || lower.contains("already booted")
}

/// `/\bcurrent state:\s*shutdown\b/i`: `simctl shutdown` on a device that
/// is off.
pub fn already_shut_down(text: &str) -> bool {
    let lower = text.to_lowercase();
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("current state:") {
        let after = rest[at + "current state:".len()..].trim_start();
        if after.starts_with("shutdown")
            && !after["shutdown".len()..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            return true;
        }
        rest = &rest[at + 1..];
    }
    false
}

/// `notifyutil -g <key>` says Device Hub holds input: exit 0 and stdout
/// exactly `"<key> 1"` (F1). Anything else, an error included, is clear.
pub fn device_hub_active(output: &Output) -> bool {
    output.success() && output.stdout_text().trim() == format!("{DEVICE_HUB_KEY} 1")
}

/// `simctl launch` prints `<bundle-id>: <pid>`.
pub fn launched_pid(text: &str) -> Option<u32> {
    text.lines().rev().find_map(|line| {
        line.rsplit_once(':')
            .and_then(|(_, pid)| pid.trim().parse().ok())
    })
}

/// `simctl appinfo` prints an old-style property list; this reads one
/// top-level string (`CFBundleExecutable = Preferences;`).
pub fn appinfo_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (name, value) = line.trim().split_once('=')?;
        if name.trim() != key {
            return None;
        }
        let value = value.trim().trim_end_matches(';').trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        (!value.is_empty()).then(|| value.to_string())
    })
}

// ---------------------------------------------------------------------------
// Privacy (D11, F7)

/// The services `simctl privacy` knows on Xcode 27.2.
pub const PRIVACY_SERVICES: [&str; 13] = [
    "all",
    "calendar",
    "contacts-limited",
    "contacts",
    "location",
    "location-always",
    "photos-add",
    "photos",
    "media-library",
    "microphone",
    "motion",
    "reminders",
    "siri",
];

/// The arguments after `privacy <udid>`, or why not.
pub fn privacy_args(
    op: PermissionOp,
    service: Option<&str>,
    app: Option<&str>,
) -> Result<Vec<String>, EmulatorError> {
    let service = service
        .map(|s| s.trim().to_lowercase().replace('_', "-"))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            EmulatorError::invalid_argument(
                "permission is required on iOS: a privacy service such as photos, location or all.",
            )
        })?;
    if matches!(
        service.as_str(),
        "camera" | "notifications" | "notification" | "push"
    ) {
        return Err(EmulatorError::unsupported(format!(
            "simctl cannot change the {service} permission on iOS Simulators; the app asks for it at run time (tap Allow in its prompt)."
        )));
    }
    if !PRIVACY_SERVICES.contains(&service.as_str()) {
        return Err(EmulatorError::invalid_argument(format!(
            "{service} is not an iOS privacy service; use one of {}.",
            PRIVACY_SERVICES.join(", ")
        )));
    }
    let action = match op {
        PermissionOp::Grant => "grant",
        PermissionOp::Revoke => "revoke",
        PermissionOp::Reset => "reset",
    };
    let app = app.map(str::trim).filter(|a| !a.is_empty());
    if op != PermissionOp::Reset && app.is_none() {
        return Err(EmulatorError::invalid_argument(format!(
            "{action} needs app: the bundle id of the app."
        )));
    }
    let mut args = vec![action.to_string(), service];
    args.extend(app.map(str::to_string));
    Ok(args)
}

// ---------------------------------------------------------------------------
// `emulator_exec` (D14)

/// Subcommands `emulator_exec` refuses: they change which devices exist or
/// run, which belongs to the hub.
pub const EXEC_REFUSED: [&str; 9] = [
    "erase", "delete", "create", "clone", "rename", "boot", "shutdown", "pair", "unpair",
];

/// Splits a command line like a POSIX shell would (quotes and backslashes,
/// no expansion).
pub fn split_command(line: &str) -> Result<Vec<String>, EmulatorError> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => current.push(c),
                        None => {
                            return Err(EmulatorError::invalid_argument(
                                "The command has an unclosed ' quote.",
                            ))
                        }
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\' | '$' | '`')) => current.push(c),
                            Some(c) => {
                                current.push('\\');
                                current.push(c);
                            }
                            None => break,
                        },
                        Some(c) => current.push(c),
                        None => {
                            return Err(EmulatorError::invalid_argument(
                                "The command has an unclosed \" quote.",
                            ))
                        }
                    }
                }
            }
            '\\' => {
                started = true;
                if let Some(c) = chars.next() {
                    current.push(c);
                }
            }
            c if c.is_whitespace() => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                started = true;
                current.push(c);
            }
        }
    }
    if started {
        args.push(current);
    }
    Ok(args)
}

/// The `simctl` arguments for `emulator_exec`: `xcrun simctl` or `simctl`
/// in front is dropped, `{device}` becomes the session's UDID, and commands
/// that would reach another device or change which devices exist are
/// refused.
pub fn exec_args(command: &str, udid: &str) -> Result<Vec<String>, EmulatorError> {
    let mut args = split_command(command)?;
    if args.first().is_some_and(|a| a == "xcrun") {
        args.remove(0);
    }
    if args.first().is_some_and(|a| a == "simctl") {
        args.remove(0);
    }
    let Some(subcommand) = args.first().cloned() else {
        return Err(EmulatorError::invalid_argument(
            "command is empty; give simctl arguments such as \"listapps {device}\".",
        ));
    };
    if EXEC_REFUSED.contains(&subcommand.as_str()) {
        return Err(EmulatorError::invalid_argument(format!(
            "simctl {subcommand} is not allowed through emulator_exec; emulator_attach and emulator_stop manage devices."
        )));
    }
    for arg in args.iter_mut() {
        if arg.contains("{device}") {
            *arg = arg.replace("{device}", udid);
        }
    }
    for arg in &args[1..] {
        if arg == "all" || arg == "booted" {
            return Err(EmulatorError::invalid_argument(format!(
                "\"{arg}\" would reach other simulators; use {{device}} for this session's device."
            )));
        }
        if is_udid(arg) && !arg.eq_ignore_ascii_case(udid) {
            return Err(EmulatorError::invalid_argument(
                "emulator_exec reaches only this session's device; use {device} for it.",
            ));
        }
    }
    Ok(args)
}

// ---------------------------------------------------------------------------
// Running simctl

/// `xcrun simctl` with time limits.
#[derive(Clone, Debug)]
pub struct Simctl {
    pub xcrun: PathBuf,
}

impl Default for Simctl {
    fn default() -> Self {
        Simctl {
            xcrun: PathBuf::from("/usr/bin/xcrun"),
        }
    }
}

/// D26: the user's apps in `simctl listapps` (read as a property list):
/// `[{app, name?, version?}]`, sorted by bundle id. System apps are left
/// out.
pub fn user_apps(listapps: &serde_json::Value) -> Vec<serde_json::Value> {
    let Some(apps) = listapps.as_object() else {
        return Vec::new();
    };
    let mut rows: Vec<(String, serde_json::Value)> = apps
        .iter()
        .filter(|(_, info)| info["ApplicationType"] == "User")
        .map(|(id, info)| {
            let mut row = serde_json::json!({ "app": id });
            let name = info["CFBundleDisplayName"]
                .as_str()
                .or_else(|| info["CFBundleName"].as_str());
            if let Some(name) = name {
                row["name"] = name.into();
            }
            if let Some(version) = info["CFBundleShortVersionString"].as_str() {
                row["version"] = version.into();
            }
            (id.clone(), row)
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.into_iter().map(|(_, row)| row).collect()
}

impl Simctl {
    /// `xcrun simctl <args>`. A missing `xcrun` answers
    /// `emulator_setup_missing`.
    pub fn run<S: AsRef<OsStr>>(
        &self,
        args: &[S],
        timeout: Duration,
    ) -> Result<Output, EmulatorError> {
        self.run_capped(args, timeout, OUTPUT_CAP)
    }

    pub fn run_capped<S: AsRef<OsStr>>(
        &self,
        args: &[S],
        timeout: Duration,
        cap: usize,
    ) -> Result<Output, EmulatorError> {
        let mut all: Vec<&OsStr> = vec![OsStr::new("simctl")];
        all.extend(args.iter().map(AsRef::as_ref));
        command::run(&self.xcrun, &all, timeout, cap).map_err(setup_message)
    }

    /// Runs and fails with `emulator_command_failed` (stderr tail) on a
    /// nonzero exit.
    pub fn check<S: AsRef<OsStr>>(
        &self,
        what: &str,
        args: &[S],
        timeout: Duration,
    ) -> Result<Output, EmulatorError> {
        let output = self.run(args, timeout)?;
        if output.success() {
            Ok(output)
        } else {
            Err(output.failure(what))
        }
    }

    pub fn list(&self) -> Result<SimList, EmulatorError> {
        let output = self.check("simctl list", &["list", "-j"], LIST_TIMEOUT)?;
        SimList::parse(&output.stdout)
    }

    /// Devices only, under the census budget (A15).
    pub fn list_devices(&self, timeout: Duration) -> Result<SimList, EmulatorError> {
        let output = self.check("simctl list", &["list", "-j", "devices"], timeout)?;
        SimList::parse(&output.stdout)
    }
}

/// Orca's sentence for a missing simctl (A12).
pub const SIMCTL_MISSING: &str = "Xcode Simulator tools are unavailable. Install full Xcode, open it once, then select it with `sudo xcode-select --switch /Applications/Xcode.app/Contents/Developer`.";

fn setup_message(error: EmulatorError) -> EmulatorError {
    if error.code == ErrorCode::SetupMissing {
        EmulatorError::new(ErrorCode::SetupMissing, SIMCTL_MISSING)
    } else {
        error
    }
}

/// Whether simctl's own output says the tools are missing (A12).
pub fn says_simctl_missing(text: &str) -> bool {
    let lower = text.to_lowercase();
    (lower.contains("unable to find utility") && lower.contains("simctl"))
        || lower.contains("not a developer tool")
}

/// An `.app` the simulator can install: an absolute directory ending in
/// `.app`.
pub fn check_app_bundle(path: &Path) -> Result<(), EmulatorError> {
    if !path.is_absolute() {
        return Err(EmulatorError::invalid_argument(format!(
            "{} is not an absolute path.",
            path.display()
        )));
    }
    if path.extension().and_then(|e| e.to_str()) != Some("app") {
        return Err(EmulatorError::invalid_argument(format!(
            "{} is not an .app bundle; build the app for the iOS Simulator and pass its .app.",
            path.display()
        )));
    }
    if !path.is_dir() {
        return Err(EmulatorError::invalid_argument(format!(
            "{} does not exist.",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_apps_leave_system_apps_out() {
        let list = serde_json::json!({
            "com.apple.Preferences": {"ApplicationType": "System", "CFBundleDisplayName": "Settings"},
            "dev.socode.b": {"ApplicationType": "User", "CFBundleName": "B"},
            "dev.socode.a": {"ApplicationType": "User", "CFBundleDisplayName": "A", "CFBundleShortVersionString": "1.0"},
        });
        assert_eq!(
            user_apps(&list),
            vec![
                serde_json::json!({"app": "dev.socode.a", "name": "A", "version": "1.0"}),
                serde_json::json!({"app": "dev.socode.b", "name": "B"}),
            ]
        );
        assert!(user_apps(&serde_json::Value::Null).is_empty());
    }

    const FIXTURE: &str = include_str!("fixtures/simctl-list.json");

    fn list() -> SimList {
        SimList::parse(FIXTURE.as_bytes()).unwrap()
    }

    #[test]
    fn reads_this_machines_list() {
        let list = list();
        assert_eq!(list.runtimes.len(), 2);
        assert_eq!(list.available_ios_runtimes().count(), 2);
        let devices = list.ios_devices();
        assert_eq!(devices.len(), 7);
        let pro = devices.iter().find(|d| d.name == "iPhone 18 Pro").unwrap();
        assert_eq!(pro.id.as_str(), "4DDA5F76-1787-491B-BDB3-6A649B49B503");
        assert_eq!(pro.kind, DeviceKind::Simulator);
        assert_eq!(pro.platform, Platform::Ios);
        assert_eq!(pro.state, DeviceState::Shutdown);
        assert_eq!(pro.os_version.as_deref(), Some("iOS 27.0 (24A434)"));
        assert_eq!(
            pro.runtime_id.as_deref(),
            Some("com.apple.CoreSimulator.SimRuntime.iOS-27-0")
        );
        assert_eq!(pro.last_used_at.as_deref(), Some("2026-12-19T16:25:26Z"));
        let booted = devices.iter().find(|d| d.name == "iPhone 17").unwrap();
        assert_eq!(booted.state, DeviceState::Booted);
        let ipad = list
            .device_type("com.apple.CoreSimulator.SimDeviceType.iPad-Air-11-inch-M4")
            .unwrap();
        assert_eq!(ipad.product_family.as_deref(), Some("iPad"));
        assert_eq!(pro.form_factor, FormFactor::Phone);
        let tablet = SimDeviceEntry {
            device_type_identifier: Some(ipad.identifier.clone()),
            ..SimDeviceEntry::default()
        };
        assert_eq!(list.form_factor(&tablet), FormFactor::Tablet);
        // Without device types (`list -j devices`): from the identifier.
        let bare = SimList::default();
        assert_eq!(bare.form_factor(&tablet), FormFactor::Tablet);
        let tv = SimDeviceEntry {
            device_type_identifier: Some(
                "com.apple.CoreSimulator.SimDeviceType.Apple-TV-4K".into(),
            ),
            ..SimDeviceEntry::default()
        };
        assert_eq!(bare.form_factor(&tv), FormFactor::Unknown);
        assert_eq!(
            bare.form_factor(&SimDeviceEntry::default()),
            FormFactor::Unknown
        );
        assert_eq!(form_factor_of_family("Apple Watch"), FormFactor::Unknown);
        let (key, entry) = list.entry("bbf5250e-58a3-4ab6-8ccc-38dce8318d05").unwrap();
        assert_eq!(entry.name, "iPhone 17e");
        assert!(is_ios_runtime(key));
    }

    #[test]
    fn other_platforms_states_and_unavailable_devices() {
        let json = r#"{
          "runtimes": [
            {"identifier": "com.apple.CoreSimulator.SimRuntime.iOS-26-0", "name": "iOS 26.0", "buildversion": "23A1", "isAvailable": false, "availabilityError": "runtime profile not found"},
            {"identifier": "com.apple.CoreSimulator.SimRuntime.watchOS-12-0", "name": "watchOS 12.0", "isAvailable": true}
          ],
          "devices": {
            "com.apple.CoreSimulator.SimRuntime.watchOS-12-0": [
              {"udid": "00000000-0000-0000-0000-00000000000A", "name": "Apple Watch", "state": "Booted", "isAvailable": true}
            ],
            "com.apple.CoreSimulator.SimRuntime.iOS-26-0": [
              {"udid": "00000000-0000-0000-0000-000000000001", "name": "iPhone Old", "state": "Shutdown", "isAvailable": true}
            ],
            "com.apple.CoreSimulator.SimRuntime.iOS-27-1": [
              {"udid": "00000000-0000-0000-0000-000000000002", "name": "iPhone A", "state": "Shutting Down", "isAvailable": true},
              {"udid": "00000000-0000-0000-0000-000000000003", "name": "iPhone B", "state": "Shutdown", "isAvailable": false, "availabilityError": "unavailable, device type profile not found"},
              {"udid": "00000000-0000-0000-0000-000000000004", "name": "iPhone C", "state": "Booting"}
            ]
          }
        }"#;
        let list = SimList::parse(json.as_bytes()).unwrap();
        assert_eq!(list.available_ios_runtimes().count(), 0);
        let devices = list.ios_devices();
        let names: Vec<&str> = devices.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            ["iPhone A", "iPhone B", "iPhone C", "iPhone Old"],
            "no watch, newest runtime first"
        );
        assert_eq!(devices[0].state, DeviceState::Booting);
        assert_eq!(
            devices[0].os_version.as_deref(),
            Some("iOS 27.1"),
            "key fallback"
        );
        assert_eq!(devices[1].state, DeviceState::Unavailable);
        assert_eq!(
            devices[1].unavailable_reason.as_deref(),
            Some("unavailable, device type profile not found")
        );
        assert_eq!(devices[2].state, DeviceState::Booting);
        assert_eq!(devices[3].state, DeviceState::Unavailable);
        assert_eq!(
            devices[3].unavailable_reason.as_deref(),
            Some("runtime profile not found")
        );
        assert!(SimList::parse(b"not json").is_err());
        assert_eq!(SimList::parse(b"{}").unwrap().ios_devices().len(), 0);
    }

    #[test]
    fn runtime_names() {
        assert_eq!(
            runtime_label("com.apple.CoreSimulator.SimRuntime.iOS-18-1", None),
            "iOS 18.1"
        );
        assert_eq!(runtime_label("odd", None), "odd");
        let runtime = SimRuntimeEntry {
            identifier: "k".into(),
            name: Some("iOS 27.0".into()),
            buildversion: Some("24A434".into()),
            ..SimRuntimeEntry::default()
        };
        assert_eq!(runtime_label("k", Some(&runtime)), "iOS 27.0 (24A434)");
        assert_eq!(device_state("Booted"), DeviceState::Booted);
        assert_eq!(device_state("Shutting Down"), DeviceState::Booting);
        assert_eq!(device_state("Shutdown"), DeviceState::Shutdown);
        assert_eq!(device_state("Weird"), DeviceState::Shutdown);
    }

    fn named(names: &[(&str, &str)]) -> Vec<Device> {
        names
            .iter()
            .map(|(udid, name)| Device {
                platform: Platform::Ios,
                id: DeviceId::new(*udid),
                name: name.to_string(),
                kind: DeviceKind::Simulator,
                state: DeviceState::Shutdown,
                unavailable_reason: None,
                os_version: Some("iOS 27.0".into()),
                api_level: None,
                runtime_id: None,
                last_used_at: None,
                form_factor: FormFactor::Phone,
            })
            .collect()
    }

    #[test]
    fn selectors_resolve_udid_then_exact_then_substring() {
        let devices = list().ios_devices();
        assert_eq!(
            resolve("4dda5f76-1787-491b-bdb3-6a649b49b503", &devices)
                .unwrap()
                .as_str(),
            "4DDA5F76-1787-491B-BDB3-6A649B49B503"
        );
        // "iPhone 17" is exact even though "iPhone 17e" contains it.
        assert_eq!(
            resolve("iPhone 17", &devices).unwrap().as_str(),
            "8935C009-3440-4EF5-A0C4-D29AADCA2EBD"
        );
        assert_eq!(
            resolve("iphone 17E", &devices).unwrap().as_str(),
            "BBF5250E-58A3-4AB6-8CCC-38DCE8318D05"
        );
        assert_eq!(
            resolve("Air 11", &devices).unwrap().as_str(),
            "3DC1C65E-48E5-4D22-8B2F-93F77ABD7E8E"
        );
        let error = resolve("iPhone 18", &devices).unwrap_err();
        assert_eq!(error.code, ErrorCode::DeviceNotFound);
        assert!(error.message.contains("several"), "{error}");
        assert!(error
            .message
            .contains("44EE75D9-A638-4341-A9CB-32D2426B3F31"));
        assert_eq!(
            resolve("Pixel", &devices).unwrap_err().code,
            ErrorCode::DeviceNotFound
        );
        assert_eq!(
            resolve(" ", &devices).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn the_same_name_in_two_runtimes_is_ambiguous() {
        let devices = named(&[
            ("00000000-0000-0000-0000-000000000001", "iPhone 17"),
            ("00000000-0000-0000-0000-000000000002", "iPhone 17"),
            ("00000000-0000-0000-0000-000000000003", "iPhone 17 Pro"),
        ]);
        let error = resolve("iPhone 17", &devices).unwrap_err();
        assert!(error.message.contains("several"));
        assert!(error
            .message
            .contains("00000000-0000-0000-0000-000000000001"));
        assert!(error
            .message
            .contains("00000000-0000-0000-0000-000000000002"));
        assert!(!error
            .message
            .contains("00000000-0000-0000-0000-000000000003"));
        assert_eq!(
            resolve("17 pro", &devices).unwrap().as_str(),
            "00000000-0000-0000-0000-000000000003"
        );
    }

    #[test]
    fn udids() {
        assert!(is_udid("4DDA5F76-1787-491B-BDB3-6A649B49B503"));
        assert!(is_udid("4dda5f76-1787-491b-bdb3-6a649b49b503"));
        assert!(!is_udid("4DDA5F76-1787-491B-BDB3-6A649B49B50"));
        assert!(!is_udid("4DDA5F76_1787-491B-BDB3-6A649B49B503"));
        assert!(!is_udid("emulator-5554"));
        assert!(!is_udid("avd:Pixel_9"));
        assert!(!is_udid("GDDA5F76-1787-491B-BDB3-6A649B49B503"));
    }

    #[test]
    fn simctl_answers() {
        assert!(already_booted(
            "An error was encountered processing the command (domain=com.apple.CoreSimulator.SimError, code=405):\nUnable to boot device in current state: Booted"
        ));
        assert!(!already_booted(
            "Unable to boot device in current state: Shutting Down"
        ));
        assert!(already_shut_down(
            "Unable to shutdown device in current state: Shutdown"
        ));
        assert!(already_shut_down("current state:shutdown."));
        assert!(!already_shut_down("current state: Shutdowns"));
        assert!(!already_shut_down("current state: Booted"));
        let hub = |status: i32, out: &str| Output {
            status: Some(status),
            stdout: out.as_bytes().to_vec(),
            ..Output::default()
        };
        assert!(device_hub_active(&hub(
            0,
            "com.apple.coredevice.dtuhidd.active 1\n"
        )));
        assert!(!device_hub_active(&hub(
            0,
            "com.apple.coredevice.dtuhidd.active 0\n"
        )));
        assert!(!device_hub_active(&hub(
            1,
            "com.apple.coredevice.dtuhidd.active 1\n"
        )));
        assert!(!device_hub_active(&hub(0, "other.key 1")));
        assert_eq!(launched_pid("com.apple.Preferences: 4242\n"), Some(4242));
        assert_eq!(launched_pid("nothing"), None);
        let appinfo = "{\n    ApplicationType = System;\n    CFBundleDisplayName = Settings;\n    CFBundleExecutable = Preferences;\n    CFBundleIdentifier = \"com.apple.Preferences\";\n}";
        assert_eq!(
            appinfo_value(appinfo, "CFBundleExecutable").as_deref(),
            Some("Preferences")
        );
        assert_eq!(
            appinfo_value(appinfo, "CFBundleIdentifier").as_deref(),
            Some("com.apple.Preferences")
        );
        assert_eq!(appinfo_value(appinfo, "Missing"), None);
        assert!(says_simctl_missing(
            "xcrun: error: unable to find utility \"simctl\", not a developer tool or in PATH"
        ));
        assert!(!says_simctl_missing("ok"));
    }

    #[test]
    fn privacy_arguments() {
        assert_eq!(
            privacy_args(PermissionOp::Grant, Some("Photos"), Some("com.example.app")).unwrap(),
            ["grant", "photos", "com.example.app"]
        );
        assert_eq!(
            privacy_args(PermissionOp::Reset, Some("all"), None).unwrap(),
            ["reset", "all"]
        );
        assert_eq!(
            privacy_args(PermissionOp::Reset, Some("location_always"), Some("a.b")).unwrap(),
            ["reset", "location-always", "a.b"]
        );
        for (op, service, app, code) in [
            (
                PermissionOp::Grant,
                Some("camera"),
                Some("a.b"),
                ErrorCode::Unsupported,
            ),
            (
                PermissionOp::Grant,
                Some("notifications"),
                Some("a.b"),
                ErrorCode::Unsupported,
            ),
            (
                PermissionOp::Grant,
                Some("bluetooth"),
                Some("a.b"),
                ErrorCode::InvalidArgument,
            ),
            (
                PermissionOp::Grant,
                Some("photos"),
                None,
                ErrorCode::InvalidArgument,
            ),
            (
                PermissionOp::Revoke,
                None,
                Some("a.b"),
                ErrorCode::InvalidArgument,
            ),
        ] {
            assert_eq!(privacy_args(op, service, app).unwrap_err().code, code);
        }
    }

    #[test]
    fn exec_command_lines() {
        let udid = "4DDA5F76-1787-491B-BDB3-6A649B49B503";
        assert_eq!(
            exec_args("xcrun simctl listapps {device}", udid).unwrap(),
            ["listapps", udid]
        );
        assert_eq!(
            exec_args(
                r#"spawn {device} defaults read 'com.apple.Preferences' "Some Key""#,
                udid
            )
            .unwrap(),
            [
                "spawn",
                udid,
                "defaults",
                "read",
                "com.apple.Preferences",
                "Some Key"
            ]
        );
        assert_eq!(
            exec_args(
                "simctl get_app_container {device} com.example.app data",
                udid
            )
            .unwrap(),
            ["get_app_container", udid, "com.example.app", "data"]
        );
        assert_eq!(
            exec_args("status_bar {device} override --time 9:41", udid).unwrap()[0],
            "status_bar"
        );
        for refused in [
            "erase {device}",
            "simctl shutdown {device}",
            "boot {device}",
            "delete unavailable",
            "openurl booted https://example.com",
            "privacy all reset all",
            "listapps 44EE75D9-A638-4341-A9CB-32D2426B3F31",
            "",
            "xcrun simctl",
            "spawn {device} 'unclosed",
        ] {
            assert_eq!(
                exec_args(refused, udid).unwrap_err().code,
                ErrorCode::InvalidArgument,
                "{refused}"
            );
        }
        assert_eq!(
            split_command(r#"a\ b "c \"d\"" 'e\f' """#).unwrap(),
            ["a b", "c \"d\"", "e\\f", ""]
        );
    }

    #[test]
    fn app_bundles_must_be_absolute_apps() {
        assert_eq!(
            check_app_bundle(Path::new("relative/My.app"))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            check_app_bundle(Path::new("/tmp/My.ipa")).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            check_app_bundle(Path::new("/nonexistent/socode/My.app"))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        let dir = std::env::temp_dir().join(format!("socode-simctl-{}.app", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        check_app_bundle(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
