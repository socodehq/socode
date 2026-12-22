//! The Mach rendezvous that carries IOSurfaces and frame signals from the
//! helper to the app (decision 5 in task.md, "Decision 5 settled").
//!
//! - The app checks in a unique bootstrap name ([`Rendezvous::check_in`])
//!   and starts the helper with that name; the helper inherits the
//!   bootstrap port and looks the name up ([`HelperLink::look_up`]).
//! - The helper sends [`SurfaceMsg`] with the framebuffer IOSurface as a
//!   port right whenever the surface itself changes, and a 32-byte
//!   [`FrameReadyMsg`] for every frame, never blocking: a full queue drops
//!   the tick, which coalesces frames.
//! - The app's receive thread ([`Receiver`]) accepts messages only from the
//!   helper's pid (audit trailer), turns a surface into a `CVPixelBuffer`
//!   for [`FrameSource::publish`](crate::contract::FrameSource::publish),
//!   bumps the source on each tick, and marks it disconnected when the
//!   helper's port dies (dead-name notification), keeping the last frame.

#[cfg(target_os = "macos")]
mod messages;
#[cfg(target_os = "macos")]
mod receiver;
#[cfg(target_os = "macos")]
mod sender;
#[cfg(target_os = "macos")]
mod sys;

#[cfg(target_os = "macos")]
pub use messages::{FrameReadyMsg, SurfaceMsg, MSG_FRAME_READY, MSG_STOP, MSG_SURFACE};
#[cfg(target_os = "macos")]
pub use receiver::{Receiver, ReceiverStats, Rendezvous};
#[cfg(target_os = "macos")]
pub use sender::{HelperLink, SendError, Sent};

