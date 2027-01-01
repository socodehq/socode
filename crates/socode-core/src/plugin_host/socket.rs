//! WebSockets for `script` plugins (host-api.md "net, process"):
//! `net.connect`, `net.send`, `net.receive` and `net.close`, to the hosts
//! the `net` scope lists (`wss`, or plain `ws` to a listed
//! `localhost:<port>`).
//!
//! The plugin pulls: `net.receive` waits on its own host-call thread until
//! messages arrive, so a socket needs no thread of its own, and a plugin
//! that falls behind leaves the bytes with the sender instead of filling
//! memory here. The TCP socket is read outside the session's lock, so a send
//! never waits for the next message.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde_json::{json, Value};
use socode_plugins::capabilities::Capability;
use socode_plugins::host_api::param_str;
use socode_plugins::protocol::{ErrorCode, WireError};
use tungstenite::client::IntoClientRequest;
use tungstenite::http::{HeaderName, HeaderValue};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tungstenite::{HandshakeError, Message, WebSocket};
use ureq::rustls;

use super::net;
use super::scope::invalid;

/// Sockets one plugin may have open or opening.
pub const MAX_SOCKETS: usize = 8;
/// Largest message received; a longer one closes the socket.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
/// A `net.receive` answer takes no further message past this size.
const BATCH_BYTES: usize = 256 * 1024;
/// A socket this quiet is pinged; one as quiet again is taken for dead.
const QUIET: Duration = Duration::from_secs(30);
/// How long a write may wait for a peer that does not read.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const READ_BUFFER: usize = 16 * 1024;
/// Headers the host sets itself (`Sec-WebSocket-*` as well).
const RESERVED_HEADERS: &[&str] = &[
    "host",
    "connection",
    "upgrade",
    "content-length",
    "transfer-encoding",
];

/// The connection as tungstenite sees it. During the handshake a read waits
/// for the network; afterwards it gives what was fed in, or `WouldBlock`.
struct Pipe {
    tcp: TcpStream,
    tls: Option<Box<rustls::ClientConnection>>,
    /// Received, decrypted and not read yet.
    inbox: Vec<u8>,
    read: usize,
    ended: bool,
    /// Set while shaking hands: when to give up.
    deadline: Option<Instant>,
}

impl Pipe {
    /// Takes bytes that came off the network.
    fn feed(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        if self.read == self.inbox.len() {
            self.inbox.clear();
            self.read = 0;
        }
        let Some(tls) = &mut self.tls else {
            self.inbox.extend_from_slice(bytes);
            return Ok(());
        };
        while !bytes.is_empty() {
            if tls.read_tls(&mut bytes)? == 0 {
                break;
            }
            let state = tls
                .process_new_packets()
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let start = self.inbox.len();
            self.inbox
                .resize(start + state.plaintext_bytes_to_read(), 0);
            tls.reader().read_exact(&mut self.inbox[start..])?;
            if state.peer_has_closed() {
                self.ended = true;
            }
        }
        self.push()
    }

    /// Sends what TLS has ready.
    fn push(&mut self) -> io::Result<()> {
        if let Some(tls) = &mut self.tls {
            while tls.wants_write() {
                tls.write_tls(&mut self.tcp).map_err(timed_out)?;
            }
        }
        Ok(())
    }

    /// Waits for bytes, at most until `deadline`.
    fn fill(&mut self, deadline: Instant) -> io::Result<()> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.tcp.set_read_timeout(Some(left))?;
        let mut buffer = [0; 4096];
        match self.tcp.read(&mut buffer) {
            Ok(0) => {
                self.ended = true;
                Ok(())
            }
            Ok(n) => self.feed(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
            Err(e) => Err(timed_out(e)),
        }
    }

