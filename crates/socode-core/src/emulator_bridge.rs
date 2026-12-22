//! Agents drive the mobile emulator (iOS Simulators, Android emulators and
//! devices) through an MCP server of SOCode's own, `socode_emulator`. Built
//! like the browser bridge ([`crate::browser::bridge`]): a process-wide
//! listener on the loopback, a token per session holding its worktree, and a
//! stdio subcommand (`emulator-mcp`) of the SOCode binary that the provider
//! starts and that forwards each tool call here.
//!
//! A call is not answered on its connection's thread: it becomes a [`Job`]
//! the app takes from [`jobs`] and runs, off its main thread, against its
//! emulator hub (`socode_emulator::hub_api::EmulatorHubApi`); the connection
//! waits for as long as the tool may take, plus a grace. The tools
//! themselves are in [`tools`]. Every tool but `emulator_exec` and
//! `emulator_repair_input` is allowed up front; the user approves each call
//! of those two.
use crate::browser::{Content, ToolOutput};
use serde::Deserialize;
use serde_json::{json, Value};
use socode_emulator::hub_api::EmulatorHubApi;
use socode_emulator::tools::{self as contract, SERVER_NAME as TOOL_SERVER_NAME};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc, Arc, Mutex, OnceLock, PoisonError, RwLock,
    },
    time::{Duration, Instant},
};

#[cfg(test)]
mod device_tests;
#[cfg(test)]
mod tests;
pub mod tools;

/// A request, in either direction, is never longer than this.
const MAX_WIRE_BYTES: usize = 1_048_576;
/// An answer from the app: room for a screenshot.
const MAX_ANSWER_BYTES: usize = 16 * 1_048_576;
/// No text item is longer than this; what a tool has beyond it is cut.
const MAX_TEXT_BYTES: usize = 96_000;
/// No image is larger than this, base64 included.
const MAX_IMAGE_BYTES: usize = 8 * 1_048_576;
const ENV_ENDPOINT: &str = "SOCODE_EMULATOR_ENDPOINT";
const ENV_TOKEN: &str = "SOCODE_EMULATOR_TOKEN";
const ENV_SESSION: &str = "SOCODE_EMULATOR_SESSION";
const ENV_EXECUTABLE: &str = "SOCODE_EMULATOR_EXECUTABLE";
const ENV_KEYS: [&str; 4] = [ENV_ENDPOINT, ENV_TOKEN, ENV_SESSION, ENV_EXECUTABLE];
const SUBCOMMAND: &str = "emulator-mcp";

pub const SERVER_NAME: &str = TOOL_SERVER_NAME;
pub use contract::SERVER_INSTRUCTIONS as INSTRUCTIONS;

/// How much longer a connection waits than the tool may take, and the stdio
/// side than the connection.
const GRACE: Duration = Duration::from_secs(15);
/// Calls waiting on the app each hold a connection.
const MAX_CONNECTIONS: usize = 32;
/// A connection says what it wants within this.
const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
/// Writing an answer, a screenshot included, takes no longer than this.
const ANSWER_DEADLINE: Duration = Duration::from_secs(30);
/// Calls the stdio server has in flight at once.
const MAX_IN_FLIGHT: usize = 16;
/// Sessions whose tokens are kept; the oldest go first beyond it.
const MAX_SESSIONS: usize = 512;
/// How often a waiting connection looks whether its caller gave up.
const POLL: Duration = Duration::from_millis(200);

/// Whether sessions are given the emulator tools at all (F3). The app sets
/// it from its settings and from whether any platform is supported; a
/// session started while it is off has no server, and calls on an existing
/// one answer `emulator_disabled`.
static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

static DATA_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

/// The app's data folder; the hub keeps helper pidfiles under
/// `<data dir>/emulator/`. Called once at app start.
pub fn configure(data_dir: PathBuf) {
    if let Ok(mut slot) = DATA_DIR.write() {
        *slot = Some(data_dir);
    }
}

/// What [`configure`] was given.
pub fn data_dir() -> Option<PathBuf> {
    DATA_DIR.read().ok().and_then(|dir| dir.clone())
}

/// User control on a device (C7) is SOCode's shared [`ControlState`]: the
/// hub gets one per device session through [`control_factory`].
///
/// [`ControlState`]: crate::control_state::ControlState
impl socode_emulator::hub::ControlTracker for crate::control_state::ControlState {
    fn agent_used(&mut self, now: Instant) {
        crate::control_state::ControlState::agent_used(self, now);
    }

