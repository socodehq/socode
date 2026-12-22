//! Android's side of running commands: the adb and emulator time limit and
//! quoting arguments for the device's `sh`. Running itself is the shared
//! [`crate::command`].

pub use crate::command::*;
use std::time::Duration;

/// The default limit of an adb or emulator command (Android timeouts).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// Quotes `arg` for a POSIX shell (`adb shell` joins its arguments into one
/// command line for the device's `sh`). Plain words stay as they are.
pub fn quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'_' | b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-'
                )
        });
    if plain {
        return arg.to_string();
    }
    format!("'{}'", arg.replace('\'', r"'\''"))
}

/// Quotes every argument and joins them with spaces.
pub fn shell_line<S: AsRef<str>>(args: &[S]) -> String {
    args.iter()
        .map(|arg| quote(arg.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn quoting_keeps_any_text_one_literal_argument() {
        assert_eq!(quote("com.example.app"), "com.example.app");
        assert_eq!(
            quote("android.permission.CAMERA"),
            "android.permission.CAMERA"
        );
        assert_eq!(quote(""), "''");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        for nasty in [
            "$HOME",
            "$(reboot)",
            "`id`",
            "a;b",
            "*",
            r"back\slash",
            "x\ny",
            "a&b|c",
        ] {
            let quoted = quote(nasty);
            assert!(
                quoted.starts_with('\'') && quoted.ends_with('\''),
                "{nasty}"
            );
        }
        assert_eq!(
            shell_line(&["am", "start", "-d", "https://x.test/?a=1&b=2"]),
            "am start -d 'https://x.test/?a=1&b=2'"
        );
    }

    #[cfg(unix)]
    #[test]
    fn quoted_arguments_survive_a_real_shell() {
        for nasty in [
            "$HOME",
            "$(echo hi)",
            "`id`",
            "a;b",
            "*",
            r"back\slash",
            "it's",
            "",
            " ",
        ] {
            let line = format!("printf %s {}", quote(nasty));
            let out = run(Path::new("/bin/sh"), &["-c", &line], DEFAULT_TIMEOUT, 1024).unwrap();
            assert_eq!(out.stdout_text(), nasty);
        }
    }
}
