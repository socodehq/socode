//! Apps, permissions, URLs and screenshots through `adb` (D9–D11, D13,
//! D19, D26): building the shell lines and reading what they print. Many of
//! these commands exit 0 on failure, so the text decides.

use super::command::{quote, Output};
use crate::error::{EmulatorError, ErrorCode};

/// A package name as Android accepts it (letters, digits, `_`, `.`).
pub fn valid_package(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
        && !name.starts_with('.')
}

/// The component `am start -n` takes: `pkg/.Act`, `pkg/com.x.Act`, or an
/// activity that already names its package.
pub fn component(package: &str, activity: &str) -> String {
    if activity.contains('/') {
        activity.to_string()
    } else {
        format!("{package}/{activity}")
    }
}

/// D19: `am start` and `pm` report failure in their text even at exit 0.
pub fn am_start_result(out: &Output, what: &str) -> Result<(), EmulatorError> {
    let text = out.text();
    let error = text
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("Error") || line.contains("Exception"));
    if !out.success() || error.is_some() {
        return Err(out.failure(what));
    }
    if text.contains("Status: ok") || !text.contains("Status:") {
        Ok(())
    } else {
        Err(out.failure(what))
    }
}

/// `adb install`: success is exit 0 and a `Success` line.
pub fn install_result(out: &Output) -> Result<(), EmulatorError> {
    let ok = out.success()
        && out.text().lines().any(|line| line.trim() == "Success")
        && !out.text().contains("Failure [");
    if ok {
        Ok(())
    } else {
        Err(out.failure("adb install"))
    }
}

/// The last line of `cmd package resolve-activity --brief`, when it names a
/// component.
pub fn resolved_activity(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .filter(|line| line.contains('/') && !line.contains(' '))
        .map(str::to_string)
}

