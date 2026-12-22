//! The adb runner and what its listings mean: `adb devices -l`,
//! `adb track-devices -l`, `getprop` and `emu avd name` (A1, A2, A15, A22).

use super::command::{self, Output, DEFAULT_OUTPUT_CAP};
use crate::contract::DeviceState;
use crate::error::{EmulatorError, ErrorCode};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `getprop` is quick or broken (Android timeouts).
pub const GETPROP_TIMEOUT: Duration = Duration::from_secs(5);

/// The connection states adb prints.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AdbState {
    Device,
    Offline,
    Unauthorized,
    Authorizing,
    Connecting,
    NoPermissions,
    Recovery,
    Rescue,
    Bootloader,
    Sideload,
    Host,
    Detached,
    Unknown,
}

impl AdbState {
    /// Every state as adb prints it; `no permissions` is two words.
    const WORDS: [(&'static str, AdbState); 13] = [
        ("device", AdbState::Device),
        ("offline", AdbState::Offline),
        ("unauthorized", AdbState::Unauthorized),
        ("authorizing", AdbState::Authorizing),
        ("connecting", AdbState::Connecting),
        ("no permissions", AdbState::NoPermissions),
        ("recovery", AdbState::Recovery),
        ("rescue", AdbState::Rescue),
        ("bootloader", AdbState::Bootloader),
        ("sideload", AdbState::Sideload),
        ("host", AdbState::Host),
        ("detached", AdbState::Detached),
        ("unknown", AdbState::Unknown),
    ];

    pub fn as_str(&self) -> &'static str {
        Self::WORDS
            .iter()
            .find(|(_, state)| state == self)
            .map(|(word, _)| *word)
            .unwrap_or("unknown")
    }

    /// What the device list shows (A1).
    pub fn device_state(&self) -> DeviceState {
        match self {
            AdbState::Device => DeviceState::Booted,
            AdbState::Offline | AdbState::Connecting => DeviceState::Booting,
            _ => DeviceState::Unavailable,
        }
    }

    /// Why the device cannot be used, with what to do (A30).
    pub fn unavailable_reason(&self) -> Option<String> {
        Some(match self {
            AdbState::Device | AdbState::Offline | AdbState::Connecting => return None,
            AdbState::Unauthorized => {
                "Allow USB debugging on the device: accept the prompt on its screen.".to_string()
            }
            AdbState::Authorizing => {
                "Waiting for USB debugging authorization: accept the prompt on the device."
                    .to_string()
            }
            AdbState::NoPermissions => {
                "adb has no permission to use this device: accept the USB debugging prompt on the device, then reconnect it."
                    .to_string()
            }
            other => format!("The device is in {} mode.", other.as_str()),
        })
    }
}

/// One row of `adb devices -l`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdbDevice {
    pub serial: String,
    pub state: AdbState,
    /// `product`, `model`, `device`, `transport_id`, `usb`.
    pub props: BTreeMap<String, String>,
}

impl AdbDevice {
    pub fn is_emulator(&self) -> bool {
        self.serial.starts_with("emulator-")
    }

    pub fn model(&self) -> Option<&str> {
        self.props.get("model").map(String::as_str)
    }
}

