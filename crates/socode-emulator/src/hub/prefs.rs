//! Which device an attach picks: the opening preference for the tab (A10),
//! the default order for agents (A11), and the recent devices (A9). Pure
//! functions over a device list, ported from Orca's
//! `emulator-opening-preference.ts` and `emulator-default-attach-device.ts`.

use crate::contract::{Device, DeviceId, DeviceKind, Platform};
use crate::error::{EmulatorError, ErrorCode};
use crate::hub_api::SelectionRequired;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// At most this many recent devices are kept.
pub const MAX_RECENT_DEVICES: usize = 20;

/// What a new emulator tab opens (E1 "When opening").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpeningMode {
    /// The device chosen last (`recent[0]`).
    #[default]
    #[serde(rename = "last-used")]
    LastUsed,
    /// Always show the device picker.
    #[serde(rename = "ask")]
    Ask,
    /// The configured default device.
    #[serde(rename = "specific")]
    Specific,
}

impl OpeningMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            OpeningMode::LastUsed => "last-used",
            OpeningMode::Ask => "ask",
            OpeningMode::Specific => "specific",
        }
    }

    /// The saved preference, or with nothing saved, `specific` when a
    /// default device is set and `last-used` otherwise (Orca's
    /// `getEmulatorOpeningMode`).
    pub fn from_saved(saved: Option<&str>, default_device: Option<&str>) -> OpeningMode {
        match saved.map(str::trim) {
            Some("last-used") => OpeningMode::LastUsed,
            Some("ask") => OpeningMode::Ask,
            Some("specific") => OpeningMode::Specific,
            _ if default_device.is_some_and(|d| !d.trim().is_empty()) => OpeningMode::Specific,
            _ => OpeningMode::LastUsed,
        }
    }
}

/// How a recent device is identified: an AVD by its name (its serial changes
/// with every boot), anything else by its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecentKind {
    Avd,
    Device,
}

/// One remembered device (`mobile_emulator_recent_devices`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentDevice {
    pub platform: Platform,
    pub kind: RecentKind,
    pub id: String,
    pub name: String,
    /// RFC 3339.
    pub last_used_at: String,
}

impl RecentDevice {
    fn same_identity(&self, other: &RecentDevice) -> bool {
        self.platform == other.platform && self.kind == other.kind && self.id == other.id
    }
}

fn is_android_virtual(device: &Device) -> bool {
    device.platform == Platform::Android
        && matches!(device.kind, DeviceKind::Avd | DeviceKind::Emulator)
}

/// The identity `device` is remembered by, or `None` for a running emulator
/// without an AVD name (`emulator-5554` named after its serial), which could
/// not be found again.
pub fn device_preference(device: &Device, last_used_at: &str) -> Option<RecentDevice> {
    let avd = is_android_virtual(device);
    if avd && device.id.as_str() == device.name && device.name.starts_with("emulator-") {
        return None;
    }
    Some(RecentDevice {
        platform: device.platform,
        kind: if avd {
            RecentKind::Avd
        } else {
            RecentKind::Device
        },
        id: if avd {
            device.name.clone()
        } else {
            device.id.0.clone()
        },
        name: device.name.clone(),
        last_used_at: last_used_at.to_string(),
    })
}

/// `recent` with `device` first, without duplicates, at most
/// [`MAX_RECENT_DEVICES`]. A device that cannot be remembered leaves the list
/// as it is.
pub fn remember(device: &Device, recent: &[RecentDevice], now: &str) -> Vec<RecentDevice> {
    let Some(next) = device_preference(device, now) else {
        return recent.to_vec();
    };
    let mut list = vec![next.clone()];
    list.extend(
        recent
            .iter()
            .filter(|item| !item.same_identity(&next))
            .cloned(),
    );
    list.truncate(MAX_RECENT_DEVICES);
    list
}

/// Whether `target` (a configured default or a selector from the picker)
/// names `device`: its id, or an AVD's name. `avd:<name>` also names the
/// AVD's running emulator, which the list shows under its serial once adb
/// sees it (a choice made while it was still stopped stays valid).
pub fn matches_target(device: &Device, target: &str) -> bool {
    if device.id.as_str() == target {
        return true;
    }
    if !is_android_virtual(device) {
        return false;
    }
    let name = target.strip_prefix(DeviceId::AVD_PREFIX).unwrap_or(target);
    device.name == name
}

