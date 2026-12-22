//! The control channel between the app and `socode-sim-helper` (both
//! sides), "Helper IPC (decision)" in task.md.
//!
//! Frames on the helper's stdin and stdout: a `u32` little-endian length,
//! then that many bytes of UTF-8 JSON. Requests are `{"id", "cmd", ...}`,
//! responses `{"id", "ok": true, "result"}` or `{"id", "ok": false,
//! "error": {"code", "message"}}`, and events `{"event", ...}`. Frames and
//! surfaces never travel here; they go over Mach (`crate::mach`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, Read, Write};

/// Raised when the messages change incompatibly; `hello` reports it.
pub const PROTOCOL_VERSION: u32 = 1;

/// The largest frame either side accepts (an accessibility tree is the
/// biggest answer, far below this).
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

/// Writes one frame.
pub fn write_frame(out: &mut impl Write, json: &[u8]) -> io::Result<()> {
    if json.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "frame of {} bytes is over the {MAX_FRAME}-byte limit",
                json.len()
            ),
        ));
    }
    let mut buf = Vec::with_capacity(4 + json.len());
    buf.extend_from_slice(&(json.len() as u32).to_le_bytes());
    buf.extend_from_slice(json);
    out.write_all(&buf)?;
    out.flush()
}

/// Reads one frame; `Ok(None)` at a clean end of stream.
pub fn read_frame(input: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    let mut filled = 0;
    while filled < 4 {
        match input.read(&mut len[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "stream ended inside a frame length",
                ))
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {len} bytes is over the {MAX_FRAME}-byte limit"),
        ));
    }
    let mut body = vec![0u8; len];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

pub fn write_json(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let json = serde_json::to_vec(value).map_err(io::Error::other)?;
    write_frame(out, &json)
}

/// A touch phase on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchPhase {
    Begin,
    Move,
    End,
}

impl From<crate::contract::Phase> for TouchPhase {
    fn from(phase: crate::contract::Phase) -> Self {
        match phase {
            crate::contract::Phase::Begin => TouchPhase::Begin,
            crate::contract::Phase::Move => TouchPhase::Move,
            crate::contract::Phase::End => TouchPhase::End,
        }
    }
}

fn default_hold_ms() -> u64 {
    40
}

fn default_gesture_interval_ms() -> u64 {
    16
}

fn default_key_interval_ms() -> u64 {
    crate::keyboard::FRAME_INTERVAL_MS
}

fn default_max_nodes() -> usize {
    crate::ax::MAX_NODES
}

/// What the app asks. Coordinates are 0..1 from the top-left of the
/// framebuffer; the helper scales them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    Hello,
    StartCapture,
    StopCapture,
    Touch {
        phase: TouchPhase,
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edge: Option<u8>,
    },
    Tap {
        x: f64,
        y: f64,
        #[serde(default = "default_hold_ms")]
        hold_ms: u64,
    },
    /// Two fingers in one message (a pinch, C8).
    MultiTouch {
        phase: TouchPhase,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    /// One finger along `points` (begin, moves, end), `interval_ms` apart;
    /// the end follows the last move after at least 50 ms. Answers after
    /// the last point.
    Gesture {
        points: Vec<crate::contract::TouchPoint>,
        #[serde(default = "default_gesture_interval_ms")]
        interval_ms: u64,
    },
    /// Keyboard frames on the HID page 0x07, `interval_ms` apart (C4).
    Keys {
        frames: Vec<crate::contract::KeyFrame>,
        #[serde(default = "default_key_interval_ms")]
        interval_ms: u64,
    },
    /// Releases pressed keys (newest first) and ends a live touch (C9).
    CancelInput,
    /// `home`, `swipe_home`, `app_switcher`, `lock`, `side_button`, `siri`,
    /// `software_keyboard`, and the chrome's buttons (`power`,
    /// `volume_up`, `volume_down`, `action`, `mute`).
    Button {
        name: String,
    },
    /// `portrait`, `portrait_upside_down`, `landscape_left`,
    /// `landscape_right`.
    Rotate {
        orientation: String,
    },
    /// The frontmost app's accessibility tree as raw nodes in points
    /// (`crate::ax::RawAxNode`), with the screen frame. Error
    /// `ax_unavailable` while the device is still starting.
    AxTree {
        #[serde(default = "default_max_nodes")]
        max_nodes: usize,
    },
    /// D22: `{bundle_id, pid}` of the frontmost app.
    AxFrontmost,
    /// D21: Debug > Simulate Memory Warning.
    MemoryWarning,
    /// C11: show or hide the software keyboard (Cmd-K in Simulator.app).
    ToggleSoftwareKeyboard,
    /// F1, open question 11: Device Hub's input flag read in process
    /// (`{active}`).
    DeviceHubState,
    /// D20: the first step of the Device Hub repair.
    SetDeviceHubState {
        active: bool,
    },
    /// L9: while paused the helper sends no frame-ready messages (new
    /// surfaces and `config` still go out, so the app's surface stays the
    /// simulator's live one). Resuming sends one frame-ready at once.
    PauseFrames {
        paused: bool,
    },
    Ping,
    ShutdownHelper,
}