    fn secure(&mut self, deadline: Instant) -> io::Result<()> {
        while self.tls.as_ref().is_some_and(|tls| tls.is_handshaking()) {
            self.push()?;
            if self.ended {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            if self.tls.as_ref().is_some_and(|tls| tls.is_handshaking()) {
                self.fill(deadline)?;
            }
        }
        self.push()
    }
}

/// A socket timeout is `WouldBlock` on Unix, which tungstenite takes for a
/// socket that does not block.
fn timed_out(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::WouldBlock => io::ErrorKind::TimedOut.into(),
        _ => error,
    }
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let waiting = &self.inbox[self.read..];
            if !waiting.is_empty() {
                let n = waiting.len().min(buf.len());
                buf[..n].copy_from_slice(&waiting[..n]);
                self.read += n;
                return Ok(n);
            }
            if self.ended {
                return Ok(0);
            }
            match self.deadline {
                Some(deadline) => self.fill(deadline)?,
                None => return Err(io::ErrorKind::WouldBlock.into()),
            }
        }
    }
}

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.tls {
            Some(tls) => {
                let n = tls.writer().write(buf)?;
                self.push()?;
                Ok(n)
            }
            None => self.tcp.write(buf).map_err(timed_out),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.push()
    }
}

/// How a socket ended.
#[derive(Clone)]
struct Closed {
    code: u16,
    reason: String,
    /// Both sides said so, rather than the connection breaking.
    clean: bool,
}

impl Closed {
    fn broken(reason: impl Into<String>) -> Self {
        Closed {
            code: 1006,
            reason: reason.into(),
            clean: false,
        }
    }

    fn json(&self) -> Value {
        json!({ "code": self.code, "reason": self.reason, "clean": self.clean })
    }
}

struct Session {
    ws: WebSocket<Pipe>,
    closed: Option<Closed>,
}

impl Session {
    /// The messages that have arrived, up to [`BATCH_BYTES`]. What ended
    /// the socket, if anything did, is in `closed` afterwards.
    fn take(&mut self) -> Vec<Value> {
        let mut messages = Vec::new();
        let mut size = 0;
        while self.closed.is_none() && size < BATCH_BYTES {
            match self.ws.read() {
                Ok(Message::Text(text)) => {
                    size += text.len();
                    messages.push(json!({ "text": text.as_str() }));
                }
                Ok(Message::Binary(bytes)) => {
                    size += bytes.len();
                    messages.push(json!({ "base64": STANDARD.encode(&bytes) }));
                }
                Ok(Message::Close(frame)) => {
                    // Sends the answering close frame.
                    let _ = self.ws.flush();
                    self.closed = Some(match frame {
                        Some(frame) => Closed {
                            code: frame.code.into(),
                            reason: frame.reason.as_str().to_owned(),
                            clean: true,
                        },
                        None => Closed {
                            code: 1005,
                            reason: String::new(),
                            clean: true,
                        },
                    });
                }
                // Pings are answered by tungstenite.
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(tungstenite::Error::Capacity(_)) => {
                    let reason = "a message was larger than 1 MiB";
                    let _ = self.ws.close(Some(CloseFrame {
                        code: CloseCode::Size,
                        reason: reason.into(),
                    }));
                    self.closed = Some(Closed {
                        code: 1009,
                        reason: reason.into(),
                        clean: false,
                    });
                }
                Err(e) => self.closed = Some(Closed::broken(e.to_string())),
            }
        }
        messages
    }
}

/// One open socket.
struct Socket {
    session: Mutex<Session>,
    /// The same TCP socket, read by the one `net.receive` at a time.
    reader: Mutex<TcpStream>,
    /// And once more, to end it without waiting for either lock.
    tcp: TcpStream,
}

fn stuck<T>(_: T) -> WireError {
    WireError::new(ErrorCode::ActionFailed, "The socket is unavailable.")
}

impl Socket {
    fn end(&self) {
        let _ = self.tcp.shutdown(Shutdown::Both);
    }

    fn send(&self, message: Message) -> Result<(), WireError> {
        let mut session = self.session.lock().map_err(stuck)?;
        if session.closed.is_some() {
            return Err(gone());
        }
        session.ws.send(message).map_err(|e| {
            // Part of a frame may be out: nothing can follow it.
            session.closed = Some(Closed::broken(e.to_string()));
            self.end();
            WireError::new(ErrorCode::ActionFailed, format!("net.send: {e}"))
        })
    }