    fn agent_active(&self, now: Instant) -> bool {
        crate::control_state::ControlState::agent_active(self, now)
    }

    fn user_input(&mut self, now: Instant) {
        // Clicks, drags, keys and wheel scrolls all change the app on a
        // device: each counts as a click.
        crate::control_state::ControlState::user_input(
            self,
            crate::control_state::UserInput::Click,
            now,
        );
    }

    fn give_back(&mut self) {
        crate::control_state::ControlState::give_back(self);
    }

    fn user_control(&self, now: Instant) -> Option<Duration> {
        crate::control_state::ControlState::user_control(self, now).map(|c| c.resumes_in)
    }
}

/// The hub's user-control trackers: one [`ControlState`] per device.
///
/// [`ControlState`]: crate::control_state::ControlState
pub fn control_factory() -> socode_emulator::hub::ControlFactory {
    Arc::new(|| Box::new(crate::control_state::ControlState::default()))
}

/// Whose call it is: the session, and the worktree its tools act on (the
/// session's `worktree_cwd`, else its `cwd`, canonicalized).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub session: i64,
    pub worktree: PathBuf,
}

/// One tool call, from the bridge's thread to the app.
pub struct Call {
    pub scope: Scope,
    pub tool: String,
    pub arguments: Value,
    /// Answers the call, once.
    pub reply: Box<dyn FnOnce(ToolOutput) + Send>,
}

/// Work for the app: given its hub, it runs a call to its end. It blocks
/// (simctl, adb, a boot), so the app runs it off the main thread.
pub type Job = Box<dyn FnOnce(&dyn EmulatorHubApi) + Send>;

type RunFn = fn(&dyn EmulatorHubApi, &Scope, &str, &Value) -> ToolOutput;

fn job_channel() -> &'static (async_channel::Sender<Job>, async_channel::Receiver<Job>) {
    static JOBS: OnceLock<(async_channel::Sender<Job>, async_channel::Receiver<Job>)> =
        OnceLock::new();
    JOBS.get_or_init(async_channel::unbounded)
}

/// Hands `job` to the app, from any thread. False only if the app stopped
/// taking work.
pub fn submit(job: Job) -> bool {
    job_channel().0.try_send(job).is_ok()
}

/// The jobs [`submit`] queued. The app takes it once at start and runs each
/// job with its hub, off the main thread, without waiting for one to end
/// before starting the next.
pub fn jobs() -> async_channel::Receiver<Job> {
    job_channel().1.clone()
}

/// The job that runs `call` with `run`. A tool that panics drops its reply
/// unanswered, which the connection reports.
fn job(run: RunFn, call: Call) -> Job {
    Box::new(move |hub| {
        let Call {
            scope,
            tool,
            arguments,
            reply,
        } = call;
        let output = catch_unwind(AssertUnwindSafe(|| run(hub, &scope, &tool, &arguments)));
        if let Ok(output) = output {
            reply(output);
        }
    })
}

/// The job that runs `call` with the tools, for callers that build a
/// [`Call`] themselves (the app's tests).
pub fn call_job(call: Call) -> Job {
    job(tools::run, call)
}

/// How long a connection waits for `tool`'s answer.
fn patience(tool: &str) -> Duration {
    contract::time_limit(tool) + GRACE
}

/// Where calls go once admitted. The app's is the job queue and the tools;
/// tests give their own.
#[derive(Clone)]
struct Engine {
    submit: Arc<dyn Fn(Job) -> bool + Send + Sync>,
    run: RunFn,
    patience: fn(&str) -> Duration,
}

impl Engine {
    fn app() -> Self {
        Engine {
            submit: Arc::new(submit),
            run: tools::run,
            patience,
        }
    }
}

fn known(tool: &str) -> bool {
    contract::ALL_TOOLS.contains(&tool)
}

struct Hub {
    endpoint: String,
    engine: Engine,
    sessions: Mutex<HashMap<i64, Issued>>,
    connections: Arc<AtomicUsize>,
    issued: AtomicU64,
}

struct Issued {
    token: String,
    scope: Scope,
    order: u64,
}