/// Finds the state word after the serial. Serials may contain spaces, so the
/// state is the first known word that follows a run of whitespace.
fn split_state(line: &str) -> Option<(&str, AdbState, &str)> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            let run_start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if run_start == 0 {
                continue;
            }
            let rest = &line[i..];
            for (word, state) in AdbState::WORDS {
                if let Some(after) = rest.strip_prefix(word) {
                    if after.is_empty() || after.starts_with(|c: char| c.is_ascii_whitespace()) {
                        return Some((&line[..run_start], state, after));
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Parses `adb devices -l` (and each `track-devices -l` payload). Skips the
/// header, adb's `* daemon …` banner lines and blank lines; trims `\r`.
pub fn parse_devices(text: &str) -> Vec<AdbDevice> {
    let mut devices = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r').trim_end();
        if line.trim().is_empty()
            || line.starts_with('*')
            || line.starts_with("List of devices")
            || line.starts_with("adb ")
        {
            continue;
        }
        let Some((serial, state, rest)) = split_state(line) else {
            continue;
        };
        let serial = serial.trim();
        if serial.is_empty() {
            continue;
        }
        let mut props = BTreeMap::new();
        // After `no permissions` adb prints guidance, not properties.
        if state != AdbState::NoPermissions {
            for token in rest.split_ascii_whitespace() {
                if let Some((key, value)) = token.split_once(':') {
                    if !key.is_empty() {
                        props.insert(key.to_string(), value.to_string());
                    }
                }
            }
        }
        devices.push(AdbDevice {
            serial: serial.to_string(),
            state,
            props,
        });
    }
    devices
}

/// `adb track-devices -l` writes a 4-hex-digit length, then a full device
/// list of that length, again on every change.
#[derive(Debug, Default)]
pub struct TrackDevicesParser {
    buf: Vec<u8>,
}

impl TrackDevicesParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds bytes; answers every complete list. A length that is not hex
    /// means the stream is out of step.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Vec<AdbDevice>>, String> {
        self.buf.extend_from_slice(bytes);
        let mut lists = Vec::new();
        loop {
            if self.buf.len() < 4 {
                return Ok(lists);
            }
            let head = std::str::from_utf8(&self.buf[..4])
                .ok()
                .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or_else(|| {
                    format!(
                        "adb track-devices sent {:?} where a length belongs",
                        String::from_utf8_lossy(&self.buf[..4])
                    )
                })?;
            let len = usize::from_str_radix(head, 16).map_err(|e| e.to_string())?;
            if self.buf.len() < 4 + len {
                return Ok(lists);
            }
            let payload: Vec<u8> = self.buf.drain(..4 + len).skip(4).collect();
            lists.push(parse_devices(&String::from_utf8_lossy(&payload)));
        }
    }
}

/// Parses `getprop` output (`[key]: [value]` lines).
pub fn parse_getprop(text: &str) -> BTreeMap<String, String> {
    let mut props = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        let Some(rest) = line.strip_prefix('[') else {
            continue;
        };
        let Some((key, value)) = rest.split_once("]: [") else {
            continue;
        };
        let Some(value) = value.strip_suffix(']') else {
            continue;
        };
        props.insert(key.to_string(), value.to_string());
    }
    props
}

/// The AVD name from `adb emu avd name`: the first line that is not `OK`.
pub fn parse_avd_name(text: &str) -> Option<String> {
    text.lines()
        .map(|line| line.trim_matches(|c: char| c == '\r' || c.is_whitespace()))
        .find(|line| !line.is_empty() && *line != "OK")
        .filter(|line| !line.starts_with("KO"))
        .map(str::to_string)
}

/// `wm size`: the override size when set, else the physical size.
pub fn parse_wm_size(text: &str) -> Option<(u32, u32)> {
    let mut physical = None;
    let mut overridden = None;
    for line in text.lines() {
        let line = line.trim();
        let parse = |value: &str| {
            let (w, h) = value.trim().split_once('x')?;
            Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
        };
        if let Some(value) = line.strip_prefix("Physical size:") {
            physical = parse(value);
        } else if let Some(value) = line.strip_prefix("Override size:") {
            overridden = parse(value);
        }
    }
    overridden.or(physical)
}

/// The SDK's adb; every device command passes `-s <serial>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adb {
    pub path: PathBuf,
}

impl Adb {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Adb { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn run<S: AsRef<std::ffi::OsStr>>(
        &self,
        args: &[S],
        timeout: Duration,
    ) -> Result<Output, EmulatorError> {
        command::run(&self.path, args, timeout, DEFAULT_OUTPUT_CAP)
    }

