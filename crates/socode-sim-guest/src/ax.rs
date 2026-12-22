//! The accessibility settings program's protocol (L6).
//!
//! Ported from serve-sim 0.1.47 `Sources/SimAXSettings/sim-ax-settings.m`
//! (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
//! licensed under Apache-2.0. Modified for SOCode: rewritten in Rust, keys
//! renamed (`button-shapes`, with serve-sim's `show-borders` kept as an
//! alias), and `grayscale` readable on its own.
//!
//! Command lines:
//!
//! ```text
//! socode-sim-ax status              -> one JSON object with every key
//! socode-sim-ax get <key>           -> the value on one line
//! socode-sim-ax set <key> <value>   -> then the `status` object
//! ```
//!
//! Exit codes: 0 done, 1 an unknown key or value, 2 a missing symbol in the
//! simulator's libraries, 64 a usage error.

/// Every key, in the order `status` prints them.
pub const KEYS: [Key; 7] = [
    Key::ReduceMotion,
    Key::ButtonShapes,
    Key::ReduceTransparency,
    Key::VoiceOver,
    Key::Grayscale,
    Key::ColorFilter,
    Key::LiquidGlass,
];

/// A simulator-wide accessibility setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    ReduceMotion,
    ButtonShapes,
    ReduceTransparency,
    VoiceOver,
    /// The grayscale colour filter as an on/off switch (the same state as
    /// `color-filter grayscale`).
    Grayscale,
    ColorFilter,
    LiquidGlass,
}

/// libAccessibility getter and setter for a boolean setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoolSymbols {
    pub getter: &'static str,
    pub setter: &'static str,
}

impl Key {
    pub fn name(self) -> &'static str {
        match self {
            Key::ReduceMotion => "reduce-motion",
            Key::ButtonShapes => "button-shapes",
            Key::ReduceTransparency => "reduce-transparency",
            Key::VoiceOver => "voiceover",
            Key::Grayscale => "grayscale",
            Key::ColorFilter => "color-filter",
            Key::LiquidGlass => "liquid-glass",
        }
    }

    pub fn parse(raw: &str) -> Option<Key> {
        let key = raw.trim().to_ascii_lowercase();
        KEYS.into_iter()
            .find(|k| k.name() == key)
            .or(match key.as_str() {
                "show-borders" => Some(Key::ButtonShapes),
                "colour-filter" => Some(Key::ColorFilter),
                _ => None,
            })
    }

    /// The libAccessibility symbols behind an on/off setting
    /// (`Grayscale` goes through the colour filter instead).
    pub fn bool_symbols(self) -> Option<BoolSymbols> {
        let (getter, setter) = match self {
            Key::ReduceMotion => ("_AXSReduceMotionEnabled", "_AXSSetReduceMotionEnabled"),
            Key::ButtonShapes => ("_AXSButtonShapesEnabled", "_AXSSetButtonShapesEnabled"),
            Key::ReduceTransparency => (
                "_AXSEnhanceBackgroundContrastEnabled",
                "_AXSSetEnhanceBackgroundContrastEnabled",
            ),
            Key::VoiceOver => ("_AXSVoiceOverTouchEnabled", "_AXSVoiceOverTouchSetEnabled"),
            _ => return None,
        };
        Some(BoolSymbols { getter, setter })
    }

    /// Whether the key takes `on`/`off`.
    pub fn is_switch(self) -> bool {
        matches!(
            self,
            Key::ReduceMotion
                | Key::ButtonShapes
                | Key::ReduceTransparency
                | Key::VoiceOver
                | Key::Grayscale
        )
    }

    /// The values the key accepts, for messages.
    pub fn accepted(self) -> &'static str {
        match self {
            Key::ColorFilter => "none|grayscale|red-green|green-red|blue-yellow",
            Key::LiquidGlass => "clear|tinted",
            _ => "on|off",
        }
    }
}

/// `on`/`off` and their spellings.
pub fn parse_switch(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" | "enabled" => Some(true),
        "off" | "0" | "false" | "no" | "disabled" => Some(false),
        _ => None,
    }
}