/// The runtime permissions `dumpsys package <pkg>` lists as granted (for a
/// per-package reset, D11).
pub fn granted_runtime_permissions(dumpsys: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_section = false;
    let mut section_indent = 0;
    for line in dumpsys.lines() {
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim();
        if trimmed == "runtime permissions:" {
            in_section = true;
            section_indent = indent;
            continue;
        }
        if !in_section {
            continue;
        }
        if trimmed.is_empty() || indent <= section_indent {
            in_section = false;
            continue;
        }
        if let Some((name, rest)) = trimmed.split_once(':') {
            if rest.contains("granted=true") && !out.iter().any(|p| p == name) {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// `pm grant|revoke <pkg> <perm>`.
pub fn permission_line(grant: bool, package: &str, permission: &str) -> String {
    format!(
        "pm {} {} {}",
        if grant { "grant" } else { "revoke" },
        quote(package),
        quote(permission)
    )
}

/// `pm` prints exceptions on failure; API < 24 exits 0 anyway.
pub fn pm_result(out: &Output, what: &str) -> Result<(), EmulatorError> {
    let text = out.text();
    if !out.success() || text.contains("Exception") || text.trim_start().starts_with("Error") {
        return Err(out.failure(what));
    }
    Ok(())
}

/// The width and height in a PNG's IHDR.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(png[20..24].try_into().ok()?);
    Some((width, height))
}

/// An absolute `.apk` that exists.
pub fn check_apk(path: &std::path::Path) -> Result<(), EmulatorError> {
    if !path.is_absolute() {
        return Err(EmulatorError::invalid_argument(format!(
            "{} is not an absolute path.",
            path.display()
        )));
    }
    let apk = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("apk"));
    if !apk {
        return Err(EmulatorError::invalid_argument(format!(
            "{} is not an .apk file; Android installs .apk files.",
            path.display()
        )));
    }
    if !path.is_file() {
        return Err(EmulatorError::new(
            ErrorCode::InvalidArgument,
            format!("{} does not exist.", path.display()),
        ));
    }
    Ok(())
}

/// D22: the package of the resumed activity in `dumpsys activity
/// activities` (`topResumedActivity=ActivityRecord{… u0 pkg/.Act t12}` on
/// API 29+, `mResumedActivity:` or `ResumedActivity:` before).
pub fn resumed_package(dumpsys: &str) -> Option<String> {
    let mut lines: Vec<&str> = dumpsys
        .lines()
        .map(str::trim)
        .filter(|line| line.contains("ResumedActivity"))
        .collect();
    // The top one first: with several displays each has a resumed activity.
    lines.sort_by_key(|line| !line.starts_with("topResumedActivity"));
    lines.into_iter().find_map(|line| {
        line.split(|c: char| c.is_whitespace() || c == '{' || c == '}')
            .find_map(|word| word.split_once('/').map(|(package, _)| package))
            .filter(|package| valid_package(package))
            .map(str::to_string)
    })
}

/// The first pid `pidof` printed.
pub fn first_pid(text: &str) -> Option<u32> {
    text.split_whitespace().next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resumed_activity_names_the_frontmost_package() {
        let api33 = "  topResumedActivity=ActivityRecord{1c1b4e1 u0 com.android.settings/.Settings t12}\n    ResumedActivity: ActivityRecord{1c1b4e1 u0 com.android.settings/.Settings t12}\n";
        assert_eq!(
            resumed_package(api33).as_deref(),
            Some("com.android.settings")
        );
        let old = "    mResumedActivity: ActivityRecord{9f2 u0 com.google.android.apps.nexuslauncher/.NexusLauncherActivity t2}";
        assert_eq!(
            resumed_package(old).as_deref(),
            Some("com.google.android.apps.nexuslauncher")
        );
        let two = "ResumedActivity: ActivityRecord{1 u0 com.a/.A t1}\ntopResumedActivity=ActivityRecord{2 u0 com.b/.B t2}";
        assert_eq!(resumed_package(two).as_deref(), Some("com.b"));
        assert_eq!(resumed_package("nothing here"), None);
        assert_eq!(first_pid("4321 99\n"), Some(4321));
        assert_eq!(first_pid(""), None);
    }

    fn out(status: i32, stdout: &str) -> Output {
        Output {
            status: Some(status),
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
            truncated: false,
        }
    }

    #[test]
    fn packages_and_components() {
        assert!(valid_package("com.android.settings"));
        assert!(!valid_package("com.x; reboot"));
        assert!(!valid_package(".x"));
        assert_eq!(component("com.x", ".Main"), "com.x/.Main");
        assert_eq!(component("com.x", "com.x.Main"), "com.x/com.x.Main");
        assert_eq!(component("com.x", "com.y/.Main"), "com.y/.Main");
    }

    #[test]
    fn am_start_and_install_outputs() {
        assert!(am_start_result(
            &out(
                0,
                "Starting: Intent { cmp=com.x/.Main }\nStatus: ok\nLaunchState: COLD\n"
            ),
            "am start"
        )
        .is_ok());
        assert!(am_start_result(
            &out(
                0,
                "Starting: Intent { }\nError: Activity class {com.x/.Nope} does not exist.\n"
            ),
            "am start"
        )
        .is_err());
        assert!(am_start_result(&out(0, "Status: timeout\n"), "am start").is_err());
        assert!(am_start_result(&out(1, ""), "am start").is_err());
        assert!(install_result(&out(0, "Performing Streamed Install\nSuccess\n")).is_ok());
        assert!(install_result(&out(0, "Failure [INSTALL_FAILED_INVALID_APK]\n")).is_err());
        assert!(install_result(&out(1, "Success\n")).is_err());
        assert_eq!(
            resolved_activity("priority=0 preferredOrder=0\ncom.android.settings/.Settings\n")
                .as_deref(),
            Some("com.android.settings/.Settings")
        );
        assert_eq!(resolved_activity("No activity found\n"), None);
    }

    #[test]
    fn dumpsys_runtime_permissions() {
        let text = "\
Packages:
  Package [com.x] (abc):
    install permissions:
      android.permission.INTERNET: granted=true
    User 0: ceDataInode=1 installed=true
      runtime permissions:
        android.permission.CAMERA: granted=true, flags=[ USER_SET ]
        android.permission.RECORD_AUDIO: granted=false, flags=[ USER_SET ]
        android.permission.ACCESS_FINE_LOCATION: granted=true, flags=[ ]
      disabledComponents:
";
        assert_eq!(
            granted_runtime_permissions(text),
            vec![
                "android.permission.CAMERA",
                "android.permission.ACCESS_FINE_LOCATION"
            ]
        );
        assert_eq!(
            permission_line(true, "com.x", "android.permission.CAMERA"),
            "pm grant com.x android.permission.CAMERA"
        );
        assert!(pm_result(&out(0, ""), "pm grant").is_ok());
        assert!(pm_result(
            &out(
                0,
                "Exception occurred while executing 'grant':\njava.lang.SecurityException"
            ),
            "pm grant"
        )
        .is_err());
        assert!(pm_result(&out(255, ""), "pm grant").is_err());
    }

    #[test]
    fn png_and_apk_checks() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&1080u32.to_be_bytes());
        png.extend_from_slice(&2400u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((1080, 2400)));
        assert_eq!(png_size(b"nope"), None);
        assert_eq!(
            check_apk(std::path::Path::new("app.apk")).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert!(check_apk(std::path::Path::new("/tmp/x.app")).is_err());
        assert!(check_apk(std::path::Path::new("/nonexistent/x.apk")).is_err());
    }
}
