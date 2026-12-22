//! The embedded scrcpy-server v5.1 jar and how it is started on a device
//! ("scrcpy deploy (v5.1)" in task.md; H1–H4).
//!
//! scrcpy-server 5.1 is Apache-2.0, Copyright (C) 2018 Genymobile and
//! Copyright (C) 2018-2026 Romain Vimont, bundled unmodified
//! (`docs/native/LICENSE-SCRCPY-APACHE`, NOTICE).

use crate::android::sha256;
use crate::error::{EmulatorError, ErrorCode};
use std::path::{Path, PathBuf};

/// The version argument must equal the jar's version exactly.
pub const VERSION: &str = "5.1";
/// The jar's bytes (734 514).
pub static JAR: &[u8] = include_bytes!("../../../assets/scrcpy/scrcpy-server-v5.1");
/// SHA-256 of the pinned release asset.
pub const JAR_SHA256: &str = "7adb82c9634e015df3b34d7eef44a2a0fde4cd2a5d302a886e438e47f15c1739";
/// The cache file name under `<app data>/scrcpy/`.
pub const JAR_FILE: &str = "scrcpy-server-v5.1.jar";
/// The longest side of the video (Orca's value).
pub const MAX_SIZE: u32 = 1280;
pub const MAX_FPS: u32 = 60;

/// Checks the embedded jar against the pinned hash.
pub fn verify_embedded() -> Result<(), EmulatorError> {
    let actual = sha256::hex_digest(JAR);
    if actual != JAR_SHA256 {
        return Err(EmulatorError::new(
            ErrorCode::HelperFailed,
            format!("The bundled scrcpy-server jar is damaged (SHA-256 {actual})."),
        ));
    }
    Ok(())
}

/// Writes the jar to `<dir>/scrcpy-server-v5.1.jar` when it is missing or
/// its SHA-256 differs (H2); answers the path.
pub fn ensure_cached(dir: &Path) -> Result<PathBuf, EmulatorError> {
    verify_embedded()?;
    let path = dir.join(JAR_FILE);
    if let Ok(bytes) = std::fs::read(&path) {
        if bytes.len() == JAR.len() && sha256::hex_digest(&bytes) == JAR_SHA256 {
            return Ok(path);
        }
    }
    let failed = |err: std::io::Error| {
        EmulatorError::new(
            ErrorCode::HelperFailed,
            format!(
                "Could not write the scrcpy-server jar to {}: {err}.",
                path.display()
            ),
        )
    };
    std::fs::create_dir_all(dir).map_err(failed)?;
    // Write beside it and rename, so a concurrent reader never sees half a jar.
    let temp = dir.join(format!("{JAR_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&temp, JAR).map_err(failed)?;
    std::fs::rename(&temp, &path).map_err(|err| {
        let _ = std::fs::remove_file(&temp);
        failed(err)
    })?;
    Ok(path)
}

/// A 31-bit random session id, used in the socket and jar names.
pub fn new_scid() -> u32 {
    let mut bytes = [0u8; 4];
    #[cfg(target_os = "macos")]
    // SAFETY: fills the 4-byte buffer.
    unsafe {
        libc::arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len());
    }
    #[cfg(not(target_os = "macos"))]
    {
        use std::io::Read;
        let ok = std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut bytes))
            .is_ok();
        if !ok {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos() ^ d.as_secs() as u32)
                .unwrap_or(0x1234_5678);
            bytes = (nanos ^ std::process::id().rotate_left(16)).to_be_bytes();
        }
    }
    u32::from_be_bytes(bytes) & 0x7FFF_FFFF
}

/// `%08x`, as the server parses it.
pub fn scid_hex(scid: u32) -> String {
    format!("{scid:08x}")
}

/// The per-session jar path on the device (H3).
pub fn device_jar_path(scid: u32) -> String {
    format!("/data/local/tmp/socode-scrcpy-{}.jar", scid_hex(scid))
}

/// The abstract socket the server listens on.
pub fn socket_name(scid: u32) -> String {
    format!("scrcpy_{}", scid_hex(scid))
}

/// Where scrcpy captures audio (`audio_source`). Either way the device
/// itself goes quiet while it is captured, so an emulator's own sound on
/// the Mac does not play twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioSource {
    /// [`Playback`](Self::Playback) on Android 13 and newer, else
    /// [`Output`](Self::Output); the backend picks when audio is turned on
    /// (a stream started with `Auto` asks for `output`).
    #[default]
    Auto,
    /// The whole output (`REMOTE_SUBMIX`), Android 11+. Emulators capture
    /// only silence this way (seen on API 33).
    Output,
    /// What apps play, through an audio policy loop-back (apps may opt
    /// out), Android 13+.
    Playback,
}

impl AudioSource {
    /// The source for a device at `api` (`None`: unknown).
    pub fn resolve(self, api: Option<u32>) -> AudioSource {
        match self {
            AudioSource::Auto if api.is_some_and(|api| api >= 33) => AudioSource::Playback,
            AudioSource::Auto => AudioSource::Output,
            other => other,
        }
    }
}