    /// `adb -s <serial> args…`.
    pub fn on<S: AsRef<str>>(
        &self,
        serial: &str,
        args: &[S],
        timeout: Duration,
    ) -> Result<Output, EmulatorError> {
        let mut all: Vec<&str> = vec!["-s", serial];
        all.extend(args.iter().map(|a| a.as_ref()));
        self.run(&all, timeout)
    }

    /// `adb -s <serial> shell <line>`, the line passed as one argument for
    /// the device's `sh` (quote user values with [`command::quote`]).
    pub fn shell(
        &self,
        serial: &str,
        line: &str,
        timeout: Duration,
    ) -> Result<Output, EmulatorError> {
        self.on(serial, &["shell", line], timeout)
    }

    /// `adb devices -l`; a failure to run adb is an error.
    pub fn devices(&self) -> Result<Vec<AdbDevice>, EmulatorError> {
        let out = self.run(&["devices", "-l"], Duration::from_secs(15))?;
        if !out.success() {
            return Err(out.failure("adb devices"));
        }
        Ok(parse_devices(&out.stdout_text()))
    }

    pub fn getprop(&self, serial: &str) -> Result<BTreeMap<String, String>, EmulatorError> {
        let out = self.shell(serial, "getprop", GETPROP_TIMEOUT)?;
        if !out.success() {
            return Err(out.failure("adb shell getprop"));
        }
        Ok(parse_getprop(&out.stdout_text()))
    }

    pub fn getprop_one(&self, serial: &str, key: &str) -> Option<String> {
        let out = self
            .shell(
                serial,
                &format!("getprop {}", command::quote(key)),
                GETPROP_TIMEOUT,
            )
            .ok()?;
        out.success().then(|| out.stdout_text().trim().to_string())
    }

    /// The AVD a running emulator was started from.
    pub fn avd_name(&self, serial: &str) -> Option<String> {
        let out = self
            .on(serial, &["emu", "avd", "name"], Duration::from_secs(5))
            .ok()?;
        if !out.success() {
            return None;
        }
        parse_avd_name(&out.stdout_text())
    }

    /// `adb version`'s first line (A12).
    pub fn version(&self) -> Result<String, EmulatorError> {
        let out = self.run(&["version"], Duration::from_secs(10))?;
        if !out.success() {
            return Err(out.failure("adb version"));
        }
        Ok(out
            .stdout_text()
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string())
    }