/// Frees a connection's place, however its thread ends.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Hub {
    fn listen(engine: Engine) -> Result<Arc<Hub>, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let endpoint = listener
            .local_addr()
            .map_err(|e| e.to_string())?
            .to_string();
        let hub = Arc::new(Hub {
            endpoint,
            engine,
            sessions: Mutex::new(HashMap::new()),
            connections: Arc::new(AtomicUsize::new(0)),
            issued: AtomicU64::new(0),
        });
        let owner = hub.clone();
        std::thread::Builder::new()
            .name("emulator-bridge".into())
            .spawn(move || accept(listener, owner))
            .map_err(|e| e.to_string())?;
        Ok(hub)
    }

    fn environment(
        &self,
        session: i64,
        worktree: &Path,
        executable: &Path,
    ) -> Result<HashMap<String, String>, String> {
        if !worktree.is_absolute() || worktree.parent().is_none() {
            return Err("The emulator tools need an absolute folder for the session".into());
        }
        let worktree = worktree_key(worktree);
        let scope = Scope { session, worktree };
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| "Emulator session unavailable")?;
        if !sessions.contains_key(&session) && sessions.len() >= MAX_SESSIONS {
            if let Some(oldest) = sessions
                .iter()
                .min_by_key(|(_, issued)| issued.order)
                .map(|(id, _)| *id)
            {
                sessions.remove(&oldest);
            }
        }
        let entry = sessions.entry(session).or_insert_with(|| Issued {
            token: format!(
                "{:032x}{:032x}",
                rand::random::<u128>(),
                rand::random::<u128>()
            ),
            scope: scope.clone(),
            order: self.issued.fetch_add(1, Ordering::Relaxed),
        });
        entry.scope = scope;
        Ok(HashMap::from([
            (ENV_ENDPOINT.into(), self.endpoint.clone()),
            (ENV_TOKEN.into(), entry.token.clone()),
            (ENV_SESSION.into(), session.to_string()),
            (
                ENV_EXECUTABLE.into(),
                executable.to_string_lossy().into_owned(),
            ),
        ]))
    }

    fn revoke(&self, session: i64) {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&session);
    }

    fn admit(&self, session: i64, token: &str) -> Result<Scope, String> {
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| "Emulator session unavailable")?;
        let issued = sessions
            .get(&session)
            .ok_or("Invalid emulator capability")?;
        let secret = &issued.token;
        let equal = token.len() == secret.len()
            && token
                .bytes()
                .zip(secret.bytes())
                .fold(0u8, |diff, (a, b)| diff | a ^ b)
                == 0;
        match equal {
            true => Ok(issued.scope.clone()),
            false => Err("Invalid emulator capability".into()),
        }
    }
}

/// A worktree as the hub keys it: canonical when it exists.
pub fn worktree_key(worktree: &Path) -> PathBuf {
    std::fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf())
}

fn accept(listener: TcpListener, hub: Arc<Hub>) {
    let connections = hub.connections.clone();
    let mut failures = 0u32;
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => {
                failures = 0;
                stream
            }
            Err(error) => {
                failures = failures.saturating_add(1);
                if failures == 1 || failures.is_multiple_of(100) {
                    eprintln!("emulator bridge: accepting a connection failed: {error}");
                }
                let pause = 20u64.saturating_mul(1 << failures.min(6));
                std::thread::sleep(Duration::from_millis(pause.min(1000)));
                continue;
            }
        };
        if connections.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
            connections.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let slot = Slot(connections.clone());
        let owner = hub.clone();
        let _ = std::thread::Builder::new()
            .name("emulator-bridge-call".into())
            .spawn(move || {
                let _slot = slot;
                let _ = serve(stream, &owner);
            });
    }
}

fn hub() -> Result<Arc<Hub>, String> {
    static HUB: OnceLock<Mutex<Option<Arc<Hub>>>> = OnceLock::new();
    let mut slot = HUB
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| "Emulator bridge unavailable")?;
    if let Some(hub) = &*slot {
        return Ok(hub.clone());
    }
    let hub = Hub::listen(Engine::app())?;
    *slot = Some(hub.clone());
    Ok(hub)
}

/// What a session's agent process needs to reach the bridge. `worktree` is
/// the folder the session works in; its tools act on that worktree's
/// device. Fails while the feature is off, so such sessions get no server.
pub fn environment(
    session: i64,
    worktree: &Path,
    executable: &Path,
) -> Result<HashMap<String, String>, String> {
    if !enabled() {
        return Err("The mobile emulator is turned off".into());
    }
    hub()?.environment(session, worktree, executable)
}

