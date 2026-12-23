//! The same mid-turn wire messages used by the React provider adapters.
use super::*;
use crate::follow_up::Message;

/// How long after a finished turn Claude Code may take to start on a message
/// it has queued. It takes about a second; prompt hooks can add to that.
pub(super) const READ_GRACE: Duration = Duration::from_secs(20);
const WITHDRAW: &str = "native-withdraw-";
const MOVE: &str = "native-move-";

static STEER_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) fn turn_unavailable(message: &str) -> bool {
    matches!(
        message
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase()
            .as_str(),
        "turn is closing"
            | "turn has ended"
            | "turn is closed"
            | "no active turn"
            | "no active turn to steer"
    )
}

impl Kind {
    pub fn can_steer(self) -> bool {
        matches!(
            self,
            Self::Codex
                | Self::Claude
                | Self::Cursor
                | Self::Pi
                | Self::Omp
                | Self::Hermes
                | Self::OpenCode
        )
    }
    /// Whether the provider says when it reads a message sent mid-turn, so
    /// that the message can wait in sight, and be taken back, until then.
    pub fn confirms_reading(self) -> bool {
        self == Self::Claude
    }
}

impl Protocol {
    pub(super) fn ready(&self) -> bool {
        match self.request.kind {
            Kind::Codex => self.active_turn.is_some(),
            Kind::Claude | Kind::Pi | Kind::Omp => self.follow_up_ready,
            _ => self.acp_active_session().is_some(),
        }
    }
    pub(super) fn steer(
        &mut self,
        message: Message,
        stdin: &mut impl Write,
    ) -> Result<Vec<Event>, String> {
        if !self.request.kind.can_steer() || !self.ready() || self.done {
            return Ok(vec![Event::FollowUpRefused {
                id: message.id,
                error: "The provider is not ready for a follow-up.".into(),
            }]);
        }
        let mut request = self.request.clone();
        request.settings.attachments = message.attachments.clone();
        request.prompt = super::commands::prepare_prompt(
            request.kind,
            message.prepared_prompt.as_deref().unwrap_or(&message.text),
            &request.cwd.to_string_lossy(),
            &message.attachments,
        )?;
        // A retained message can be retried after its acknowledgement deadline.
        // Never let a late reply from that attempt acknowledge the retry.
        let wire = format!(
            "native-steer-{}-{}",
            message.id,
            STEER_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        match request.kind {
            Kind::Codex => write_json(
                stdin,
                json!({"id":wire,"method":"turn/steer","params":{"threadId":self.request.provider_id,"expectedTurnId":self.active_turn,"input":request.codex_input()}}),
            )?,
            Kind::Claude => {
                let prompt = if request.settings.effort.as_deref() == Some("ultrathink") {
                    if request.prompt.is_empty() {
                        "Ultrathink:".into()
                    } else {
                        format!("Ultrathink:\n{}", request.prompt)
                    }
                } else {
                    request.prompt.clone()
                };
                // Claude Code queues the message until its current step ends
                // and echoes it under this uuid when it reads it.
                let uuid = uuid::Uuid::new_v4().to_string();
                write_json(
                    stdin,
                    json!({"type":"user","uuid":uuid,"session_id":"","parent_tool_use_id":null,"message":{"role":"user","content":request.claude_content(&prompt)?}}),
                )?;
                self.claude_unread.insert(uuid.clone());
                self.make_way(stdin)?;
                // A Mono's outbox sends one message at a time and settles
                // each once it is handed over.
                if self.request.settings.mono.is_some() {
                    self.text_key = None;
                    return Ok(vec![Event::FollowUp(message)]);
                }
                let id = message.id.clone();
                self.steering.insert(uuid, (message, Instant::now()));
                return Ok(vec![Event::FollowUpWaiting(id)]);
            }
            Kind::Pi | Kind::Omp => {
                let mut command = json!({"id":wire,"type":"steer","message":request.prompt.trim()});
                let images = request.pi_images()?;
                if images.as_array().is_some_and(|images| !images.is_empty()) {
                    command["images"] = images;
                }
                // OMP routes slash commands through prompt even in flight.
                // A steer command would deliver the slash text as user prose.
                if request.kind == Kind::Omp && request.prompt.trim_start().starts_with('/') {
                    command["type"] = "prompt".into();
                    command["streamingBehavior"] = "steer".into();
                }
                write_json(stdin, command)?;
            }
            Kind::Cursor => {
                let params =
                    json!({"sessionId":self.acp_active_session(),"prompt":request.acp_content()?});
                // Match Cursor's adapter: retry the older notification name
                // only when writing the current one fails.
                if write_json(
                    stdin,
                    json!({"jsonrpc":"2.0","method":"session/steer","params":params}),
                )
                .is_err()
                {
                    write_json(
                        stdin,
                        json!({"jsonrpc":"2.0","method":"_session/steer","params":params}),
                    )?;
                }
                self.text_key = None;
                return Ok(vec![Event::FollowUp(message)]);
            }
            Kind::Hermes | Kind::OpenCode => write_json(
                stdin,
                json!({"jsonrpc":"2.0","id":wire,"method":"session/prompt","params":{"sessionId":self.acp_active_session(),"prompt":request.acp_content()?}}),
            )?,
            _ => unreachable!(),
        }
        self.steering.insert(wire, (message, Instant::now()));
        Ok(Vec::new())
    }
    /// Claude Code reading a queued message, or answering a withdrawal.
    pub(super) fn claude_read(&mut self, v: &Value) -> Option<Vec<Event>> {
        if let Some(uuid) = v["response"]["request_id"]
            .as_str()
            .filter(|_| v["type"] == "control_response")
            .and_then(|id| id.strip_prefix(WITHDRAW))
        {
            // Refused, it was read already, and its echo says so.
            if v["response"]["response"]["cancelled"] != true {
                return Some(Vec::new());
            }
            self.claude_unread.remove(uuid);
            let withdrawn = self.steering.remove(uuid);
            return Some(
                withdrawn
                    .map(|(message, _)| Event::FollowUpWithdrawn(message.id))
                    .into_iter()
                    .collect(),
            );
        }
        let uuid = match v["type"].as_str()? {
            "user" => v["uuid"].as_str()?,
            "command_lifecycle" if v["state"] == "started" => v["command_uuid"].as_str()?,
            _ => return None,
        };
        if !self.claude_unread.remove(uuid) {
            return None;
        }
        // Read after the turn's result, it opens another round.
        self.claude_result_seen = false;
        self.claude_resume_at = None;
        self.text_key = None;
        let read = self.steering.remove(uuid);
        Some(
            read.map(|(message, _)| Event::FollowUp(message))
                .into_iter()
                .collect(),
        )
    }
    /// Lets Claude read a waiting message now, as its terminal does: the
    /// commands and subagents its turn waits on go on in the background.
    /// (`interrupt` with `send_now` would kill them instead.)
    pub(super) fn make_way(&mut self, stdin: &mut impl Write) -> Result<(), String> {
        if self.request.kind != Kind::Claude || self.claude_unread.is_empty() {
            return Ok(());
        }
        let waited_on: Vec<String> = self
            .activities
            .claude_tasks
            .iter()
            .filter(|task| task.parent.is_none())
            .filter_map(|task| task.tool_use_id.clone())
            // A background call has its result already.
            .filter(|id| {
                self.tools
                    .get(id)
                    .is_some_and(|tool| tool.state == ToolState::Running)
            })
            .collect();
        for id in waited_on {
            if self.claude_moved.insert(id.clone()) {
                write_json(
                    stdin,
                    json!({"type":"control_request","request_id":format!("{MOVE}{id}"),
                        "request":{"subtype":"background_tasks","tool_use_id":id}}),
                )?;
            }
        }
        Ok(())
    }
    /// Asks Claude Code to give back a message it has not read.
    pub(super) fn withdraw(&mut self, id: &str, stdin: &mut impl Write) -> Result<(), String> {
        let uuid = self
            .steering
            .iter()
            .find(|(uuid, (message, _))| message.id == id && self.claude_unread.contains(*uuid))
            .map(|(uuid, _)| uuid.clone());
        uuid.map_or(Ok(()), |uuid| write_withdrawal(&uuid, stdin))
    }
    /// Withdraws every unread message without waiting for the answers: the
    /// turn is over, and the conversation still has those messages.
    pub(super) fn drop_unread(&mut self, stdin: &mut impl Write) -> Result<(), String> {
        for uuid in std::mem::take(&mut self.claude_unread) {
            write_withdrawal(&uuid, stdin)?;
        }
        Ok(())
    }
    pub(super) fn steer_response(&mut self, value: &Value) -> Option<Vec<Event>> {
        let wire = value["id"].as_str()?;
        let error = value.get("error").filter(|error| !error.is_null());
        let response = if self.request.kind.is_pi() {
            value["type"] == "response"
        } else {
            value.get("result").is_some() || error.is_some()
        };
        if !response {
            return None;
        }
        // A timed-out request can answer later. It must never be interpreted as
        // a fatal error for the unrelated turn still running.
        if wire.starts_with("native-steer-") && !self.steering.contains_key(wire) {
            return Some(Vec::new());
        }
        let (message, _) = self.steering.remove(wire)?;
        if error.is_some() || (self.request.kind.is_pi() && value["success"] != true) {
            let error = value["error"]["message"]
                .as_str()
                .or_else(|| value["error"].as_str())
                .unwrap_or("The provider could not accept this follow-up");
            let id = message.id;
            Some(vec![if turn_unavailable(error) {
                Event::FollowUpRefused {
                    id,
                    error: error.into(),
                }
            } else {
                Event::FollowUpFailed {
                    id,
                    error: error.into(),
                }
            }])
        } else {
            self.text_key = None;
            Some(vec![Event::FollowUp(message)])
        }
    }
    pub(super) fn expire_steering(&mut self) -> Vec<Event> {
        // These are acknowledgement deadlines, not turn deadlines. Codex's
        // JSON-RPC steer request deliberately waits without a response timer.
        let timeout = match self.request.kind {
            Kind::Pi | Kind::Omp => Duration::from_secs(15),
            Kind::Hermes => Duration::from_secs(20),
            Kind::OpenCode => Duration::from_secs(30),
            _ => return Vec::new(),
        };
        let expired: Vec<_> = self
            .steering
            .iter()
            .filter(|(_, (_, at))| at.elapsed() > timeout)
            .map(|(id, _)| id.clone())
            .collect();
        expired
            .into_iter()
            .filter_map(|id| self.steering.remove(&id))
            .map(|(message, _)| Event::FollowUpFailed {
                id: message.id,
                error: "Timed out waiting for the provider to accept this follow-up".into(),
            })
            .collect()
    }
}

fn write_withdrawal(uuid: &str, stdin: &mut impl Write) -> Result<(), String> {
    write_json(
        stdin,
        json!({"type":"control_request","request_id":format!("{WITHDRAW}{uuid}"),
            "request":{"subtype":"cancel_async_message","message_uuid":uuid}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn protocol(kind: Kind) -> Protocol {
        let mut p = Protocol::new(Request {
            kind,
            binary: "unused".into(),
            cwd: "/tmp".into(),
            prompt: "hello".into(),
            provider_id: Some("thread".into()),
            model: None,
            settings: Default::default(),
        });
        p.active_turn = Some("turn".into());
        p.follow_up_ready = true;
        p
    }
    #[test]
    fn codex_keeps_messages_until_ack_and_rejection_does_not_end_the_turn() {
        let mut p = protocol(Kind::Codex);
        let message = Message {
            id: "one".into(),
            text: "new direction 🙂".into(),
            ..Default::default()
        };
        let mut out = Vec::new();
        assert!(p.steer(message.clone(), &mut out).unwrap().is_empty());
        let wire: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(wire["method"], "turn/steer");
        assert_eq!(wire["params"]["expectedTurnId"], "turn");
        assert_eq!(wire["params"]["input"][0]["text"], message.text);
        let events = p
            .frame(
                json!({"id":wire["id"],"error":{"message":"turn is closing"}}),
                &mut out,
            )
            .unwrap();
        assert!(
            matches!(&events[0], Event::FollowUpRefused { id, error } if id == "one" && error == "turn is closing")
        );
        assert!(!p.done);
        out.clear();
        p.steer(message.clone(), &mut out).unwrap();
        let retry: Value = serde_json::from_slice(&out).unwrap();
        assert_ne!(retry["id"], wire["id"]);
        assert!(p
            .frame(json!({"id":wire["id"],"result":{}}), &mut out)
            .unwrap()
            .is_empty());
        assert_eq!(
            p.frame(json!({"id":retry["id"],"result":{}}), &mut out)
                .unwrap(),
            vec![Event::FollowUp(message)]
        );
    }
    #[test]
    fn invalid_steer_input_preserves_the_provider_error() {
        let mut p = protocol(Kind::Codex);
        let mut out = Vec::new();
        p.steer(
            Message {
                id: "one".into(),
                text: "hello".into(),
                ..Default::default()
            },
            &mut out,
        )
        .unwrap();
        let wire: Value = serde_json::from_slice(&out).unwrap();
        let events = p
            .frame(
                json!({"id":wire["id"], "error":{"message":"Invalid input"}}),
                &mut out,
            )
            .unwrap();
        assert!(
            matches!(&events[..], [Event::FollowUpFailed { id, error }] if id == "one" && error == "Invalid input")
        );
    }

    #[test]
    fn pi_uses_its_existing_stream_protocol() {
        for kind in [Kind::Pi, Kind::Omp] {
            let mut p = protocol(kind);
            let mut out = Vec::new();
            let message = Message {
                id: "two".into(),
                text: "follow up".into(),
                ..Default::default()
            };
            let events = p.steer(message.clone(), &mut out).unwrap();
            let wire: Value = serde_json::from_slice(&out).unwrap();
            assert_eq!(wire["type"], "steer");
            assert!(events.is_empty());
            assert_eq!(
                p.frame(
                    json!({"type":"response","id":wire["id"],"success":true}),
                    &mut out
                )
                .unwrap(),
                vec![Event::FollowUp(message)]
            );
        }
    }

    fn sent(id: &str) -> Message {
        Message {
            id: id.into(),
            text: format!("text of {id}"),
            ..Default::default()
        }
    }
    /// Steers `id` into Claude and returns the uuid it went out under.
    fn steer_claude(p: &mut Protocol, id: &str) -> String {
        let mut out = Vec::new();
        assert_eq!(
            p.steer(sent(id), &mut out).unwrap(),
            vec![Event::FollowUpWaiting(id.into())]
        );
        let wire: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(wire["type"], "user");
        assert!(wire.get("priority").is_none(), "it must not cut the turn");
        wire["uuid"].as_str().unwrap().to_owned()
    }
    fn echo(uuid: &str) -> Value {
        json!({"type":"user","isReplay":true,"uuid":uuid,"parent_tool_use_id":null,
            "message":{"role":"user","content":[{"type":"text","text":"text"}]}})
    }
    fn result() -> Value {
        json!({"type":"result","subtype":"success","is_error":false,"num_turns":1,"result":"Done"})
    }
    fn withdrawals(out: &[u8]) -> Vec<Value> {
        String::from_utf8_lossy(out)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn claude_messages_wait_until_claude_reads_them() {
        let mut p = protocol(Kind::Claude);
        let (one, two) = (steer_claude(&mut p, "one"), steer_claude(&mut p, "two"));
        let mut out = Vec::new();
        // Somebody else's message, over Remote Control, delivers nothing.
        let other = p.frame(echo("other"), &mut out).unwrap();
        assert!(!other.iter().any(|e| matches!(e, Event::FollowUp(_))));
        assert_eq!(
            p.frame(echo(&one), &mut out).unwrap(),
            vec![Event::FollowUp(sent("one"))]
        );
        // Whichever says it first; the other must not deliver it again.
        let started = json!({"type":"command_lifecycle","command_uuid":two,"state":"started"});
        assert_eq!(
            p.frame(started, &mut out).unwrap(),
            vec![Event::FollowUp(sent("two"))]
        );
        let again = p.frame(echo(&two), &mut out).unwrap();
        assert!(!again.iter().any(|e| matches!(e, Event::FollowUp(_))));
    }

    #[test]
    fn a_claude_turn_stays_open_for_a_message_read_after_its_result() {
        let mut p = protocol(Kind::Claude);
        p.claude_prompt_sent = true;
        let uuid = steer_claude(&mut p, "late");
        let mut out = Vec::new();
        let events = p.frame(result(), &mut out).unwrap();
        assert!(!p.done && !events.contains(&Event::Done));
        p.lifecycle_tick(Instant::now(), &mut out).unwrap();
        assert!(!p.done, "Claude is about to answer the message");
        p.frame(echo(&uuid), &mut out).unwrap();
        p.lifecycle_tick(Instant::now(), &mut out).unwrap();
        assert!(!p.done, "the answer is still to come");
        let events = p.frame(result(), &mut out).unwrap();
        assert!(p.done && events.contains(&Event::Done));
        assert!(out.is_empty());
    }

    #[test]
    fn a_claude_turn_stops_waiting_for_a_message_that_is_never_read() {
        let mut p = protocol(Kind::Claude);
        p.claude_prompt_sent = true;
        let uuid = steer_claude(&mut p, "lost");
        let mut out = Vec::new();
        p.frame(result(), &mut out).unwrap();
        p.claude_read_by = Some(Instant::now());
        p.lifecycle_tick(Instant::now(), &mut out).unwrap();
        assert!(p.done);
        assert_eq!(
            p.steering.len(),
            1,
            "the turn's end reports it as uncertain"
        );
        assert_eq!(withdrawals(&out)[0]["request"]["message_uuid"], uuid);
    }

    #[test]
    fn an_unread_message_moves_what_claude_waits_on_to_the_background() {
        let mut p = protocol(Kind::Claude);
        p.claude_prompt_sent = true;
        let call = |id: &str| {
            json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":format!("m-{id}"),
                "content":[{"type":"tool_use","id":id,"name":"Bash","input":{"command":"sleep 100"}}]}})
        };
        let task = |id: &str| {
            json!({"type":"system","subtype":"task_started","task_id":format!("t-{id}"),
                "tool_use_id":id,"task_type":"local_bash","description":"Sleep"})
        };
        let moved = |out: &[u8]| {
            withdrawals(out)
                .iter()
                .filter(|wire| wire["request"]["subtype"] == "background_tasks")
                .map(|wire| wire["request"]["tool_use_id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let mut out = Vec::new();
        p.frame(call("one"), &mut out).unwrap();
        p.frame(task("one"), &mut out).unwrap();
        assert!(moved(&out).is_empty(), "nobody is waiting");
        p.steer(sent("a"), &mut out).unwrap();
        assert_eq!(moved(&out), ["one"]);
        p.steer(sent("b"), &mut out).unwrap();
        assert_eq!(moved(&out), ["one"], "asked once");
        // Sent before the command became a task: it moves when it does.
        p.frame(call("two"), &mut out).unwrap();
        p.frame(task("two"), &mut out).unwrap();
        assert_eq!(moved(&out), ["one", "two"]);
        for uuid in p.claude_unread.clone() {
            p.frame(echo(&uuid), &mut out).unwrap();
        }
        p.frame(call("three"), &mut out).unwrap();
        p.frame(task("three"), &mut out).unwrap();
        assert_eq!(moved(&out), ["one", "two"], "the messages were read");
    }

    #[test]
    fn unread_claude_messages_can_be_taken_back() {
        let mut p = protocol(Kind::Claude);
        let (one, two) = (steer_claude(&mut p, "one"), steer_claude(&mut p, "two"));
        let answer = |uuid: &str, cancelled: bool| {
            json!({"type":"control_response","response":{"subtype":"success",
                "request_id":format!("{WITHDRAW}{uuid}"),"response":{"cancelled":cancelled}}})
        };
        let mut out = Vec::new();
        p.withdraw("one", &mut out).unwrap();
        let wire = withdrawals(&out);
        assert_eq!(wire[0]["request"]["subtype"], "cancel_async_message");
        assert_eq!(wire[0]["request"]["message_uuid"], one);
        assert_eq!(
            p.frame(answer(&one, true), &mut out).unwrap(),
            vec![Event::FollowUpWithdrawn("one".into())]
        );
        // Too late: Claude read it, and the echo still delivers it.
        assert!(p.frame(answer(&two, false), &mut out).unwrap().is_empty());
        assert_eq!(
            p.frame(echo(&two), &mut out).unwrap(),
            vec![Event::FollowUp(sent("two"))]
        );
    }

    #[test]
    fn stopping_claude_takes_back_unread_messages_before_the_interrupt() {
        let mut p = protocol(Kind::Claude);
        p.claude_prompt_sent = true;
        let uuid = steer_claude(&mut p, "one");
        let mut out = Vec::new();
        p.interrupt(&mut out).unwrap();
        let wire = withdrawals(&out);
        assert_eq!(wire[0]["request"]["message_uuid"], uuid);
        assert_eq!(wire[1]["request"]["subtype"], "interrupt");
    }

    #[cfg(unix)]
    #[test]
    fn running_process_waits_for_turn_readiness_and_streams_after_steering() {
        run_steer_process(true);
    }

    #[cfg(unix)]
    #[test]
    fn written_steer_without_a_receipt_is_uncertain_at_completion() {
        run_steer_process(false);
    }

    #[cfg(unix)]
    fn run_steer_process(acknowledge: bool) {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let binary = temp.path().join("provider");
        if acknowledge {
            std::fs::write(temp.path().join("acknowledge"), "").unwrap();
        }
        std::fs::write(&binary, r##"#!/usr/bin/env python3
import json, sys

def send(value):
    print(json.dumps(value), flush=True)

for line in sys.stdin:
    frame = json.loads(line)
    method = frame.get('method')
    if method == 'initialize':
        send({'id': frame['id'], 'result': {}})
    elif method == 'thread/start':
        send({'id': frame['id'], 'result': {'thread': {'id': 'thread'}}})
    elif method == 'turn/start':
        send({'id': frame['id'], 'result': {'turn': {'id': 'turn'}}})
        send({'method': 'item/agentMessage/delta', 'params': {'itemId': 'before', 'delta': 'Before'}})
    elif method == 'turn/steer':
        from pathlib import Path
        if Path('acknowledge').exists():
            send({'id': frame['id'], 'result': {}})
        send({'method': 'item/agentMessage/delta', 'params': {'itemId': 'after', 'delta': 'After'}})
        send({'method': 'turn/completed', 'params': {'turn': {'status': 'completed'}}})
"##).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (controls, receive) = mpsc::channel();
        let mut delivered = false;
        let mut uncertain = false;
        let mut output = String::new();
        run_with_controls(
            Request {
                kind: Kind::Codex,
                binary,
                cwd: temp.path().into(),
                prompt: "hello".into(),
                provider_id: None,
                model: None,
                settings: Default::default(),
            },
            Arc::new(AtomicBool::new(false)),
            Some(receive),
            |events| {
                for event in events {
                    match event {
                        Event::Ready => controls
                            .send(Control {
                                id: "test".into(),
                                decision: Decision::Steer(Message {
                                    id: "test".into(),
                                    text: "new direction".into(),
                                    ..Default::default()
                                }),
                            })
                            .unwrap(),
                        Event::FollowUp(message) => {
                            assert_eq!(message.id, "test");
                            delivered = true;
                        }
                        Event::FollowUpFailed { id, .. } if id == "test" => uncertain = true,
                        Event::Text(text) => {
                            if acknowledge && text == "After" {
                                assert!(
                                    delivered,
                                    "the accepted user message must precede its response"
                                );
                            }
                            output.push_str(&text);
                        }
                        _ => {}
                    }
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(delivered, acknowledge);
        assert_eq!(uncertain, !acknowledge);
        assert_eq!(output, "BeforeAfter");
    }
}
