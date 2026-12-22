//! Ignored tests on a real simulator. Boot one yourself and pass its UDID:
//!
//! ```text
//! SOCODE_SIM_GUEST_UDID=<udid> cargo nextest run -p socode-emulator \
//!     --run-ignored only ios::guest::device_tests
//! ```
//!
//! `SOCODE_SIM_GUEST_CAMERA_APP=<bundle id>` names an installed app that
//! records what its camera shows (see task.md "R3 findings" for the test
//! app used); without it the camera test only checks that the dylib loads.

use super::ax::{ax_settings, set_ax_setting};
use super::camera::{
    camera_error, camera_inject, camera_set_source, camera_status, camera_stop, CameraSource,
};
use crate::ios::simctl::Simctl;
use std::time::{Duration, Instant};

fn udid() -> String {
    std::env::var("SOCODE_SIM_GUEST_UDID").expect("set SOCODE_SIM_GUEST_UDID to a booted simulator")
}

#[test]
#[ignore = "needs a booted simulator (SOCODE_SIM_GUEST_UDID)"]
fn accessibility_settings_round_trip() {
    let simctl = Simctl::default();
    let udid = udid();
    let before = ax_settings(&simctl, &udid).unwrap();
    let on = set_ax_setting(&simctl, &udid, "reduce-motion", "on").unwrap();
    assert_eq!(on.reduce_motion, "on");
    let filtered = set_ax_setting(&simctl, &udid, "color-filter", "red-green").unwrap();
    assert_eq!(filtered.color_filter, "red-green");
    assert_eq!(filtered.grayscale, "off");
    let gray = set_ax_setting(&simctl, &udid, "grayscale", "on").unwrap();
    assert_eq!(gray.color_filter, "grayscale");
    let glass = set_ax_setting(&simctl, &udid, "liquid-glass", "tinted").unwrap();
    assert_eq!(glass.liquid_glass, "tinted");
    // Put everything back.
    set_ax_setting(&simctl, &udid, "reduce-motion", &before.reduce_motion).unwrap();
    set_ax_setting(&simctl, &udid, "color-filter", &before.color_filter).unwrap();
    let after = set_ax_setting(&simctl, &udid, "liquid-glass", &before.liquid_glass).unwrap();
    assert_eq!(after, before);
}

#[test]
#[ignore = "needs a booted simulator (SOCODE_SIM_GUEST_UDID) and an app"]
fn camera_injection_feeds_an_app() {
    let simctl = Simctl::default();
    let udid = udid();
    let app = std::env::var("SOCODE_SIM_GUEST_CAMERA_APP")
        .unwrap_or_else(|_| "com.apple.mobilesafari".to_string());
    let status = camera_inject(&simctl, &udid, &app, CameraSource::TestPattern).unwrap();
    assert!(status.pid.is_some(), "{status:?}");
    let deadline = Instant::now() + Duration::from_secs(3);
    while camera_status(&udid).unwrap().frames < 30 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(camera_status(&udid).unwrap().frames >= 30);
    // Let the app run on the feed for a while (its own log shows what it
    // received).
    std::thread::sleep(Duration::from_secs(3));
    // The dylib announces itself in the app's log.
    let log = simctl
        .run(
            &[
                "spawn",
                udid.as_str(),
                "log",
                "show",
                "--last",
                "30s",
                "--style",
                "compact",
                "--predicate",
                "eventMessage CONTAINS \"[socode-camera]\"",
            ],
            Duration::from_secs(30),
        )
        .unwrap()
        .stdout_text();
    assert!(log.contains("[socode-camera] loaded into pid"), "{log}");
    assert!(log.contains("attached"), "{log}");
    // A still image: solid green.
    let png = std::env::temp_dir().join(format!("socode-camera-{}.png", std::process::id()));
    image::RgbImage::from_pixel(640, 480, image::Rgb([0, 200, 0]))
        .save(&png)
        .unwrap();
    camera_set_source(&udid, CameraSource::Image(png.clone())).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(camera_error(&udid), None);
    // A movie, when one is given.
    if let Ok(video) = std::env::var("SOCODE_SIM_GUEST_CAMERA_VIDEO") {
        let before = camera_status(&udid).unwrap().frames;
        camera_set_source(&udid, CameraSource::Video(video.into())).unwrap();
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(camera_error(&udid), None);
        assert!(camera_status(&udid).unwrap().frames > before + 30);
    }
    let _ = std::fs::remove_file(&png);
    camera_stop(&simctl, &udid, false).unwrap();
    assert!(camera_status(&udid).is_none());
    let _ = simctl.run(
        &["terminate", udid.as_str(), app.as_str()],
        Duration::from_secs(10),
    );
}

#[test]
#[ignore = "needs a booted simulator (SOCODE_SIM_GUEST_UDID)"]
fn the_duo_service_starts_and_answers() {
    // On a device that is not an iPhone Duo the service still activates and
    // acknowledges; the hinge then does nothing.
    let simctl = Simctl::default();
    let udid = udid();
    super::duo::set_pose(&simctl, &udid, &super::duo::pose("book").unwrap()).unwrap();
    super::duo::set_pose(&simctl, &udid, &super::duo::pose("open").unwrap()).unwrap();
    assert_eq!(super::duo::hinge_angle(&udid), Some(180.0));
    super::duo::stop(&udid);
    assert_eq!(super::duo::hinge_angle(&udid), None);
}