pub fn switch_name(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// MediaAccessibility's "category" for the Color Filters pane (the
/// `__Color__.` key prefix in `com.apple.mediaaccessibility`).
pub const MA_COLOR_CATEGORY: i64 = 1;

/// A colour filter and its `MADisplayFilterType` value (confirmed by
/// serve-sim against libAccessibility on iOS 26.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorFilter {
    None,
    Grayscale,
    /// Protanopia.
    RedGreen,
    /// Deuteranopia.
    GreenRed,
    /// Tritanopia.
    BlueYellow,
}

impl ColorFilter {
    pub const ALL: [ColorFilter; 5] = [
        ColorFilter::None,
        ColorFilter::Grayscale,
        ColorFilter::RedGreen,
        ColorFilter::GreenRed,
        ColorFilter::BlueYellow,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ColorFilter::None => "none",
            ColorFilter::Grayscale => "grayscale",
            ColorFilter::RedGreen => "red-green",
            ColorFilter::GreenRed => "green-red",
            ColorFilter::BlueYellow => "blue-yellow",
        }
    }

    pub fn parse(raw: &str) -> Option<ColorFilter> {
        let name = raw.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|f| f.name() == name)
    }

    /// The `MADisplayFilterType` value (0 for none).
    pub fn ma_type(self) -> i64 {
        match self {
            ColorFilter::None => 0,
            ColorFilter::Grayscale => 1,
            ColorFilter::RedGreen => 2,
            ColorFilter::GreenRed => 4,
            ColorFilter::BlueYellow => 8,
        }
    }

    /// What MediaAccessibility's type and enabled flag mean together.
    pub fn from_ma(ma_type: i64, enabled: bool) -> ColorFilter {
        if !enabled {
            return ColorFilter::None;
        }
        Self::ALL
            .into_iter()
            .find(|f| *f != ColorFilter::None && f.ma_type() == ma_type)
            .unwrap_or(ColorFilter::None)
    }
}

/// UIKit's Liquid Glass legibility preference (iOS 26 and later).
pub const GLASS_DOMAIN: &str = "com.apple.UIKit";
pub const GLASS_KEY: &str = "UIViewGlassLegibilitySetting";
pub const GLASS_NOTIFICATION: &str = "UIViewGlassLegibilityUpdateNotification";

/// A parsed command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Status,
    Get(Key),
    Set(Key, Value),
}

/// A value checked against its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Switch(bool),
    Filter(ColorFilter),
    /// `true` for tinted.
    Glass(bool),
}

impl Value {
    pub fn name(self) -> &'static str {
        match self {
            Value::Switch(on) => switch_name(on),
            Value::Filter(f) => f.name(),
            Value::Glass(true) => "tinted",
            Value::Glass(false) => "clear",
        }
    }
}

/// Checks `value` for `key`.
pub fn parse_value(key: Key, raw: &str) -> Option<Value> {
    match key {
        Key::ColorFilter => ColorFilter::parse(raw).map(Value::Filter),
        Key::LiquidGlass => match raw.trim().to_ascii_lowercase().as_str() {
            "tinted" => Some(Value::Glass(true)),
            "clear" => Some(Value::Glass(false)),
            _ => None,
        },
        _ => parse_switch(raw).map(Value::Switch),
    }
}

/// A command-line error: the message for stderr and the exit code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    pub message: String,
    pub code: i32,
}

pub const USAGE: &str = "Usage: socode-sim-ax status | get <key> | set <key> <value>";