/// The worktree's current device if it is listed, available and booted.
pub fn booted_workspace_device<'a>(
    devices: &'a [Device],
    current: Option<&DeviceId>,
) -> Option<&'a Device> {
    let current = current?;
    devices
        .iter()
        .find(|d| &d.id == current && d.is_available() && d.is_booted())
}

/// What the tab opens (A10): a device, or why the picker must ask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opening {
    Device(DeviceId),
    Required(SelectionRequired),
}

/// Orca's `resolveEmulatorOpeningPreference`: the worktree's booted device
/// wins in every mode; `ask` asks; `specific` opens the default device;
/// `last-used` the newest recent one.
pub fn resolve_opening(
    mode: OpeningMode,
    default_device: Option<&str>,
    recent: &[RecentDevice],
    devices: &[Device],
    current: Option<&DeviceId>,
) -> Opening {
    if let Some(device) = booted_workspace_device(devices, current) {
        return Opening::Device(device.id.clone());
    }
    let candidate = match mode {
        OpeningMode::Ask => return Opening::Required(SelectionRequired::Ask),
        OpeningMode::Specific => {
            let Some(target) = default_device.filter(|t| !t.trim().is_empty()) else {
                return Opening::Required(SelectionRequired::FirstUse);
            };
            devices.iter().find(|d| matches_target(d, target))
        }
        OpeningMode::LastUsed => {
            let Some(last) = recent.first() else {
                return Opening::Required(SelectionRequired::FirstUse);
            };
            devices.iter().find(|d| {
                device_preference(d, "").is_some_and(|identity| identity.same_identity(last))
            })
        }
    };
    match candidate {
        None => Opening::Required(SelectionRequired::Missing),
        Some(device) if !device.is_available() => Opening::Required(SelectionRequired::Unavailable),
        Some(device) => Opening::Device(device.id.clone()),
    }
}

fn is_iphone(device: &Device) -> bool {
    device.platform == Platform::Ios && device.name.to_ascii_lowercase().contains("iphone")
}

/// The device an agent's `emulator_attach` without `device` gets (A11): the
/// worktree's still-booted device, the configured one (specific mode only),
/// a booted iPhone, any booted device, an available iPhone, any available
/// device, anything. Unlike Orca the list is always read first, so a
/// configured device that is missing or unavailable falls through, and
/// `platform` filters every rule.
pub fn default_attach_device(
    devices: &[Device],
    current: Option<&DeviceId>,
    configured: Option<&str>,
    platform: Option<Platform>,
) -> Result<DeviceId, EmulatorError> {
    let all: Vec<&Device> = devices
        .iter()
        .filter(|d| platform.is_none_or(|p| d.platform == p))
        .collect();
    let available: Vec<&Device> = all.iter().copied().filter(|d| d.is_available()).collect();
    let booted: Vec<&Device> = available
        .iter()
        .copied()
        .filter(|d| d.is_booted())
        .collect();
    if let Some(current) = current {
        if let Some(device) = booted.iter().find(|d| &d.id == current) {
            return Ok(device.id.clone());
        }
    }
    if let Some(target) = configured.filter(|t| !t.trim().is_empty()) {
        if let Some(device) = available.iter().find(|d| matches_target(d, target)) {
            return Ok(device.id.clone());
        }
    }
    let pick = booted
        .iter()
        .find(|d| is_iphone(d))
        .or_else(|| booted.first())
        .or_else(|| available.iter().find(|d| is_iphone(d)))
        .or_else(|| available.first())
        .or_else(|| all.first());
    match pick {
        Some(device) => Ok(device.id.clone()),
        None => Err(EmulatorError::new(
            ErrorCode::DeviceNotFound,
            match platform {
                Some(platform) => format!(
                    "No {} device exists. Create a simulator in Xcode or a virtual device in Android Studio, then try again.",
                    platform.label()
                ),
                None => "No device exists. Create a simulator in Xcode or a virtual device in Android Studio, then try again.".to_string(),
            },
        )),
    }
}

/// Now as RFC 3339 in UTC, to the second (`2026-12-19T10:04:05Z`).
pub fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    rfc3339(secs)
}

