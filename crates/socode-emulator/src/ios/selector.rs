//! Which framebuffer is the device's main screen, and the device type's
//! native display sizes.
//!
//! Ported from serve-sim 0.1.47
//! `Sources/SimNativeSupport/FramebufferSurfaceSelector.swift`,
//! `DeviceDisplaySizes.swift` and their tests in
//! `Tests/SimNativeSupportTests/` (Apache-2.0,
//! github.com/EvanBacon/serve-sim); modified for SOCode: plain Rust over
//! JSON values instead of Foundation property lists.

use serde_json::Value;

/// A framebuffer surface's size in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SurfaceSize {
    pub width: u32,
    pub height: u32,
}

impl SurfaceSize {
    pub const fn new(width: u32, height: u32) -> Self {
        SurfaceSize { width, height }
    }

    pub fn is_live(self) -> bool {
        self.width > 0 && self.height > 0
    }

    /// The same size in either orientation.
    fn matches(self, other: SurfaceSize) -> bool {
        (self.width == other.width && self.height == other.height)
            || (self.width == other.height && self.height == other.width)
    }

    fn area(self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub index: usize,
    pub matched_expected_size: bool,
}

/// Picks the main display among the framebuffer surfaces: a live surface of
/// the preferred size (either orientation) wins; else the smallest live one
/// matching an expected native size (a foldable's cover panel at rest);
/// else the largest live one. Xcode 27's Device Hub can publish an extra
/// 7680x4320 presentation surface, which this skips.
pub fn select(
    candidates: &[SurfaceSize],
    expected: &[SurfaceSize],
    preferred: Option<SurfaceSize>,
) -> Option<Selection> {
    let live: Vec<usize> = (0..candidates.len())
        .filter(|&i| candidates[i].is_live())
        .collect();
    if live.is_empty() {
        return None;
    }
    if let Some(preferred) = preferred.filter(|p| p.is_live()) {
        if let Some(&index) = live.iter().find(|&&i| candidates[i].matches(preferred)) {
            return Some(Selection {
                index,
                matched_expected_size: true,
            });
        }
    }
    let best_expected = live
        .iter()
        .copied()
        .filter(|&i| {
            expected
                .iter()
                .any(|e| e.is_live() && candidates[i].matches(*e))
        })
        .min_by_key(|&i| candidates[i].area());
    if let Some(index) = best_expected {
        return Some(Selection {
            index,
            matched_expected_size: true,
        });
    }
    // The first of equally large ones, as Swift's `max(by:)` answers.
    let mut largest = live[0];
    for &i in &live[1..] {
        if candidates[i].area() > candidates[largest].area() {
            largest = i;
        }
    }
    Some(Selection {
        index: largest,
        matched_expected_size: false,
    })
}

fn int_value(value: Option<&Value>) -> u32 {
    match value {
        Some(Value::Number(n)) => n
            .as_u64()
            .map(|v| v.min(u32::MAX as u64) as u32)
            .or_else(|| n.as_f64().filter(|f| *f > 0.0).map(|f| f.round() as u32))
            .unwrap_or(0),
        _ => 0,
    }
}

fn bool_value(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(n)) => n.as_i64().is_some_and(|v| v != 0),
        _ => false,
    }
}