/// A request frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub command: Command,
}

/// Error codes the helper answers.
pub mod codes {
    pub const BAD_REQUEST: &str = "bad_request";
    pub const DEVICE_NOT_FOUND: &str = "device_not_found";
    pub const DEVICE_NOT_BOOTED: &str = "device_not_booted";
    pub const FRAMEBUFFER_MISSING: &str = "framebuffer_missing";
    pub const PRIVATE_API_UNAVAILABLE: &str = "private_api_unavailable";
    pub const NOT_CAPTURING: &str = "not_capturing";
    pub const UNSUPPORTED: &str = "unsupported";
    /// The accessibility tree is not there yet (the device is starting).
    pub const AX_UNAVAILABLE: &str = "ax_unavailable";
    pub const FAILED: &str = "failed";
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireError {
    pub code: String,
    pub message: String,
    /// For `private_api_unavailable`: the names that are missing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

impl WireError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        WireError {
            code: code.into(),
            message: message.into(),
            missing: Vec::new(),
        }
    }
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)?;
        if !self.missing.is_empty() {
            write!(f, " ({})", self.missing.join(", "))?;
        }
        Ok(())
    }
}

/// A response frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<WireError>,
}

impl Response {
    pub fn ok(id: u64, result: Value) -> Self {
        Response {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: u64, error: WireError) -> Self {
        Response {
            id,
            ok: false,
            result: None,
            error: Some(error),
        }
    }

    pub fn into_result(self) -> Result<Value, WireError> {
        if self.ok {
            Ok(self.result.unwrap_or(Value::Null))
        } else {
            Err(self
                .error
                .unwrap_or_else(|| WireError::new(codes::FAILED, "the helper gave no reason")))
        }
    }
}

/// What the helper tells the app unasked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The framebuffer's size or orientation changed.
    Config {
        width: u32,
        height: u32,
        orientation: u32,
    },
    DeviceGone {
        udid: String,
    },
    CaptureError {
        code: String,
        message: String,
    },
}

/// Anything the helper writes.
#[derive(Clone, Debug, PartialEq)]
pub enum HelperMessage {
    Response(Response),
    Event(Event),
}

impl HelperMessage {
    pub fn parse(json: &[u8]) -> Result<Self, serde_json::Error> {
        let value: Value = serde_json::from_slice(json)?;
        if value.get("event").is_some() {
            serde_json::from_value(value).map(HelperMessage::Event)
        } else {
            serde_json::from_value(value).map(HelperMessage::Response)
        }
    }
}

/// `hello`'s answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub helper_version: String,
    pub xcode: XcodeInfo,
    pub device: DeviceInfo,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct XcodeInfo {
    pub version: Option<String>,
    pub build: Option<String>,
    pub developer_dir: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub udid: String,
    pub name: Option<String>,
    pub runtime: Option<String>,
    pub state: Option<String>,
}

/// `start_capture`'s answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptureInfo {
    pub width: u32,
    pub height: u32,
    /// Device pixels per point, when known.
    pub scale: Option<f64>,
    /// UIDeviceOrientation (1 portrait ... 4 landscape left), when known.
    pub orientation: Option<u32>,
    /// FourCC as text, e.g. "BGRA".
    pub pixel_format: String,
    pub bytes_per_row: u32,
}

/// A FourCC as text ("BGRA", "420f"); unprintable codes as hex.
pub fn fourcc(code: u32) -> String {
    let bytes = code.to_be_bytes();
    if bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        format!("{code:#010x}")
    }
}