/// The bootstrap name for the `n`th helper of the app with pid `pid`.
/// Development builds use their own prefix so a development and a release
/// app can run at once.
pub fn rendezvous_name(pid: u32, n: u64) -> String {
    let prefix = if cfg!(debug_assertions) {
        "dev.socode.desktop.development.simulator"
    } else {
        "dev.socode.desktop.simulator"
    };
    format!("{prefix}.{pid}.{n}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_per_app_and_helper() {
        let a = rendezvous_name(42, 1);
        let b = rendezvous_name(42, 2);
        assert_ne!(a, b);
        assert!(a.starts_with("dev.socode.desktop."));
        assert!(a.ends_with(".simulator.42.1"));
        // bootstrap names are limited to 128 bytes.
        assert!(rendezvous_name(u32::MAX, u64::MAX).len() < 128);
    }

    #[cfg(target_os = "macos")]
    mod mac {
        use super::super::*;
        use crate::contract::FrameSource;
        use crate::hub_api::fake::nv12_test_pattern;
        use objc2_core_video::CVPixelBufferGetIOSurface;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::Duration;

        fn unique_name() -> String {
            static N: AtomicU64 = AtomicU64::new(0);
            format!(
                "{}.test.{}",
                rendezvous_name(std::process::id(), 0),
                N.fetch_add(1, Ordering::SeqCst)
            )
        }

        const CHILD_ENV: &str = "SOCODE_TEST_MACH_RENDEZVOUS";

        /// The "helper" of the test below, in its own process: a send right
        /// and the receive right of one task share a name, so a dead name
        /// needs a second process.
        #[test]
        #[ignore = "started by surfaces_ticks_and_death_reach_the_frame_source"]
        fn mach_child_helper() {
            let Ok(name) = std::env::var(CHILD_ENV) else {
                return;
            };
            let link = HelperLink::look_up(&name).unwrap();
            let buffer = nv12_test_pattern(16, 16, 0).unwrap();
            let surface = CVPixelBufferGetIOSurface(Some(buffer.as_cv())).unwrap();
            assert_eq!(link.send_surface(&surface, 1).unwrap(), Sent::Sent);
            std::thread::sleep(Duration::from_millis(50));
            link.send_frame_ready(2).unwrap();
            // A stale tick is ignored by the app.
            link.send_frame_ready(2).unwrap();
            link.send_frame_ready(3).unwrap();
            std::thread::sleep(Duration::from_secs(30));
        }

        #[test]
        fn surfaces_ticks_and_death_reach_the_frame_source() {
            let name = unique_name();
            let rendezvous = Rendezvous::check_in(&name).unwrap();
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "mach::tests::mac::mach_child_helper",
                    "--ignored",
                    "--nocapture",
                ])
                .env(CHILD_ENV, &name)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let frames = FrameSource::new();
            let receiver = rendezvous.start(child.id() as i32, frames.clone());

            let seen = frames.wait_newer(0, Duration::from_secs(10));
            assert!(seen >= 1, "no surface from the child");
            let frame = frames.latest().unwrap();
            assert_eq!((frame.buffer.width(), frame.buffer.height()), (16, 16));
            assert_eq!(
                frame.buffer.pixel_format(),
                crate::contract::PIXEL_FORMAT_NV12_FULL
            );
            assert_eq!(frame.buffer_generation, 1);
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while receiver.stats().ticks < 2 && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                receiver.stats().ticks,
                2,
                "ticks 2 and 3; the repeated 2 is ignored"
            );
            assert_eq!(frames.generation(), 3);
            assert_eq!(frames.latest().unwrap().buffer_generation, 1);

            // The helper dies: disconnected, last frame kept.
            child.kill().unwrap();
            let _ = child.wait();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !frames.is_disconnected() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(frames.is_disconnected());
            assert!(frames.latest().is_some());
            let stats = receiver.stats();
            assert_eq!(stats.surfaces, 1);
            assert_eq!(stats.dead, 1);
            assert_eq!(stats.rejected, 0);
            drop(receiver);
            // The name goes with the receive right; launchd learns that
            // the port died asynchronously, so a loaded machine may still
            // answer for a moment.
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while HelperLink::look_up(&name).is_ok() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(HelperLink::look_up(&name).is_err());
        }

        #[test]
        fn messages_from_another_pid_are_rejected() {
            let name = unique_name();
            let rendezvous = Rendezvous::check_in(&name).unwrap();
            let frames = FrameSource::new();
            let receiver = rendezvous.start(1, frames.clone());
            let link = HelperLink::look_up(&name).unwrap();
            let buffer = nv12_test_pattern(16, 16, 0).unwrap();
            let surface = CVPixelBufferGetIOSurface(Some(buffer.as_cv())).unwrap();
            link.send_surface(&surface, 1).unwrap();
            link.send_frame_ready(2).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while receiver.stats().rejected < 2 && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(receiver.stats().rejected, 2);
            assert!(frames.latest().is_none());
            assert_eq!(frames.generation(), 0);
        }

        #[test]
        fn frame_ticks_never_block_and_coalesce() {
            let name = unique_name();
            // Checked in but nobody receives: the queue fills up.
            let _rendezvous = Rendezvous::check_in(&name).unwrap();
            let link = HelperLink::look_up(&name).unwrap();
            let started = std::time::Instant::now();
            let results: Vec<Sent> = (1..=20)
                .map(|g| link.send_frame_ready(g).unwrap())
                .collect();
            assert!(started.elapsed() < Duration::from_secs(1));
            // The queue holds a few (MACH_PORT_QLIMIT_DEFAULT and the
            // sender's own slot); the rest are dropped, never waited for.
            let sent = results.iter().filter(|r| **r == Sent::Sent).count();
            assert!((1..=6).contains(&sent), "{sent} sent");
            assert_eq!(results.last(), Some(&Sent::Dropped));
        }

        #[test]
        fn sending_after_the_app_is_gone_fails() {
            let name = unique_name();
            let rendezvous = Rendezvous::check_in(&name).unwrap();
            let link = HelperLink::look_up(&name).unwrap();
            drop(rendezvous);
            assert_eq!(link.send_frame_ready(1), Err(SendError::AppGone));
        }
    }
}