    /// The display size `uiautomator` bounds are in (natural orientation).
    pub fn wm_size(&self, serial: &str) -> Result<(u32, u32), EmulatorError> {
        let out = self.shell(serial, "wm size", Duration::from_secs(10))?;
        parse_wm_size(&out.stdout_text()).ok_or_else(|| out.failure("adb shell wm size"))
    }
}

/// An error for a device that is not in state `device`.
pub fn not_ready(serial: &str, state: &AdbState) -> EmulatorError {
    match state.unavailable_reason() {
        Some(reason) => EmulatorError::new(ErrorCode::DeviceUnavailable, reason),
        None => EmulatorError::new(
            ErrorCode::NotReady,
            format!("{serial} is {}; retry once it has booted.", state.as_str()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_listing_with_banner_crlf_spaces_and_permissions() {
        let text = "* daemon not running; starting now at tcp:5037\r\n\
* daemon started successfully\r\n\
List of devices attached\r\n\
emulator-5554          device product:sdk_gphone64_arm64 model:Pixel_7 device:emu64a transport_id:1\r\n\
emulator-5556\toffline transport_id:2\r\n\
R58M 12 AB unauthorized usb:1-1 transport_id:3\r\n\
0123456789ABCDEF       no permissions (missing udev rules? user is in the plugdev group); see [http://developer.android.com/tools/device.html] usb:1-2\r\n\
192.168.1.20:5555      device product:panther model:Pixel_7 device:panther transport_id:4\r\n\
ZY22 recovery\r\n\
\r\n";
        let devices = parse_devices(text);
        assert_eq!(devices.len(), 6);
        assert_eq!(devices[0].serial, "emulator-5554");
        assert_eq!(devices[0].state, AdbState::Device);
        assert_eq!(devices[0].model(), Some("Pixel_7"));
        assert_eq!(devices[0].props["transport_id"], "1");
        assert!(devices[0].is_emulator());
        assert_eq!(devices[1].state, AdbState::Offline);
        assert_eq!(devices[1].state.device_state(), DeviceState::Booting);
        assert_eq!(devices[2].serial, "R58M 12 AB");
        assert_eq!(devices[2].state, AdbState::Unauthorized);
        assert_eq!(devices[2].props["usb"], "1-1");
        assert_eq!(devices[2].state.device_state(), DeviceState::Unavailable);
        assert!(devices[2]
            .state
            .unavailable_reason()
            .unwrap()
            .contains("USB debugging"));
        assert_eq!(devices[3].serial, "0123456789ABCDEF");
        assert_eq!(devices[3].state, AdbState::NoPermissions);
        assert!(devices[3].props.is_empty());
        assert_eq!(devices[4].serial, "192.168.1.20:5555");
        assert!(!devices[4].is_emulator());
        assert_eq!(devices[5].state, AdbState::Recovery);
        assert_eq!(
            devices[5].state.unavailable_reason().unwrap(),
            "The device is in recovery mode."
        );
        assert!(parse_devices("List of devices attached\n\n").is_empty());
    }

    #[test]
    fn a_serial_named_like_a_state_word_still_parses() {
        let devices = parse_devices("my device box device transport_id:9\n");
        assert_eq!(devices[0].serial, "my");
        // The first known word wins; adb never prints such serials for real
        // devices, and a serial with spaces before a non-state word is kept.
        let devices = parse_devices("Galaxy Tab S9 device transport_id:9\n");
        assert_eq!(devices[0].serial, "Galaxy Tab S9");
        assert_eq!(devices[0].state, AdbState::Device);
    }

    #[test]
    fn track_devices_frames_one_byte_at_a_time() {
        let first = "emulator-5554\toffline transport_id:1\n";
        let second = "emulator-5554\tdevice product:sdk model:Pixel transport_id:1\n";
        let mut stream = Vec::new();
        for payload in [first, "", second] {
            stream.extend_from_slice(format!("{:04x}", payload.len()).as_bytes());
            stream.extend_from_slice(payload.as_bytes());
        }
        let mut parser = TrackDevicesParser::new();
        let mut lists = Vec::new();
        for byte in &stream {
            lists.extend(parser.feed(std::slice::from_ref(byte)).unwrap());
            lists.extend(parser.feed(&[]).unwrap());
        }
        assert_eq!(lists.len(), 3);
        assert_eq!(lists[0][0].state, AdbState::Offline);
        assert!(lists[1].is_empty());
        assert_eq!(lists[2][0].state, AdbState::Device);
        assert!(TrackDevicesParser::new().feed(b"zz12").is_err());
    }

    #[test]
    fn getprop_avd_name_and_wm_size() {
        let props = parse_getprop(
            "[ro.build.version.release]: [13]\r\n[ro.build.version.sdk]: [33]\n[ro.product.model]: [sdk_gphone64_arm64]\n[empty]: []\nnoise\n",
        );
        assert_eq!(props["ro.build.version.release"], "13");
        assert_eq!(props["ro.build.version.sdk"], "33");
        assert_eq!(props["empty"], "");
        assert_eq!(props.len(), 4);
        assert_eq!(
            parse_avd_name("Pixel_4_XL_API_33\r\nOK\r\n").as_deref(),
            Some("Pixel_4_XL_API_33")
        );
        assert_eq!(parse_avd_name("OK\r\n"), None);
        assert_eq!(parse_avd_name("KO: unknown command\r\n"), None);
        assert_eq!(
            parse_wm_size("Physical size: 1440x3040\n"),
            Some((1440, 3040))
        );
        assert_eq!(
            parse_wm_size("Physical size: 1440x3040\nOverride size: 1080x2280\n"),
            Some((1080, 2280))
        );
        assert_eq!(parse_wm_size("error"), None);
    }
}