/// What a stream asks the server for (L7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamOptions {
    /// Device audio as raw PCM; off by default, and then the server is not
    /// asked for it at all.
    pub audio: bool,
    pub audio_source: AudioSource,
    /// The display to show and to send input to; 0 is the main display.
    pub display_id: u32,
}

/// The `adb shell` line that starts the server.
pub fn server_command(scid: u32, options: &StreamOptions) -> String {
    let audio = if options.audio {
        match options.audio_source {
            AudioSource::Auto | AudioSource::Output => {
                "audio=true audio_codec=raw audio_source=output"
            }
            AudioSource::Playback => "audio=true audio_codec=raw audio_source=playback",
        }
    } else {
        "audio=false"
    };
    let display = if options.display_id == 0 {
        String::new()
    } else {
        format!(" display_id={}", options.display_id)
    };
    format!(
        "CLASSPATH={jar} app_process / com.genymobile.scrcpy.Server {VERSION} scid={scid} \
         log_level=info tunnel_forward=true {audio} control=true cleanup=true \
         clipboard_autosync=false power_on=true keep_active=true video_codec=h264 \
         max_size={MAX_SIZE} max_fps={MAX_FPS}{display}",
        jar = device_jar_path(scid),
        scid = scid_hex(scid),
    )
}

/// The `adb shell` line that prints the device's displays and exits (the
/// server removes its jar afterwards, `cleanup`).
pub fn list_displays_command(scid: u32) -> String {
    format!(
        "CLASSPATH={jar} app_process / com.genymobile.scrcpy.Server {VERSION} scid={scid} \
         log_level=info list_displays=true",
        jar = device_jar_path(scid),
        scid = scid_hex(scid),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_jar_matches_the_pin() {
        assert_eq!(JAR.len(), 734_514);
        assert_eq!(sha256::hex_digest(JAR), JAR_SHA256);
        verify_embedded().unwrap();
        // A jar is a zip file.
        assert_eq!(&JAR[..4], b"PK\x03\x04");
    }

    #[test]
    fn cache_is_written_and_repaired() {
        let dir = std::env::temp_dir().join(format!("socode-scrcpy-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = ensure_cached(&dir).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), JAR);
        std::fs::write(&path, b"damaged").unwrap();
        ensure_cached(&dir).unwrap();
        assert_eq!(std::fs::read(&path).unwrap().len(), JAR.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_and_command() {
        assert_eq!(scid_hex(0x1abc), "00001abc");
        assert_eq!(
            device_jar_path(1),
            "/data/local/tmp/socode-scrcpy-00000001.jar"
        );
        assert_eq!(socket_name(0x7fff_ffff), "scrcpy_7fffffff");
        for _ in 0..100 {
            assert!(new_scid() <= 0x7FFF_FFFF);
        }
        let command = server_command(0x2a, &StreamOptions::default());
        assert!(command.starts_with(
            "CLASSPATH=/data/local/tmp/socode-scrcpy-0000002a.jar app_process / com.genymobile.scrcpy.Server 5.1 scid=0000002a "
        ));
        for option in [
            "tunnel_forward=true",
            "audio=false",
            "control=true",
            "cleanup=true",
            "clipboard_autosync=false",
            "keep_active=true",
            "video_codec=h264",
            "max_size=1280",
            "max_fps=60",
        ] {
            assert!(command.contains(option), "{option}");
        }
        assert!(!command.contains("  "));
        assert!(!command.contains("display_id"));
        assert!(!command.contains("audio_codec"));
    }

    #[test]
    fn audio_and_display_options() {
        let command = server_command(
            1,
            &StreamOptions {
                audio: true,
                audio_source: AudioSource::Output,
                display_id: 2,
            },
        );
        assert!(command.contains(" audio=true audio_codec=raw audio_source=output "));
        assert!(!command.contains("audio=false"));
        assert!(command.ends_with(" max_fps=60 display_id=2"));
        assert!(!command.contains("  "));
        let command = server_command(
            1,
            &StreamOptions {
                audio: true,
                audio_source: AudioSource::Playback,
                display_id: 0,
            },
        );
        assert!(command.contains(" audio=true audio_codec=raw audio_source=playback "));
        assert!(!command.contains("audio_dup"));
        assert_eq!(AudioSource::Auto.resolve(Some(33)), AudioSource::Playback);
        assert_eq!(AudioSource::Auto.resolve(Some(32)), AudioSource::Output);
        assert_eq!(AudioSource::Auto.resolve(None), AudioSource::Output);
        assert_eq!(AudioSource::Output.resolve(Some(36)), AudioSource::Output);
        let list = list_displays_command(0x2a);
        assert!(list.starts_with(
            "CLASSPATH=/data/local/tmp/socode-scrcpy-0000002a.jar app_process / com.genymobile.scrcpy.Server 5.1 scid=0000002a "
        ));
        assert!(list.ends_with(" list_displays=true"));
        assert!(!list.contains("  "));
    }
}
