//! A device's hardware buttons from its DeviceKit chrome (C12): the device
//! type's `capabilities.plist` names the chrome
//! (`displays[].chromeIdentifier`), and
//! `/Library/Developer/DeviceKit/Chrome/<id>.devicechrome/Contents/Resources/chrome.json`
//! lists `inputs[]: {name, usagePage, usage}`.
//!
//! Follows serve-sim 0.1.47's reading of the chrome in `src/` (Apache-2.0,
//! github.com/EvanBacon/serve-sim); modified for SOCode: read in Rust from
//! the files, with the usual iPhone buttons as a fallback.

use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const CHROME_ROOT: &str = "/Library/Developer/DeviceKit/Chrome";
const CHROME_PREFIX: &str = "com.apple.dt.devicekit.chrome.";

/// One physical button: a HID usage page and usage.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChromeInput {
    pub name: String,
    pub usage_page: u32,
    pub usage: u32,
}

/// What iPhones have when the chrome cannot be read (Xcode 27.2's
/// `phone11`): volume 12/233 and 12/234, power 12/48, action 11/45.
pub fn default_inputs() -> Vec<ChromeInput> {
    [
        ("action", 11, 45),
        ("volume-up", 12, 233),
        ("volume-down", 12, 234),
        ("power", 12, 48),
    ]
    .into_iter()
    .map(|(name, usage_page, usage)| ChromeInput {
        name: name.into(),
        usage_page,
        usage,
    })
    .collect()
}

/// The chrome named by the integrated display in a `capabilities.plist`.
pub fn chrome_identifier(capabilities: &Value) -> Option<String> {
    let displays = capabilities
        .get("capabilities")
        .and_then(|c| c.get("displays"))
        .or_else(|| capabilities.get("displays"))?
        .as_array()?;
    displays
        .iter()
        .filter(|d| d.get("displayType").and_then(Value::as_str) == Some("integrated"))
        .find_map(|d| d.get("chromeIdentifier").and_then(Value::as_str))
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

/// `com.apple.dt.devicekit.chrome.phone11` → `<root>/phone11.devicechrome/Contents/Resources/chrome.json`.
pub fn chrome_json_path(root: &Path, identifier: &str) -> Option<PathBuf> {
    let name = identifier.strip_prefix(CHROME_PREFIX).unwrap_or(identifier);
    if name.is_empty() || name.contains('/') || name.contains("..") {
        return None;
    }
    Some(
        root.join(format!("{name}.devicechrome"))
            .join("Contents/Resources/chrome.json"),
    )
}

/// The buttons in a `chrome.json`.
pub fn parse_inputs(json: &[u8]) -> Vec<ChromeInput> {
    #[derive(Deserialize)]
    struct Chrome {
        #[serde(default)]
        inputs: Vec<Value>,
    }
    let Ok(chrome) = serde_json::from_slice::<Chrome>(json) else {
        return Vec::new();
    };
    chrome
        .inputs
        .into_iter()
        .filter_map(|input| serde_json::from_value(input).ok())
        .collect()
}

/// The buttons of a device type bundle, or [`default_inputs`].
pub fn inputs_for_device_type(
    bundle: &Path,
    read_plist: impl Fn(&Path) -> Option<Value>,
) -> Vec<ChromeInput> {
    let found = read_plist(&bundle.join("Contents/Resources/capabilities.plist"))
        .as_ref()
        .and_then(chrome_identifier)
        .and_then(|id| chrome_json_path(Path::new(CHROME_ROOT), &id))
        .and_then(|path| std::fs::read(path).ok())
        .map(|json| parse_inputs(&json))
        .filter(|inputs| !inputs.is_empty());
    found.unwrap_or_else(default_inputs)
}

/// The chrome name of a button the tools know (`volume_up` → `volume-up`).
pub fn chrome_name(button: &str) -> String {
    button.replace('_', "-")
}

/// Finds a button by tool name.
pub fn find<'a>(inputs: &'a [ChromeInput], button: &str) -> Option<&'a ChromeInput> {
    let name = chrome_name(button);
    inputs.iter().find(|i| i.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_chrome_of_a_device_type() {
        let capabilities = json!({
            "capabilities": {
                "displays": [
                    {"displayType": "tvOut", "chromeIdentifier": "wrong"},
                    {"displayType": "integrated", "chromeIdentifier": "com.apple.dt.devicekit.chrome.phone13"}
                ]
            }
        });
        let id = chrome_identifier(&capabilities).unwrap();
        assert_eq!(id, "com.apple.dt.devicekit.chrome.phone13");
        assert_eq!(
            chrome_json_path(Path::new("/C"), &id).unwrap(),
            Path::new("/C/phone13.devicechrome/Contents/Resources/chrome.json")
        );
        assert_eq!(
            chrome_json_path(Path::new("/C"), "com.apple.dt.devicekit.chrome."),
            None
        );
        assert_eq!(chrome_json_path(Path::new("/C"), "../etc"), None);
        assert_eq!(chrome_identifier(&json!({"displays": []})), None);
    }

    #[test]
    fn parses_inputs_and_skips_odd_ones() {
        let json = br#"{"identifier":"x","inputs":[
            {"name":"mute","usagePage":11,"usage":46,"type":"button"},
            {"name":"home","usagePage":12,"usage":64},
            {"name":"broken"}
        ]}"#;
        let inputs = parse_inputs(json);
        assert_eq!(inputs.len(), 2);
        assert_eq!(find(&inputs, "home").unwrap().usage, 64);
        assert_eq!(find(&inputs, "mute").unwrap().usage_page, 11);
        assert!(parse_inputs(b"nope").is_empty());
        let defaults = default_inputs();
        let volume = find(&defaults, "volume_up").unwrap();
        assert_eq!((volume.usage_page, volume.usage), (12, 233));
        assert_eq!(find(&defaults, "power").unwrap().usage, 48);
        assert_eq!(find(&defaults, "volume_down").unwrap().usage, 234);
    }

    #[test]
    fn falls_back_to_iphone_buttons() {
        let inputs = inputs_for_device_type(Path::new("/nonexistent"), |_| None);
        assert_eq!(inputs, default_inputs());
    }

    /// The chrome files Xcode installed on this Mac, when present.
    #[test]
    fn reads_installed_chromes() {
        let path =
            Path::new(CHROME_ROOT).join("phone11.devicechrome/Contents/Resources/chrome.json");
        let Ok(json) = std::fs::read(path) else {
            return;
        };
        let inputs = parse_inputs(&json);
        assert!(find(&inputs, "volume_up").is_some());
        assert!(find(&inputs, "power").is_some());
    }
}