/// Native sizes of every integrated display with a digitizer and a chrome
/// in a device type's `capabilities.plist` (foldables list two;
/// presentation surfaces have no chrome and are skipped).
pub fn native_sizes(capabilities_plist: &Value) -> Vec<SurfaceSize> {
    let capabilities = capabilities_plist
        .get("capabilities")
        .filter(|v| v.is_object())
        .unwrap_or(capabilities_plist);
    let Some(displays) = capabilities.get("displays").and_then(Value::as_array) else {
        return Vec::new();
    };
    displays
        .iter()
        .filter(|d| d.get("displayType").and_then(Value::as_str) == Some("integrated"))
        .filter(|d| bool_value(d.get("hasDigitizer")))
        .filter(|d| {
            d.get("chromeIdentifier")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        })
        .map(|d| SurfaceSize::new(int_value(d.get("width")), int_value(d.get("height"))))
        .filter(|s| s.is_live())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const fn s(width: u32, height: u32) -> SurfaceSize {
        SurfaceSize::new(width, height)
    }

    fn pick(
        candidates: &[SurfaceSize],
        expected: &[SurfaceSize],
        preferred: Option<SurfaceSize>,
    ) -> Option<(usize, bool)> {
        select(candidates, expected, preferred).map(|s| (s.index, s.matched_expected_size))
    }

    #[test]
    fn expected_device_surface_beats_larger_presentation_surface() {
        assert_eq!(
            pick(
                &[s(7680, 4320), s(0, 0), s(1206, 2622)],
                &[s(1206, 2622)],
                None
            ),
            Some((2, true))
        );
    }

    #[test]
    fn expected_size_matches_rotated_surface() {
        assert_eq!(
            pick(&[s(2622, 1206)], &[s(1206, 2622)], None),
            Some((0, true))
        );
    }

    #[test]
    fn zero_sized_surfaces_are_ignored() {
        assert_eq!(pick(&[s(0, 0), s(1206, 0)], &[s(1206, 2622)], None), None);
    }

    #[test]
    fn missing_metadata_preserves_largest_surface_fallback() {
        assert_eq!(
            pick(&[s(320, 240), s(1179, 2556)], &[], None),
            Some((1, false))
        );
    }

    #[test]
    fn no_exact_match_preserves_largest_surface_fallback() {
        assert_eq!(
            pick(&[s(1000, 2000), s(1100, 2200)], &[s(1206, 2622)], None),
            Some((1, false))
        );
    }

    #[test]
    fn multiple_expected_sizes_prefer_the_cover() {
        assert_eq!(
            pick(
                &[s(7680, 4320), s(1398, 2034), s(2007, 2853)],
                &[s(1398, 2034), s(2007, 2853)],
                None
            ),
            Some((1, true))
        );
    }

    #[test]
    fn preferred_size_beats_larger_expected_match() {
        assert_eq!(
            pick(
                &[s(1398, 2034), s(2007, 2853)],
                &[s(1398, 2034), s(2007, 2853)],
                Some(s(1398, 2034))
            ),
            Some((0, true))
        );
    }

    #[test]
    fn preferred_size_falls_back_when_that_surface_is_not_live() {
        assert_eq!(
            pick(
                &[s(0, 0), s(2007, 2853)],
                &[s(1398, 2034), s(2007, 2853)],
                Some(s(1398, 2034))
            ),
            Some((1, true))
        );
    }

    #[test]
    fn reads_native_sizes_from_capabilities() {
        let plist = json!({
            "capabilities": {
                "displays": [
                    {"displayType": "integrated", "hasDigitizer": true, "chromeIdentifier": "phone11", "width": 1398, "height": 2034},
                    {"displayType": "integrated", "hasDigitizer": 1, "chromeIdentifier": "phone11-inner", "width": 2007.0, "height": 2853},
                    {"displayType": "integrated", "hasDigitizer": true, "chromeIdentifier": "", "width": 7680, "height": 4320},
                    {"displayType": "external", "hasDigitizer": true, "chromeIdentifier": "tv", "width": 1920, "height": 1080},
                    {"displayType": "integrated", "hasDigitizer": false, "chromeIdentifier": "x", "width": 10, "height": 10}
                ]
            }
        });
        assert_eq!(native_sizes(&plist), vec![s(1398, 2034), s(2007, 2853)]);
        let flat = json!({"displays": [{"displayType": "integrated", "hasDigitizer": true, "chromeIdentifier": "p", "width": 1206, "height": 2622}]});
        assert_eq!(native_sizes(&flat), vec![s(1206, 2622)]);
        assert!(native_sizes(&json!({})).is_empty());
    }
}