    fn close(&self, code: u16, reason: &str) -> Result<(), WireError> {
        let mut session = self.session.lock().map_err(stuck)?;
        if session.closed.is_none() {
            let _ = session.ws.close(Some(CloseFrame {
                code: code.into(),
                reason: reason.into(),
            }));
            session.closed = Some(Closed {
                code,
                reason: reason.to_owned(),
                clean: true,
            });
        }
        // Wakes `receive`, which answers that it closed.
        self.end();
        Ok(())
    }

    /// Waits for messages or the end: `{ messages, closed? }`.
    fn receive(&self) -> Result<(Value, bool), WireError> {
        let mut reader = self.reader.try_lock().map_err(|_| {
            WireError::new(
                ErrorCode::Conflict,
                "Another net.receive is waiting on this socket.",
            )
        })?;
        let mut buffer = vec![0; READ_BUFFER];
        let mut pinged = false;
        loop {
            {
                let mut session = self.session.lock().map_err(stuck)?;
                let messages = session.take();
                if let Some(closed) = &session.closed {
                    self.end();
                    let answer = json!({ "messages": messages, "closed": closed.json() });
                    return Ok((answer, true));
                }
                if !messages.is_empty() {
                    return Ok((json!({ "messages": messages }), false));
                }
            }
            let got = reader.read(&mut buffer);
            let mut session = self.session.lock().map_err(stuck)?;
            let broken = match got {
                Ok(0) => {
                    session.ws.get_mut().ended = true;
                    None
                }
                Ok(n) => {
                    pinged = false;
                    session.ws.get_mut().feed(&buffer[..n]).err()
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => None,
                Err(e) if matches!(timed_out_kind(&e), io::ErrorKind::TimedOut) => {
                    if pinged {
                        Some(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "the server stopped answering",
                        ))
                    } else {
                        pinged = true;
                        let ping = session.ws.send(Message::Ping(Default::default()));
                        ping.err().map(io::Error::other)
                    }
                }
                Err(e) => Some(e),
            };
            if let Some(e) = broken {
                session
                    .closed
                    .get_or_insert_with(|| Closed::broken(e.to_string()));
            }
        }
    }
}

fn timed_out_kind(error: &io::Error) -> io::ErrorKind {
    match error.kind() {
        io::ErrorKind::WouldBlock => io::ErrorKind::TimedOut,
        kind => kind,
    }
}

fn gone() -> WireError {
    WireError::new(ErrorCode::NotFound, "The socket is closed.")
}

/// One plugin's sockets.
#[derive(Default)]
struct Held {
    /// Raised by [`Sockets::release`]: a connection still being made for
    /// an earlier run is dropped.
    run: u64,
    connecting: usize,
    open: HashMap<String, Arc<Socket>>,
}

/// Every plugin's open sockets.
#[derive(Default)]
pub struct Sockets {
    plugins: Mutex<HashMap<String, Held>>,
    next: AtomicU64,
}

impl Sockets {
    pub fn call(
        &self,
        key: &str,
        method: &str,
        params: &Value,
        granted: &[Capability],
    ) -> Result<Value, WireError> {
        if method == "net.connect" {
            return self.connect(key, params, granted);
        }
        let id = param_str(params, "socket")?;
        let socket = self
            .plugins
            .lock()
            .map_err(stuck)?
            .get(key)
            .and_then(|held| held.open.get(id).cloned())
            .ok_or_else(gone)?;
        match method {
            "net.send" => {
                socket.send(message(params)?)?;
                Ok(json!({}))
            }
            "net.receive" => {
                let (answer, closed) = socket.receive()?;
                if closed {
                    if let Some(held) = self.plugins.lock().map_err(stuck)?.get_mut(key) {
                        held.open.remove(id);
                    }
                }
                Ok(answer)
            }
            "net.close" => {
                let (code, reason) = close_params(params)?;
                socket.close(code, reason)?;
                Ok(json!({}))
            }
            _ => Err(WireError::new(ErrorCode::UnknownMethod, method.to_owned())),
        }
    }

    /// Whether `key` has a socket open.
    pub fn any(&self, key: &str) -> bool {
        self.plugins
            .lock()
            .is_ok_and(|p| p.get(key).is_some_and(|held| !held.open.is_empty()))
    }