/// Ends a session's capability: its token opens nothing afterwards.
pub fn revoke(session: i64) {
    if let Ok(hub) = hub() {
        hub.revoke(session);
    }
}

#[derive(Deserialize)]
struct Wire {
    session: i64,
    token: String,
    tool: String,
    #[serde(default)]
    arguments: Value,
}

/// Cuts a text to `limit` bytes, on a character.
fn capped(mut text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    let total = text.len();
    let mut cut = limit;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text.push_str(&format!(
        "\n[Cut here: {} more bytes. Ask for less at a time.]",
        total - cut
    ));
    text
}

/// A tool's answer as an MCP `tools/call` result.
fn call_result(output: ToolOutput) -> Value {
    let content: Vec<Value> = output
        .content
        .into_iter()
        .map(|item| match item {
            Content::Text(text) => json!({"type":"text","text":capped(text, MAX_TEXT_BYTES)}),
            Content::Image { mime, data } if data.len() <= MAX_IMAGE_BYTES => {
                json!({"type":"image","data":data,"mimeType":mime})
            }
            Content::Image { data, .. } => json!({"type":"text","text":format!(
                "[An image of {} bytes was left out: it is too large. Take a smaller one.]",
                data.len()
            )}),
        })
        .collect();
    json!({"content": content, "isError": output.is_error})
}

/// A failure the bridge itself reports, without a code.
fn failure(text: impl Into<String>) -> Value {
    json!({"content":[{"type":"text","text":text.into()}],"isError":true})
}

/// A stream read under one deadline for all of it.
struct ByDeadline<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl Read for ByDeadline<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let left = self
            .until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::TimedOut))?;
        self.stream.set_read_timeout(Some(left))?;
        let mut stream = self.stream;
        stream.read(buffer)
    }
}

fn serve(mut stream: TcpStream, hub: &Hub) -> Result<(), String> {
    let mut line = String::new();
    let reader = ByDeadline {
        stream: &stream,
        until: Instant::now() + REQUEST_DEADLINE,
    };
    BufReader::new(reader.take((MAX_WIRE_BYTES + 1) as u64))
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let hung_up = Arc::new(AtomicBool::new(false));
    watch(&stream, &hung_up);
    let answer = catch_unwind(AssertUnwindSafe(|| answer(&line, hub, &hung_up)))
        .unwrap_or_else(|_| failure("The tool failed unexpectedly. Try something else."));
    let mut body = answer.to_string();
    if body.len() > MAX_ANSWER_BYTES {
        body = failure("The answer was too large. Ask for less at a time.").to_string();
    }
    stream
        .set_write_timeout(Some(ANSWER_DEADLINE))
        .map_err(|e| e.to_string())?;
    let written = writeln!(stream, "{body}").map_err(|e| e.to_string());
    let _ = stream.shutdown(Shutdown::Both);
    written
}

/// What one request line is answered with: an MCP `tools/call` result.
fn answer(line: &str, hub: &Hub, hung_up: &AtomicBool) -> Value {
    if line.len() > MAX_WIRE_BYTES || !line.ends_with('\n') {
        return failure("Invalid emulator request");
    }
    let Ok(wire) = serde_json::from_str::<Wire>(line) else {
        return failure("Invalid emulator request");
    };
    let scope = match hub.admit(wire.session, &wire.token) {
        Ok(scope) => scope,
        Err(error) => return failure(error),
    };
    if !known(&wire.tool) {
        return failure("Unknown emulator tool");
    }
    let patience = (hub.engine.patience)(&wire.tool);
    let (send, receive) = mpsc::sync_channel::<ToolOutput>(1);
    let call = Call {
        scope,
        tool: wire.tool,
        arguments: wire.arguments,
        reply: Box::new(move |output| {
            let _ = send.try_send(output);
        }),
    };
    if !(hub.engine.submit)(job(hub.engine.run, call)) {
        return call_result(ToolOutput::error(
            "emulator_disabled",
            "SOCode's mobile emulator is not taking work. Is the app still running?",
        ));
    }
    let until = Instant::now() + patience;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || hung_up.load(Ordering::Relaxed) {
            return call_result(ToolOutput::error(
                "emulator_timeout",
                format!(
                    "SOCode's mobile emulator did not answer within {} s. The device may be busy; try again.",
                    patience.as_secs_f32().ceil()
                ),
            ));
        }
        match receive.recv_timeout(left.min(POLL)) {
            Ok(output) => return call_result(output),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return call_result(ToolOutput::error(
                    "emulator_command_failed",
                    "The tool failed unexpectedly. Try something else.",
                ));
            }
        }
    }
}