/// Parses the arguments after the program name.
pub fn parse_args<S: AsRef<str>>(args: &[S]) -> Result<Command, Usage> {
    let args: Vec<&str> = args.iter().map(|a| a.as_ref()).collect();
    let unknown = |key: &str| Usage {
        message: format!("socode-sim-ax: unknown key {key}"),
        code: 1,
    };
    match args.as_slice() {
        ["status"] => Ok(Command::Status),
        ["get", key] => Key::parse(key)
            .map(Command::Get)
            .ok_or_else(|| unknown(key)),
        ["set", key, value] => {
            let key = Key::parse(key).ok_or_else(|| unknown(key))?;
            let value = parse_value(key, value).ok_or_else(|| Usage {
                message: format!(
                    "socode-sim-ax: {} wants {}, got {value}",
                    key.name(),
                    key.accepted()
                ),
                code: 1,
            })?;
            Ok(Command::Set(key, value))
        }
        _ => Err(Usage {
            message: USAGE.to_string(),
            code: 64,
        }),
    }
}

/// `status`'s answer: `{"reduce-motion":"off",...}` with every key in
/// [`KEYS`] order.
pub fn status_json(values: &[(Key, &str)]) -> String {
    let body: Vec<String> = values
        .iter()
        .map(|(k, v)| format!("\"{}\":\"{}\"", k.name(), v))
        .collect();
    format!("{{{}}}", body.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_parse_by_name_and_alias() {
        for key in KEYS {
            assert_eq!(Key::parse(key.name()), Some(key));
        }
        assert_eq!(Key::parse("show-borders"), Some(Key::ButtonShapes));
        assert_eq!(Key::parse(" VoiceOver "), Some(Key::VoiceOver));
        assert_eq!(Key::parse("bold-text"), None);
    }

    #[test]
    fn values_are_checked_against_their_key() {
        assert_eq!(
            parse_value(Key::ReduceMotion, "enabled"),
            Some(Value::Switch(true))
        );
        assert_eq!(parse_value(Key::ReduceMotion, "tinted"), None);
        assert_eq!(
            parse_value(Key::ColorFilter, "blue-yellow"),
            Some(Value::Filter(ColorFilter::BlueYellow))
        );
        assert_eq!(parse_value(Key::ColorFilter, "on"), None);
        assert_eq!(
            parse_value(Key::LiquidGlass, "tinted"),
            Some(Value::Glass(true))
        );
        assert_eq!(parse_value(Key::LiquidGlass, "off"), None);
    }

    #[test]
    fn command_lines() {
        assert_eq!(parse_args(&["status"]), Ok(Command::Status));
        assert_eq!(
            parse_args(&["get", "grayscale"]),
            Ok(Command::Get(Key::Grayscale))
        );
        assert_eq!(
            parse_args(&["set", "voiceover", "off"]),
            Ok(Command::Set(Key::VoiceOver, Value::Switch(false)))
        );
        assert_eq!(parse_args(&["get", "nope"]).unwrap_err().code, 1);
        assert_eq!(
            parse_args(&["set", "voiceover", "maybe"])
                .unwrap_err()
                .message,
            "socode-sim-ax: voiceover wants on|off, got maybe"
        );
        assert_eq!(parse_args::<&str>(&[]).unwrap_err().code, 64);
        assert_eq!(parse_args(&["set", "voiceover"]).unwrap_err().code, 64);
    }

    #[test]
    fn color_filters_round_trip_through_media_accessibility() {
        for f in ColorFilter::ALL {
            assert_eq!(ColorFilter::from_ma(f.ma_type(), f != ColorFilter::None), f);
        }
        assert_eq!(ColorFilter::from_ma(8, false), ColorFilter::None);
        assert_eq!(ColorFilter::from_ma(16, true), ColorFilter::None);
    }

    #[test]
    fn status_lists_every_key_in_order() {
        let values: Vec<(Key, &str)> = KEYS.iter().map(|k| (*k, "off")).collect();
        let json = status_json(&values);
        assert!(json.starts_with("{\"reduce-motion\":\"off\",\"button-shapes\""));
        assert!(json.ends_with("\"liquid-glass\":\"off\"}"));
    }

    #[test]
    fn every_switch_but_grayscale_has_symbols() {
        for key in KEYS {
            assert_eq!(
                key.bool_symbols().is_some(),
                key.is_switch() && key != Key::Grayscale,
                "{key:?}"
            );
        }
    }
}