    /// Ends every socket of `key`: its worker stopped, or it was turned off.
    pub fn release(&self, key: &str) {
        let Ok(mut plugins) = self.plugins.lock() else {
            return;
        };
        if let Some(held) = plugins.get_mut(key) {
            held.run += 1;
            for (_, socket) in held.open.drain() {
                socket.end();
            }
        }
    }

    fn connect(
        &self,
        key: &str,
        params: &Value,
        granted: &[Capability],
    ) -> Result<Value, WireError> {
        let run = {
            let mut plugins = self.plugins.lock().map_err(stuck)?;
            let held = plugins.entry(key.to_owned()).or_default();
            if held.open.len() + held.connecting >= MAX_SOCKETS {
                return Err(WireError::new(
                    ErrorCode::Conflict,
                    format!("A plugin has at most {MAX_SOCKETS} sockets open."),
                ));
            }
            held.connecting += 1;
            held.run
        };
        let result = open(params, granted);
        let mut plugins = self.plugins.lock().map_err(stuck)?;
        let held = plugins.entry(key.to_owned()).or_default();
        held.connecting -= 1;
        let (socket, protocol) = result?;
        if held.run != run {
            socket.end();
            return Err(WireError::new(
                ErrorCode::Unavailable,
                "The plugin stopped while it was connecting.",
            ));
        }
        let id = format!("w-{}", self.next.fetch_add(1, Ordering::Relaxed) + 1);
        held.open.insert(id.clone(), Arc::new(socket));
        Ok(json!({ "socket": id, "protocol": protocol }))
    }
}

/// `{ text }` or `{ base64 }`.
fn message(params: &Value) -> Result<Message, WireError> {
    match (params.get("text"), params.get("base64")) {
        (Some(Value::String(text)), None) => Ok(Message::text(text.as_str())),
        (None, Some(Value::String(data))) => STANDARD
            .decode(data)
            .map(Message::binary)
            .map_err(|e| invalid(format!("base64: {e}"))),
        _ => Err(invalid(
            "a message is \"text\" or \"base64\", one of them, as a string",
        )),
    }
}

/// The codes and reasons a browser lets a page close with.
fn close_params(params: &Value) -> Result<(u16, &str), WireError> {
    let code = match params.get("code") {
        None | Some(Value::Null) => 1000,
        Some(code) => {
            code.as_u64()
                .filter(|c| *c == 1000 || (3000..5000).contains(c))
                .ok_or_else(|| invalid("\"code\" is 1000, or 3000 to 4999"))? as u16
        }
    };
    let reason = match params.get("reason") {
        None | Some(Value::Null) => "",
        Some(reason) => reason
            .as_str()
            .filter(|r| r.len() <= 123)
            .ok_or_else(|| invalid("\"reason\" is a string of at most 123 bytes"))?,
    };
    Ok((code, reason))
}

fn open(params: &Value, granted: &[Capability]) -> Result<(Socket, String), WireError> {
    let roots = webpki_roots::TLS_SERVER_ROOTS.to_vec();
    open_trusting(params, granted, rustls::RootCertStore { roots })
}

