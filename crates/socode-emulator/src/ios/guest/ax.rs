//! Simulator-wide accessibility settings (L6), through the guest program
//! `socode-sim-ax` (`crates/socode-sim-guest/src/ax.rs` has its protocol,
//! ported from serve-sim's `sim-ax-settings`).
//!
//! Host API: [`ax_settings`] reads every setting, [`set_ax_setting`]
//! changes one and answers the new state. Running apps pick the change up
//! live (the setters post the Darwin notifications Settings posts).

use super::assets;
use crate::error::{EmulatorError, ErrorCode};
use crate::ios::simctl::{Simctl, SHORT_TIMEOUT};
use serde::{Deserialize, Serialize};

/// Every setting and the values it takes, in the guest's `status` order.
pub const SETTINGS: [(&str, &[&str]); 7] = [
    ("reduce-motion", SWITCH),
    ("button-shapes", SWITCH),
    ("reduce-transparency", SWITCH),
    ("voiceover", SWITCH),
    ("grayscale", SWITCH),
    (
        "color-filter",
        &["none", "grayscale", "red-green", "green-red", "blue-yellow"],
    ),
    ("liquid-glass", &["clear", "tinted"]),
];

const SWITCH: &[&str] = &["on", "off"];

/// The simulator's accessibility settings, as the guest's `status` prints
/// them (`"on"`/`"off"` switches, named filters).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct AxSettings {
    pub reduce_motion: String,
    pub button_shapes: String,
    pub reduce_transparency: String,
    pub voiceover: String,
    pub grayscale: String,
    pub color_filter: String,
    pub liquid_glass: String,
}

/// Checks a key and value before anything runs, normalizing spellings
/// (`true`, `1`, `enabled` for `on`; `show-borders` for `button-shapes`);
/// answers the canonical pair or `emulator_invalid_argument` listing what
/// is accepted.
pub fn normalize(key: &str, value: &str) -> Result<(&'static str, &'static str), EmulatorError> {
    let key_l = key.trim().to_ascii_lowercase();
    let key_l = match key_l.as_str() {
        "show-borders" => "button-shapes".to_string(),
        "colour-filter" => "color-filter".to_string(),
        _ => key_l.replace('_', "-"),
    };
    let Some((name, values)) = SETTINGS.iter().find(|(name, _)| *name == key_l) else {
        let keys: Vec<&str> = SETTINGS.iter().map(|(name, _)| *name).collect();
        return Err(EmulatorError::invalid_argument(format!(
            "Unknown accessibility setting {key:?}; use one of {}.",
            keys.join(", ")
        )));
    };
    let mut value_l = value.trim().to_ascii_lowercase();
    if *values == SWITCH {
        value_l = match value_l.as_str() {
            "on" | "1" | "true" | "yes" | "enabled" => "on".into(),
            "off" | "0" | "false" | "no" | "disabled" => "off".into(),
            other => other.into(),
        };
    }
    match values.iter().find(|v| **v == value_l) {
        Some(v) => Ok((name, v)),
        None => Err(EmulatorError::invalid_argument(format!(
            "{name} takes {}, not {value:?}.",
            values.join(", ")
        ))),
    }
}

fn run(simctl: &Simctl, udid: &str, args: &[&str]) -> Result<String, EmulatorError> {
    let program = assets::AX.ensure_installed()?;
    let mut all: Vec<&std::ffi::OsStr> = vec!["spawn".as_ref(), udid.as_ref(), program.as_ref()];
    all.extend(args.iter().map(|a| std::ffi::OsStr::new(*a)));
    let output = simctl.run(&all, SHORT_TIMEOUT)?;
    match output.status {
        Some(0) => Ok(output.stdout_text()),
        Some(2) => Err(EmulatorError::unsupported(format!(
            "This simulator's runtime lacks an accessibility call SOCode uses: {}",
            output.stderr_text().trim()
        ))),
        _ => Err(output.failure("socode-sim-ax")),
    }
}

/// Parses the guest's `status` line.
pub fn parse_status(text: &str) -> Result<AxSettings, EmulatorError> {
    serde_json::from_str(text.trim()).map_err(|err| {
        EmulatorError::new(
            ErrorCode::CommandFailed,
            format!("socode-sim-ax answered something unexpected ({err}): {text}"),
        )
    })
}

/// Every accessibility setting of the booted simulator `udid`.
pub fn ax_settings(simctl: &Simctl, udid: &str) -> Result<AxSettings, EmulatorError> {
    parse_status(&run(simctl, udid, &["status"])?)
}

/// Sets one accessibility setting (see [`SETTINGS`]) and answers the new
/// state of all of them.
pub fn set_ax_setting(
    simctl: &Simctl,
    udid: &str,
    key: &str,
    value: &str,
) -> Result<AxSettings, EmulatorError> {
    let (key, value) = normalize(key, value)?;
    // `set` answers the new state itself.
    parse_status(&run(simctl, udid, &["set", key, value])?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_values_normalize() {
        assert_eq!(
            normalize("Reduce_Motion", "TRUE").unwrap(),
            ("reduce-motion", "on")
        );
        assert_eq!(
            normalize("show-borders", "0").unwrap(),
            ("button-shapes", "off")
        );
        assert_eq!(
            normalize("color-filter", "Red-Green").unwrap(),
            ("color-filter", "red-green")
        );
        assert_eq!(
            normalize("liquid-glass", "tinted").unwrap(),
            ("liquid-glass", "tinted")
        );
        let err = normalize("liquid-glass", "on").unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert_eq!(err.message, "liquid-glass takes clear, tinted, not \"on\".");
        let err = normalize("bold-text", "on").unwrap_err();
        assert!(err.message.contains("reduce-motion, button-shapes"));
    }

    #[test]
    fn the_status_line_parses() {
        let line = "{\"reduce-motion\":\"on\",\"button-shapes\":\"off\",\"reduce-transparency\":\"off\",\"voiceover\":\"off\",\"grayscale\":\"on\",\"color-filter\":\"grayscale\",\"liquid-glass\":\"clear\"}\n";
        let s = parse_status(line).unwrap();
        assert_eq!(s.reduce_motion, "on");
        assert_eq!(s.color_filter, "grayscale");
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["liquid-glass"], "clear");
        assert!(parse_status("nope").is_err());
    }
}
