//! Phone or tablet for Android devices and AVDs (round 2, R2).
//!
//! - A running device whose `ro.build.characteristics` holds `tablet` is a
//!   tablet (real tablets set it; emulators usually say `emulator`).
//! - An AVD, running or not, goes by its `config.ini`: a device or skin
//!   name that names a tablet, else the smallest width in dp
//!   (`min(hw.lcd.width, hw.lcd.height) * 160 / hw.lcd.density`), with
//!   600 dp and up being a tablet (Android's own `sw600dp` line).
//! - Anything else with properties is a phone; without anything to go by,
//!   unknown.

use super::avd::AvdInfo;
use crate::contract::FormFactor;

/// Android's tablet line: `sw600dp`.
pub const TABLET_MIN_DP: u32 = 600;

/// Device definitions of tablets whose names do not say so.
const TABLET_DEVICES: &[&str] = &["pixel_c", "nexus_7", "nexus_7_2013", "nexus_9", "nexus_10"];

fn names_a_tablet(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("tablet") || TABLET_DEVICES.contains(&name.as_str())
}

/// The smallest width in dp, when the config has the size and density.
pub fn smallest_width_dp(info: &AvdInfo) -> Option<u32> {
    let (w, h) = info.lcd?;
    let density = info.density.filter(|d| *d > 0)?;
    Some((w.min(h) as u64 * 160 / density as u64) as u32)
}

/// From an AVD's `config.ini`.
pub fn of_avd(info: &AvdInfo) -> FormFactor {
    let named = [&info.device_name, &info.skin_name]
        .into_iter()
        .flatten()
        .any(|name| names_a_tablet(name));
    if named {
        return FormFactor::Tablet;
    }
    match smallest_width_dp(info) {
        Some(dp) if dp >= TABLET_MIN_DP => FormFactor::Tablet,
        Some(_) => FormFactor::Phone,
        None => FormFactor::Unknown,
    }
}

/// From a connected device's `ro.build.characteristics` (`None` when its
/// properties could not be read) and its AVD's config when it is an
/// emulator.
pub fn of_device(characteristics: Option<&str>, avd: Option<&AvdInfo>) -> FormFactor {
    if characteristics.is_some_and(|c| c.split(',').any(|part| part.trim() == "tablet")) {
        return FormFactor::Tablet;
    }
    match avd.map(of_avd) {
        Some(FormFactor::Unknown) | None => {}
        Some(known) => return known,
    }
    if characteristics.is_some() {
        FormFactor::Phone
    } else {
        FormFactor::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn avd(lcd: Option<(u32, u32)>, density: Option<u32>, device: Option<&str>) -> AvdInfo {
        AvdInfo {
            lcd,
            density,
            device_name: device.map(str::to_string),
            ..AvdInfo::default()
        }
    }

    #[test]
    fn avds_by_smallest_width() {
        // Pixel 4 XL: 1440 px at 560 dpi = 411 dp.
        let pixel = avd(Some((1440, 3040)), Some(560), Some("pixel_4_xl"));
        assert_eq!(smallest_width_dp(&pixel), Some(411));
        assert_eq!(of_avd(&pixel), FormFactor::Phone);
        // Pixel Tablet: 1600 px at 320 dpi = 800 dp, in landscape too.
        let tablet = avd(Some((2560, 1600)), Some(320), Some("medium_tablet_x"));
        assert_eq!(of_avd(&tablet), FormFactor::Tablet);
        assert_eq!(
            of_avd(&avd(Some((2560, 1600)), Some(320), None)),
            FormFactor::Tablet
        );
        // Exactly 600 dp is a tablet; 599 is not.
        assert_eq!(
            of_avd(&avd(Some((1200, 2000)), Some(320), None)),
            FormFactor::Tablet
        );
        assert_eq!(
            of_avd(&avd(Some((1198, 2000)), Some(320), None)),
            FormFactor::Phone
        );
    }

    #[test]
    fn avds_by_name() {
        assert_eq!(
            of_avd(&avd(None, None, Some("pixel_c"))),
            FormFactor::Tablet
        );
        assert_eq!(
            of_avd(&avd(None, None, Some("Nexus_10"))),
            FormFactor::Tablet
        );
        let mut skin = avd(None, None, None);
        skin.skin_name = Some("pixel_tablet".into());
        assert_eq!(of_avd(&skin), FormFactor::Tablet);
        // A phone name alone does not decide; nothing to go by is unknown.
        assert_eq!(
            of_avd(&avd(None, None, Some("pixel_8"))),
            FormFactor::Unknown
        );
        assert_eq!(
            of_avd(&avd(Some((1080, 2400)), None, None)),
            FormFactor::Unknown
        );
        assert_eq!(of_avd(&AvdInfo::default()), FormFactor::Unknown);
    }

    #[test]
    fn running_devices() {
        assert_eq!(of_device(Some("tablet"), None), FormFactor::Tablet);
        assert_eq!(of_device(Some("nosdcard,tablet"), None), FormFactor::Tablet);
        assert_eq!(of_device(Some("default"), None), FormFactor::Phone);
        assert_eq!(of_device(Some(""), None), FormFactor::Phone);
        assert_eq!(of_device(Some("tablets"), None), FormFactor::Phone);
        assert_eq!(of_device(None, None), FormFactor::Unknown);
        // Emulators say "emulator": their AVD decides.
        let tablet = avd(Some((2560, 1600)), Some(320), None);
        assert_eq!(
            of_device(Some("emulator"), Some(&tablet)),
            FormFactor::Tablet
        );
        let phone = avd(Some((1080, 2400)), Some(420), Some("pixel_8"));
        assert_eq!(of_device(Some("emulator"), Some(&phone)), FormFactor::Phone);
        assert_eq!(
            of_device(Some("emulator"), Some(&AvdInfo::default())),
            FormFactor::Phone
        );
        // The property wins over the config.
        assert_eq!(of_device(Some("tablet"), Some(&phone)), FormFactor::Tablet);
    }
}