/// Helper exit codes.
pub mod exit {
    pub const OK: u8 = 0;
    pub const BAD_ARGUMENTS: u8 = 2;
    pub const PRIVATE_API_UNAVAILABLE: u8 = 3;
    pub const DEVICE_NOT_FOUND: u8 = 4;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frames_round_trip() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"{\"a\":1}").unwrap();
        write_frame(&mut buf, b"").unwrap();
        write_json(&mut buf, &json!({"s": "ş"})).unwrap();
        assert_eq!(&buf[..4], &7u32.to_le_bytes());
        let mut input = &buf[..];
        assert_eq!(read_frame(&mut input).unwrap().unwrap(), b"{\"a\":1}");
        assert_eq!(read_frame(&mut input).unwrap().unwrap(), b"");
        let third = read_frame(&mut input).unwrap().unwrap();
        assert_eq!(third.len(), "{\"s\":\"ş\"}".len());
        assert_eq!(read_frame(&mut input).unwrap(), None);
    }

    #[test]
    fn truncated_and_oversized_frames_fail() {
        let mut input: &[u8] = &[5, 0];
        assert_eq!(
            read_frame(&mut input).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        let mut input: &[u8] = &[5, 0, 0, 0, b'{'];
        assert_eq!(
            read_frame(&mut input).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        let big = ((MAX_FRAME + 1) as u32).to_le_bytes();
        let mut input: &[u8] = &big;
        assert_eq!(
            read_frame(&mut input).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(write_frame(&mut Vec::new(), &vec![0; MAX_FRAME + 1]).is_err());
    }

    #[test]
    fn requests_use_the_documented_shape() {
        let request = Request {
            id: 7,
            command: Command::Touch {
                phase: TouchPhase::Begin,
                x: 0.5,
                y: 0.25,
                edge: None,
            },
        };
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({"id": 7, "cmd": "touch", "phase": "begin", "x": 0.5, "y": 0.25})
        );
        let tap: Request =
            serde_json::from_value(json!({"id": 1, "cmd": "tap", "x": 0.1, "y": 0.2})).unwrap();
        assert_eq!(
            tap.command,
            Command::Tap {
                x: 0.1,
                y: 0.2,
                hold_ms: 40
            }
        );
        let hello: Request = serde_json::from_value(json!({"id": 2, "cmd": "hello"})).unwrap();
        assert_eq!(hello.command, Command::Hello);
        let shutdown: Request =
            serde_json::from_value(json!({"id": 3, "cmd": "shutdown_helper"})).unwrap();
        assert_eq!(shutdown.command, Command::ShutdownHelper);
        assert!(serde_json::from_value::<Request>(json!({"id": 4, "cmd": "explode"})).is_err());
    }

    #[test]
    fn responses_and_events_parse() {
        let ok = HelperMessage::parse(br#"{"id":1,"ok":true,"result":{"pong":true}}"#).unwrap();
        assert_eq!(
            ok,
            HelperMessage::Response(Response::ok(1, json!({"pong": true})))
        );
        let err = HelperMessage::parse(
            br#"{"id":2,"ok":false,"error":{"code":"private_api_unavailable","message":"changed","missing":["IndigoHIDMessageForButton"]}}"#,
        )
        .unwrap();
        let HelperMessage::Response(err) = err else {
            panic!("not a response")
        };
        let error = err.into_result().unwrap_err();
        assert_eq!(error.code, codes::PRIVATE_API_UNAVAILABLE);
        assert_eq!(error.missing, vec!["IndigoHIDMessageForButton"]);
        assert_eq!(
            error.to_string(),
            "private_api_unavailable: changed (IndigoHIDMessageForButton)"
        );
        let event = HelperMessage::parse(
            br#"{"event":"config","width":1206,"height":2622,"orientation":1}"#,
        )
        .unwrap();
        assert_eq!(
            event,
            HelperMessage::Event(Event::Config {
                width: 1206,
                height: 2622,
                orientation: 1
            })
        );
        assert_eq!(
            serde_json::to_value(Event::DeviceGone { udid: "U".into() }).unwrap(),
            json!({"event": "device_gone", "udid": "U"})
        );
    }

    #[test]
    fn fourcc_text() {
        assert_eq!(fourcc(0x4247_5241), "BGRA");
        assert_eq!(fourcc(0x3432_3066), "420f");
        assert_eq!(fourcc(1), "0x00000001");
    }
}