/// Seconds since the Unix epoch as RFC 3339 in UTC.
pub fn rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::DeviceState;

    fn device(
        platform: Platform,
        id: &str,
        name: &str,
        kind: DeviceKind,
        state: DeviceState,
    ) -> Device {
        Device {
            platform,
            id: DeviceId::new(id),
            name: name.into(),
            kind,
            state,
            unavailable_reason: None,
            os_version: None,
            api_level: None,
            runtime_id: None,
            last_used_at: None,
            form_factor: Default::default(),
        }
    }

    fn iphone(id: &str, state: DeviceState) -> Device {
        device(
            Platform::Ios,
            id,
            &format!("iPhone {id}"),
            DeviceKind::Simulator,
            state,
        )
    }

    fn recent(platform: Platform, kind: RecentKind, id: &str) -> RecentDevice {
        RecentDevice {
            platform,
            kind,
            id: id.into(),
            name: id.into(),
            last_used_at: "2026-12-19T00:00:00Z".into(),
        }
    }

    /// The picker's `avd:<name>` keeps naming the AVD once its emulator is
    /// listed under its serial (a second pick while it boots).
    #[test]
    fn an_avd_target_names_its_running_emulator() {
        let stopped = device(
            Platform::Android,
            "avd:cagdass",
            "cagdass",
            DeviceKind::Avd,
            DeviceState::Shutdown,
        );
        let running = device(
            Platform::Android,
            "emulator-5554",
            "cagdass",
            DeviceKind::Emulator,
            DeviceState::Booting,
        );
        let phone = device(
            Platform::Android,
            "R5CT1234",
            "cagdass",
            DeviceKind::Physical,
            DeviceState::Booted,
        );
        for target in ["avd:cagdass", "cagdass"] {
            assert!(matches_target(&stopped, target), "{target}");
            assert!(matches_target(&running, target), "{target}");
            assert!(!matches_target(&phone, target), "{target}");
        }
        assert!(matches_target(&running, "emulator-5554"));
        assert!(!matches_target(&running, "avd:other"));
        assert!(!matches_target(
            &iphone("cagdass", DeviceState::Booted),
            "avd:cagdass"
        ));
    }

    #[test]
    fn opening_mode_defaults() {
        assert_eq!(OpeningMode::from_saved(None, None), OpeningMode::LastUsed);
        assert_eq!(
            OpeningMode::from_saved(None, Some("X")),
            OpeningMode::Specific
        );
        assert_eq!(
            OpeningMode::from_saved(Some("ask"), Some("X")),
            OpeningMode::Ask
        );
        assert_eq!(
            serde_json::to_string(&OpeningMode::LastUsed).unwrap(),
            "\"last-used\""
        );
    }

    #[test]
    fn recents_are_newest_first_unique_and_capped() {
        let mut list = Vec::new();
        for n in 0..25 {
            list = remember(&iphone(&format!("D{n}"), DeviceState::Booted), &list, "t");
        }
        assert_eq!(list.len(), MAX_RECENT_DEVICES);
        assert_eq!(list[0].id, "D24");
        list = remember(&iphone("D20", DeviceState::Booted), &list, "t");
        assert_eq!(list[0].id, "D20");
        assert_eq!(list.iter().filter(|r| r.id == "D20").count(), 1);
    }

    #[test]
    fn avds_are_remembered_by_name_and_nameless_emulators_not_at_all() {
        let running = device(
            Platform::Android,
            "emulator-5554",
            "Pixel_9",
            DeviceKind::Emulator,
            DeviceState::Booted,
        );
        let pref = device_preference(&running, "t").unwrap();
        assert_eq!((pref.kind, pref.id.as_str()), (RecentKind::Avd, "Pixel_9"));
        let nameless = device(
            Platform::Android,
            "emulator-5556",
            "emulator-5556",
            DeviceKind::Emulator,
            DeviceState::Booted,
        );
        assert_eq!(device_preference(&nameless, "t"), None);
        assert!(remember(&nameless, &[], "t").is_empty());
        let off = device(
            Platform::Android,
            "avd:Pixel_9",
            "Pixel_9",
            DeviceKind::Avd,
            DeviceState::Shutdown,
        );
        // The running emulator and the AVD off are one identity.
        let list = remember(&off, &remember(&running, &[], "t"), "t");
        assert_eq!(list.len(), 1);
    }

    #[test]
    fn opening_preference() {
        let devices = vec![
            iphone("A", DeviceState::Booted),
            iphone("B", DeviceState::Shutdown),
            Device {
                state: DeviceState::Unavailable,
                ..iphone("C", DeviceState::Shutdown)
            },
        ];
        let a = DeviceId::new("A");
        // The worktree's booted device wins in every mode.
        for mode in [
            OpeningMode::Ask,
            OpeningMode::Specific,
            OpeningMode::LastUsed,
        ] {
            assert_eq!(
                resolve_opening(mode, Some("B"), &[], &devices, Some(&a)),
                Opening::Device(a.clone())
            );
        }
        let none = None;
        assert_eq!(
            resolve_opening(OpeningMode::Ask, None, &[], &devices, none),
            Opening::Required(SelectionRequired::Ask)
        );
        assert_eq!(
            resolve_opening(OpeningMode::Specific, None, &[], &devices, none),
            Opening::Required(SelectionRequired::FirstUse)
        );
        assert_eq!(
            resolve_opening(OpeningMode::Specific, Some("B"), &[], &devices, none),
            Opening::Device(DeviceId::new("B"))
        );
        assert_eq!(
            resolve_opening(OpeningMode::Specific, Some("Z"), &[], &devices, none),
            Opening::Required(SelectionRequired::Missing)
        );
        assert_eq!(
            resolve_opening(OpeningMode::Specific, Some("C"), &[], &devices, none),
            Opening::Required(SelectionRequired::Unavailable)
        );
        assert_eq!(
            resolve_opening(OpeningMode::LastUsed, None, &[], &devices, none),
            Opening::Required(SelectionRequired::FirstUse)
        );
        let last = [recent(Platform::Ios, RecentKind::Device, "B")];
        assert_eq!(
            resolve_opening(OpeningMode::LastUsed, None, &last, &devices, none),
            Opening::Device(DeviceId::new("B"))
        );
        let gone = [recent(Platform::Ios, RecentKind::Device, "Q")];
        assert_eq!(
            resolve_opening(OpeningMode::LastUsed, None, &gone, &devices, none),
            Opening::Required(SelectionRequired::Missing)
        );
    }

    #[test]
    fn default_order_for_agents() {
        let pixel = device(
            Platform::Android,
            "emulator-5554",
            "Pixel",
            DeviceKind::Emulator,
            DeviceState::Booted,
        );
        let ipad = device(
            Platform::Ios,
            "P",
            "iPad Air",
            DeviceKind::Simulator,
            DeviceState::Booted,
        );
        let off_phone = iphone("O", DeviceState::Shutdown);
        let booted_phone = iphone("Q", DeviceState::Booted);
        let all = vec![
            pixel.clone(),
            ipad.clone(),
            off_phone.clone(),
            booted_phone.clone(),
        ];
        let pick = |devices: &[Device], current: Option<&str>, configured, platform| {
            default_attach_device(
                devices,
                current.map(DeviceId::new).as_ref(),
                configured,
                platform,
            )
            .map(|d| d.0)
        };
        // Current booted device first, then the configured one.
        assert_eq!(pick(&all, Some("P"), Some("O"), None).unwrap(), "P");
        assert_eq!(pick(&all, None, Some("O"), None).unwrap(), "O");
        // A configured device that is missing falls through to a booted iPhone.
        assert_eq!(pick(&all, None, Some("gone"), None).unwrap(), "Q");
        // A platform filters every rule.
        assert_eq!(
            pick(&all, Some("P"), None, Some(Platform::Android)).unwrap(),
            "emulator-5554"
        );
        // Any booted, then an available iPhone, then anything available.
        assert_eq!(
            pick(&[pixel.clone(), off_phone.clone()], None, None, None).unwrap(),
            "emulator-5554"
        );
        assert_eq!(
            pick(std::slice::from_ref(&off_phone), None, None, None).unwrap(),
            "O"
        );
        let broken = Device {
            state: DeviceState::Unavailable,
            ..iphone("U", DeviceState::Shutdown)
        };
        assert_eq!(pick(&[broken], None, None, None).unwrap(), "U");
        assert_eq!(pick(&all, None, None, None).unwrap(), "Q");
        let none = default_attach_device(&[ipad], None, None, Some(Platform::Android)).unwrap_err();
        assert_eq!(none.code, ErrorCode::DeviceNotFound);
        assert!(none.message.contains("Android"));
    }

    #[test]
    fn rfc3339_dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_798_675_445), "2026-12-31T00:04:05Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
    }
}
