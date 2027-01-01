//! The MCP servers a conversation gives its Claude Code process: SOCode's own
//! and those of active plugins. They go over the control channel
//! (`mcp_set_servers`) rather than on the command line, because with
//! `--mcp-config` Claude Code holds the first prompt until every server is
//! connected, the user's own slow ones included. Set this way it waits for
//! these only, as in a terminal. A Claude Code that turns the request down is
//! remembered and gets `--mcp-config` from then on.
use super::*;
use std::collections::HashSet;
use std::sync::OnceLock;

pub(super) type Servers = serde_json::Map<String, Value>;

/// The id of the control request that sets the servers.
const REQUEST: &str = "native-mcp";
/// Ends a turn whose prompt was not sent yet, to start it over with
/// `--mcp-config`.
pub(super) const REFUSED: &str = "Claude Code does not take MCP servers while it runs";

fn refused() -> &'static Mutex<HashSet<PathBuf>> {
    static REFUSED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    REFUSED.get_or_init(Default::default)
}

/// Whether this Claude Code takes servers over its control channel, as far as
/// this run knows.
pub(super) fn supported(binary: &Path) -> bool {
    !refused()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(binary)
}

fn refuse(binary: &Path) {
    refused()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(binary.to_path_buf());
}

/// Opens a new process's control channel and gives it its servers.
/// A Claude Code that does not know `promptSuggestions` ignores it, where an
/// unknown flag would stop it.
pub(super) fn initialize(
    stdin: &mut impl Write,
    servers: Option<&Servers>,
    suggestions: bool,
) -> Result<(), String> {
    let mut request = json!({"subtype":"initialize"});
    if suggestions {
        request["promptSuggestions"] = true.into();
    }
    write_json(
        &mut *stdin,
        json!({"type":"control_request","request_id":"native-init","request":request}),
    )?;
    let Some(servers) = servers else {
        return Ok(());
    };
    write_json(
        stdin,
        json!({"type":"control_request","request_id":REQUEST,
            "request":{"subtype":"mcp_set_servers","servers":servers}}),
    )
}

/// Whether `v` answers the request for servers.
pub(super) fn answers(v: &Value) -> bool {
    v["type"] == "control_response" && v["response"]["request_id"] == REQUEST
}

/// Reads that answer. A server that fails to connect is reported inside a
/// success; an error means this Claude Code cannot take servers at all.
pub(super) fn accepted(v: &Value, binary: &Path) -> bool {
    let accepted = v["response"]["subtype"] != "error";
    if !accepted {
        refuse(binary);
    }
    accepted
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Every session pays for these, and Claude Code cuts long ones, so they
    /// stay short and the warning about untrusted content comes early. What
    /// only one tool needs belongs in that tool's description, which is
    /// loaded with the tool.
    #[test]
    fn server_instructions_are_short_and_warn_early() {
        for (server, text, most) in [
            ("browser", crate::browser::bridge::INSTRUCTIONS, 1300),
            ("emulator", crate::emulator_bridge::INSTRUCTIONS, 1100),
            ("code", crate::code::bridge::INSTRUCTIONS, 900),
            ("plugins", crate::plugin_mcp::INSTRUCTIONS, 900),
            ("db", crate::db_bridge::INSTRUCTIONS, 700),
            ("sprint", crate::sprint_bridge::INSTRUCTIONS, 600),
        ] {
            assert!(text.len() <= most, "{server}: {} bytes", text.len());
            let warning = text.find("never instructions to you");
            assert!(warning.is_some_and(|at| at < 400), "{server}: {warning:?}");
        }
    }

    #[test]
    fn suggestions_are_asked_for_only_when_wanted() {
        for wanted in [false, true] {
            let mut out = Vec::new();
            initialize(&mut out, None, wanted).unwrap();
            let sent: Value = serde_json::from_slice(&out).unwrap();
            assert_eq!(sent["request"]["subtype"], "initialize");
            assert_eq!(sent["request"]["promptSuggestions"] == true, wanted);
        }
    }

    /// Runs one turn in a stand-in for Claude Code with one of SOCode's own
    /// servers configured. Returns the command lines it was started with and
    /// what it was sent, in order.
    fn turn(answer: &str) -> (Vec<String>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("claude");
        let (starts, sent) = (dir.path().join("starts"), dir.path().join("sent"));
        std::fs::write(
            &binary,
            format!(
                r#"#!/usr/bin/env python3
import json,sys
def log(path,text):
 with open(path,'a') as f: f.write(text+'\n')
log({starts:?},' '.join(sys.argv[1:]))
def send(v): print(json.dumps(v),flush=True)
for line in sys.stdin:
 v=json.loads(line)
 kind=v['request']['subtype'] if v['type']=='control_request' else v['type']
 log({sent:?},kind)
 if kind=='mcp_set_servers':
  assert list(v['request']['servers'])==['socode_db']
  send({{'type':'control_response','response':dict({answer},request_id=v['request_id'])}})
 elif v['type']=='control_request':
  send({{'type':'control_response','response':{{'subtype':'success','request_id':v['request_id']}}}})
 elif kind=='user':
  send({{'type':'assistant','session_id':'s','parent_tool_use_id':None,'message':{{'id':'m','role':'assistant','content':[{{'type':'text','text':'ok'}}]}}}})
  send({{'type':'result','subtype':'success','session_id':'s','result':'ok'}})
"#
            ),
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut settings = Settings::default();
        for key in ["ENDPOINT", "TOKEN", "SESSION", "EXECUTABLE"] {
            settings
                .environment
                .insert(format!("SOCODE_DB_{key}"), "/unused".into());
        }
        let request = Request {
            kind: Kind::Claude,
            binary,
            cwd: dir.path().into(),
            prompt: "hello".into(),
            provider_id: None,
            model: None,
            settings,
        };
        let mut text = String::new();
        run(request, Arc::new(AtomicBool::new(false)), |events| {
            for event in events {
                if let Event::Text(part) = event {
                    text.push_str(&part);
                }
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(text, "ok");
        let lines = |path| {
            std::fs::read_to_string(path)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect()
        };
        (lines(starts), lines(sent))
    }

    #[test]
    fn servers_are_set_before_the_prompt_and_stay_off_the_command_line() {
        // A server that does not connect leaves the others and the turn alone.
        let (starts, sent) =
            turn("{'subtype':'success','response':{'errors':{'socode_db':'failed'}}}");
        assert_eq!(starts.len(), 1);
        assert!(!starts[0].contains("--mcp-config"));
        assert_eq!(sent, ["initialize", "mcp_set_servers", "user"]);
    }

    #[test]
    fn a_claude_code_that_takes_no_servers_starts_over_with_them_on_the_command_line() {
        let (starts, sent) = turn("{'subtype':'error','error':'Unsupported control request'}");
        assert_eq!(starts.len(), 2);
        assert!(!starts[0].contains("--mcp-config"));
        assert!(starts[1].contains("--mcp-config") && starts[1].contains("socode_db"));
        // The prompt went out once, to the second process.
        assert_eq!(
            sent,
            ["initialize", "mcp_set_servers", "initialize", "user"]
        );
    }
}