fn open_trusting(
    params: &Value,
    granted: &[Capability],
    roots: rustls::RootCertStore,
) -> Result<(Socket, String), WireError> {
    let mut url =
        url::Url::parse(param_str(params, "url")?).map_err(|e| invalid(format!("url: {e}")))?;
    url.set_fragment(None);
    let secure = match url.scheme() {
        "wss" => true,
        "ws" => false,
        other => {
            return Err(invalid(format!(
                "\"{other}\" URLs cannot be connected to; use wss"
            )))
        }
    };
    net::allowed(&url, granted)?;
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|e| invalid(format!("url: {e}")))?;
    let headers = request.headers_mut();
    let agent = format!("SOCode/{} plugin", socode_plugins::HOST_VERSION);
    if let Ok(agent) = HeaderValue::from_str(&agent) {
        headers.insert("user-agent", agent);
    }
    for (name, value) in net::headers(params, RESERVED_HEADERS)? {
        if name.to_ascii_lowercase().starts_with("sec-websocket-") {
            return Err(invalid(format!("the \"{name}\" header is set by SOCode")));
        }
        let parsed = HeaderName::from_bytes(name.as_bytes()).ok();
        let value = HeaderValue::from_str(&value).ok();
        let (Some(parsed), Some(value)) = (parsed, value) else {
            return Err(invalid(format!("the \"{name}\" header is not valid")));
        };
        headers.insert(parsed, value);
    }
    if let Some(protocols) = params.get("protocols").filter(|p| !p.is_null()) {
        let names: Option<Vec<&str>> = protocols
            .as_array()
            .and_then(|list| list.iter().map(Value::as_str).collect());
        let names = names.ok_or_else(|| invalid("\"protocols\" is a list of strings"))?;
        if !names.is_empty() {
            let value = HeaderValue::from_str(&names.join(", "))
                .map_err(|_| invalid("\"protocols\" has a name that is not valid"))?;
            headers.insert("sec-websocket-protocol", value);
        }
    }

    let deadline = Instant::now() + net::timeout(params);
    let failed = |error: io::Error| {
        let code = match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => ErrorCode::Timeout,
            _ => ErrorCode::ActionFailed,
        };
        WireError::new(code, format!("{url}: {error}"))
    };
    let tcp = dial(&url, deadline).map_err(failed)?;
    let (reader, ender) = (|| {
        tcp.set_nodelay(true)?;
        tcp.set_write_timeout(Some(WRITE_TIMEOUT))?;
        Ok((tcp.try_clone()?, tcp.try_clone()?))
    })()
    .map_err(failed)?;
    let tls = if secure {
        let host = url.host_str().unwrap_or_default();
        Some(Box::new(tls(host, roots).map_err(failed)?))
    } else {
        None
    };
    let mut pipe = Pipe {
        tcp,
        tls,
        inbox: Vec::new(),
        read: 0,
        ended: false,
        deadline: Some(deadline),
    };
    pipe.secure(deadline).map_err(failed)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let (mut ws, response) = tungstenite::client::client_with_config(request, pipe, Some(config))
        .map_err(|error| match error {
        HandshakeError::Failure(tungstenite::Error::Io(e)) => failed(e),
        HandshakeError::Failure(tungstenite::Error::Http(response)) => WireError::new(
            ErrorCode::ActionFailed,
            format!(
                "{url}: the server answered {} instead of opening a WebSocket",
                response.status()
            ),
        ),
        HandshakeError::Failure(e) => {
            WireError::new(ErrorCode::ActionFailed, format!("{url}: {e}"))
        }
        HandshakeError::Interrupted(_) => failed(io::ErrorKind::TimedOut.into()),
    })?;
    ws.get_mut().deadline = None;
    // The clones share the socket, so this is the reader's timeout too.
    reader.set_read_timeout(Some(QUIET)).map_err(failed)?;
    let protocol = response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|p| p.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let socket = Socket {
        session: Mutex::new(Session { ws, closed: None }),
        reader: Mutex::new(reader),
        tcp: ender,
    };
    Ok((socket, protocol))
}

/// A TCP connection to the first of the host's addresses that answers.
fn dial(url: &url::Url, deadline: Instant) -> io::Result<TcpStream> {
    let host = url.host_str().unwrap_or_default();
    let port = url.port_or_known_default().unwrap_or(443);
    let mut last = io::Error::new(io::ErrorKind::NotFound, "the host has no address");
    for address in (host, port).to_socket_addrs()? {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match TcpStream::connect_timeout(&address, left) {
            Ok(tcp) => return Ok(tcp),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn tls(host: &str, roots: rustls::RootCertStore) -> io::Result<rustls::ClientConnection> {
    let config = rustls::ClientConfig::builder_with_provider(
        rustls::crypto::ring::default_provider().into(),
    )
    .with_protocol_versions(&[&rustls::version::TLS12, &rustls::version::TLS13])
    .map_err(io::Error::other)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let name =
        rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
    rustls::ClientConnection::new(Arc::new(config), name).map_err(io::Error::other)
}

#[cfg(test)]
#[path = "socket_tests.rs"]
mod tests;