/// Sets `hung_up` once the peer has closed its end of `stream`.
fn watch(stream: &TcpStream, hung_up: &Arc<AtomicBool>) {
    let Ok(mut watched) = stream.try_clone() else {
        return;
    };
    let hung_up = hung_up.clone();
    let _ = std::thread::Builder::new()
        .name("emulator-bridge-watch".into())
        .spawn(move || {
            let _ = watched.set_read_timeout(None);
            let mut scratch = [0u8; 256];
            while matches!(watched.read(&mut scratch), Ok(count) if count > 0) {}
            hung_up.store(true, Ordering::Relaxed);
        });
}

fn current_environment() -> HashMap<String, String> {
    ENV_KEYS
        .into_iter()
        .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
        .collect()
}

pub fn configured(environment: &HashMap<String, String>) -> bool {
    ENV_KEYS.iter().all(|key| environment.contains_key(*key))
}

/// A call the stdio server can give up on.
#[derive(Default)]
struct Cancel {
    done: AtomicBool,
    stream: Mutex<Option<TcpStream>>,
}

impl Cancel {
    fn cancel(&self) {
        self.done.store(true, Ordering::SeqCst);
        if let Some(stream) = &*self.stream.lock().unwrap_or_else(PoisonError::into_inner) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn cancelled(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    fn attach(&self, stream: &TcpStream) {
        *self.stream.lock().unwrap_or_else(PoisonError::into_inner) = stream.try_clone().ok();
        if self.cancelled() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// Sends one call to the app and waits for its answer.
fn forward(
    environment: &HashMap<String, String>,
    tool: &str,
    arguments: Value,
    cancel: &Cancel,
) -> Result<Value, String> {
    if !configured(environment) {
        return Err("The emulator tools are only available inside a SOCode session".into());
    }
    let address: SocketAddr = environment[ENV_ENDPOINT]
        .parse()
        .map_err(|_| "Invalid emulator endpoint")?;
    let session: i64 = environment[ENV_SESSION]
        .parse()
        .map_err(|_| "Invalid emulator session")?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .map_err(|_| "SOCode's emulator tools are not reachable. Is the app still running?")?;
    cancel.attach(&stream);
    let request = json!({
        "session": session, "token": environment[ENV_TOKEN], "tool": tool, "arguments": arguments,
    });
    writeln!(stream, "{request}").map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(patience(tool) + GRACE))
        .map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream.take((MAX_ANSWER_BYTES + 1) as u64))
        .read_line(&mut line)
        .map_err(|_| "SOCode did not answer in time".to_string())?;
    if cancel.cancelled() {
        return Err("The call was cancelled.".into());
    }
    if line.len() > MAX_ANSWER_BYTES || !line.ends_with('\n') {
        return Err("Invalid emulator answer".into());
    }
    let answer: Value = serde_json::from_str(&line).map_err(|_| "Invalid emulator answer")?;
    match answer["content"].is_array() {
        true => Ok(answer),
        false => Err("Invalid emulator answer".into()),
    }
}

/// Provider-specific adapters use this stdio server definition.
pub fn mcp_server(environment: &HashMap<String, String>) -> Option<Value> {
    configured(environment).then(|| {
        json!({
            "type":"stdio", "command":environment[ENV_EXECUTABLE], "args":[SUBCOMMAND]
        })
    })
}

pub fn acp_server(environment: &HashMap<String, String>) -> Option<Value> {
    let mut server = mcp_server(environment)?;
    server.as_object_mut()?.remove("type");
    server["name"] = SERVER_NAME.into();
    server["env"] = ENV_KEYS
        .into_iter()
        .map(|key| json!({"name":key,"value":environment[key]}))
        .collect::<Vec<_>>()
        .into();
    Some(server)
}

pub fn configure_codex(command: &mut std::process::Command, environment: &HashMap<String, String>) {
    if !configured(environment) {
        return;
    }
    for (key, value) in [
        ("command", json!(environment[ENV_EXECUTABLE])),
        ("args", json!([SUBCOMMAND])),
        ("env_vars", json!(ENV_KEYS)),
    ] {
        command.args(["-c", &format!("mcp_servers.{SERVER_NAME}.{key}={value}")]);
    }
}

/// The tools Claude may call without asking: all but `emulator_exec` and
/// `emulator_repair_input`.
pub fn claude_allowed_tools() -> &'static str {
    static ALLOWED: OnceLock<String> = OnceLock::new();
    ALLOWED.get_or_init(|| {
        contract::ALL_TOOLS
            .iter()
            .filter(|name| !contract::NEEDS_APPROVAL.contains(name))
            .map(|name| format!("mcp__{SERVER_NAME}__{name}"))
            .collect::<Vec<_>>()
            .join(",")
    })
}

fn mcp_answer(
    request: Value,
    environment: &HashMap<String, String>,
    cancel: &Cancel,
) -> Option<Value> {
    let id = request.get("id")?.clone();
    let result = match request["method"].as_str().unwrap_or("") {
        "initialize" => Ok(json!({
            "protocolVersion": request["params"]["protocolVersion"].as_str().unwrap_or("2024-11-05"),
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
            "instructions": INSTRUCTIONS,
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools::definitions()})),
        "tools/call" => {
            let tool = request["params"]["name"].as_str().unwrap_or("");
            let arguments = request["params"]["arguments"].clone();
            Ok(forward(environment, tool, arguments, cancel).unwrap_or_else(failure))
        }
        _ => Err(json!({"code":-32601,"message":"Method not found"})),
    };
    Some(match result {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(error) => json!({"jsonrpc":"2.0","id":id,"error":error}),
    })
}

/// The MCP server over a pair of streams: one JSON-RPC frame per line. A
/// tool call is answered on a thread of its own, so a long attach does not
/// hold up the others, and `notifications/cancelled` abandons the call it
/// names, which then gets no answer.
fn mcp_serve(
    mut input: impl BufRead,
    output: impl Write + Send,
    environment: &HashMap<String, String>,
) -> Result<(), String> {
    let output = Mutex::new(output);
    let in_flight: Mutex<HashMap<String, Arc<Cancel>>> = Mutex::new(HashMap::new());
    let write = |frame: &Value| -> Result<(), String> {
        let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
        writeln!(output, "{frame}")
            .and_then(|_| output.flush())
            .map_err(|e| e.to_string())
    };
    std::thread::scope(|scope| loop {
        let mut line = String::new();
        (&mut input)
            .take((MAX_WIRE_BYTES + 1) as u64)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if line.is_empty() {
            return Ok(());
        }
        if line.len() > MAX_WIRE_BYTES || !line.ends_with('\n') {
            return Err("Oversized or incomplete MCP frame".into());
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(_) => {
                write(
                    &json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
                )?;
                continue;
            }
        };
        match request["method"].as_str() {
            Some("notifications/cancelled") => {
                let key = request["params"]["requestId"].to_string();
                let found = in_flight
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&key)
                    .cloned();
                if let Some(cancel) = found {
                    cancel.cancel();
                }
            }
            Some("tools/call") if request.get("id").is_some() => {
                let key = request["id"].to_string();
                let cancel = Arc::new(Cancel::default());
                let crowded = {
                    let mut calls = in_flight.lock().unwrap_or_else(PoisonError::into_inner);
                    let crowded = calls.len() >= MAX_IN_FLIGHT;
                    if !crowded {
                        calls.insert(key.clone(), cancel.clone());
                    }
                    crowded
                };
                if crowded {
                    let busy =
                        failure("Too many calls are waiting at once. Let some finish first.");
                    write(&json!({"jsonrpc":"2.0","id":request["id"],"result":busy}))?;
                    continue;
                }
                let (write, in_flight) = (&write, &in_flight);
                scope.spawn(move || {
                    let response = mcp_answer(request, environment, &cancel);
                    in_flight
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&key);
                    if let (Some(response), false) = (response, cancel.cancelled()) {
                        let _ = write(&response);
                    }
                });
            }
            _ => {
                if let Some(response) = mcp_answer(request, environment, &Cancel::default()) {
                    write(&response)?;
                }
            }
        }
    })
}

/// Runs before GUI initialization. stdout carries MCP JSON-RPC frames only.
pub fn mcp_stdio() -> Result<(), String> {
    mcp_serve(
        std::io::stdin().lock(),
        std::io::stdout(),
        &current_environment(),
    )
}
