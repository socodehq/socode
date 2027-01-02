//! The shell's half of the plugin `agents.*` methods (`plugin_api::agents`,
//! docs/native/plugins/host-api.md §3): a project's sessions, starting one
//! with a prompt the way the app access bridge's `sessions.start` does,
//! sending a prompt to one the way its `sessions.send` does, stopping,
//! archiving and opening one (`agent:control`; `agent:open` is enough to
//! open one), one-off questions to a model
//! (`agents.ask`), token use and plan limits (`agents.usage` and
//! `agents.limits`, in `plugin_usage`), and the `agent.statusChanged` and
//! `agent.turnFinished` events. Plugins see sessions, their metadata and status; a
//! conversation's messages only through `agents.transcript`
//! (`agent:transcripts`) and a turn's last reply through
//! `agent.turnFinished`. Session ids reach plugins as strings.

use super::*;
use crate::plugin_api::Request;
use serde_json::{Value, json};
use socode_core::app_access as app;
use socode_core::files::path_key;
use socode_core::plugins::socode_plugins::capabilities::Kind as CapabilityKind;
use socode_core::plugins::socode_plugins::protocol::ErrorCode;

/// The longest prompt a plugin may launch a session with, send or ask, in
/// bytes.
const MAX_PROMPT: usize = 32 * 1024;
/// `agents.ask`: the longest `system`, in bytes.
const MAX_SYSTEM: usize = 8 * 1024;
/// `agents.ask`: the longest answer given, in bytes; the rest is cut.
const ASK_TEXT: usize = 256 * 1024;
/// `agents.ask`: how long a model may take to answer.
const ASK_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);
/// The longest title a plugin may give a session, in characters.
const MAX_TITLE: usize = 160;
/// `agents.transcript`: messages by default and at most.
const TRANSCRIPT_DEFAULT: usize = 50;
const TRANSCRIPT_MAX: usize = 500;
/// The longest text (a message, a tool's input or output, a turn's reply) a
/// transcript or `agent.turnFinished` gives, in bytes; longer ones are cut
/// and say so.
const TRANSCRIPT_TEXT: usize = 32 * 1024;
const TURN_FINISHED: &str = "agent.turnFinished";

/// The status each session last reported to plugins.
#[derive(Default)]
struct Statuses(HashMap<i64, &'static str>);
impl gpui::Global for Statuses {}

/// For `agent.turnFinished`: the submission generation of the turn each
/// session was last seen running.
#[derive(Default)]
struct Turns(HashMap<i64, u64>);
impl gpui::Global for Turns {}

type Failure = (ErrorCode, String);

fn action_failed(error: String) -> Failure {
    (ErrorCode::ActionFailed, error)
}

impl Shell {
    /// Serves the `agents.*` methods `plugin_api::agents` hands the shell.
    pub(crate) fn plugin_agents_call(
        &mut self,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request.method.as_str() {
            "agents.sessions" => self.plugin_sessions(request, cx),
            "agents.launch" => self.plugin_launch(request, cx),
            "agents.send" => self.plugin_send(request, cx),
            "agents.transcript" => self.plugin_transcript(request, cx),
            "agents.stop" | "agents.archive" | "agents.focus" => {
                self.plugin_control(request, window, cx)
            }
            "agents.ask" => self.plugin_ask(request, cx),
            "agents.usage" => self.plugin_usage(request, cx),
            "agents.limits" => {
                let project = self.workspace.project.clone();
                super::plugin_usage::limits(request, &project, cx)
            }
            _ => request.unknown(),
        }
    }

    /// The project a call is about: `project` when given (a project open in
    /// the app), else the focused one.
    fn plugin_project(&self, params: &Value) -> Result<String, Failure> {
        match params.get("project") {
            None | Some(Value::Null) if !self.workspace.project.is_empty() => {
                Ok(self.workspace.project.clone())
            }
            None | Some(Value::Null) => Err((ErrorCode::NotFound, "No project is open".into())),
            Some(Value::String(path)) => {
                let key = path_key(path);
                self.workspace
                    .projects
                    .iter()
                    .find(|project| path_key(project) == key)
                    .cloned()
                    .ok_or_else(|| {
                        (
                            ErrorCode::NotFound,
                            format!("\"{path}\" is not a project in SOCode"),
                        )
                    })
            }
            Some(_) => Err((
                ErrorCode::InvalidParams,
                "\"project\" must be a string".into(),
            )),
        }
    }

    /// The provider a call asks for (`provider`), else the user's default for
    /// the project, with the model the user chose for it.
    fn plugin_provider_choice(
        &self,
        params: &Value,
        project: &str,
    ) -> Result<super::new_chat_choice::NewChatChoice, Failure> {
        match params.get("provider") {
            None | Some(Value::Null) => Ok(self.new_chat_choice(project)),
            Some(Value::String(id)) => {
                let kind = Kind::parse(id).ok_or_else(|| {
                    (
                        ErrorCode::InvalidParams,
                        format!("Unknown provider \"{id}\"; agents.providers lists them"),
                    )
                })?;
                Ok(super::new_chat_choice::NewChatChoice::explicit(
                    &self.workspace.preferences,
                    project,
                    kind,
                ))
            }
            Some(_) => Err((
                ErrorCode::InvalidParams,
                "\"provider\" must be a string".to_owned(),
            )),
        }
    }

    /// Whether plugins see a session: those the app access bridge lists
    /// (not Monos' hidden chats, not orchestration workers).
    fn plugin_visible(&self, id: i64, cx: &App) -> bool {
        (self.sessions.contains_key(&id) || self.session_summaries.contains_key(&id))
            && !self.orchestration_worker(id)
            && !self
                .monos
                .as_ref()
                .is_some_and(|monos| monos.read(cx).hidden_session(id))
    }

    /// Whether a plugin may act on a session (send, stop, archive, open):
    /// one it sees that is the user's, not a Mono's.
    fn plugin_controllable(&self, id: i64, cx: &App) -> bool {
        self.plugin_visible(id, cx)
            && !self
                .monos
                .as_ref()
                .is_some_and(|monos| monos.read(cx).is_mono_session(id))
    }

    /// Whether the user turned the plugin off in the session's project: its
    /// sessions are then no more there for it than in a list of all projects.
    fn plugin_off_for(&self, key: &str, id: i64, cx: &App) -> bool {
        socode_core::plugin_scope::is_off(key, &self.session_metadata(id, cx).summary.cwd)
    }

    /// The conversation a plugin's `AgentView` shows (one a plugin may act
    /// on), made live if only its summary is. `None` otherwise.
    pub(crate) fn plugin_view_session(
        &mut self,
        id: i64,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Conversation>> {
        if !self.plugin_controllable(id, cx) {
            return None;
        }
        self.ensure_session(id, cx)
    }

    /// A session's status as plugins see it. The caller checked that the
    /// session exists.
    fn plugin_status(&self, id: i64, cx: &App) -> &'static str {
        let metadata = self.session_metadata(id, cx);
        if metadata.summary.archived {
            "archived"
        } else if metadata.needs_approval() {
            "waiting"
        } else if metadata.responding() {
            "running"
        } else {
            "idle"
        }
    }

    /// The checkout a session works in: its worktree, else the project.
    fn plugin_checkout(&self, id: i64, cwd: &str, cx: &App) -> String {
        self.sessions
            .get(&id)
            .and_then(|view| view.read(cx).settings.worktree_cwd.clone())
            .or_else(|| self.session_worktrees.get(&id).cloned().flatten())
            .unwrap_or_else(|| cwd.to_owned())
    }

    /// `agents.sessions`: the sessions of one project or, with `all`, those
    /// of every project the plugin is on in, without the archived ones.
    fn plugin_sessions(&mut self, request: Request, cx: &mut Context<Self>) {
        let cx: &App = cx;
        let listed = match all_projects(&request.params) {
            Ok(true) => Ok(None),
            Ok(false) => self
                .plugin_project(&request.params)
                .map(|project| Some(path_key(&project))),
            Err(failure) => Err(failure),
        };
        let only = match listed {
            Ok(only) => only,
            Err((code, message)) => return request.fail(code, message),
        };
        let sessions: Vec<Value> = self
            .order
            .iter()
            .copied()
            .filter(|&id| self.plugin_visible(id, cx))
            .filter_map(|id| {
                let metadata = self.session_metadata(id, cx);
                let cwd = &metadata.summary.cwd;
                let wanted = !socode_core::plugin_scope::is_off(&request.key, cwd)
                    && match &only {
                        Some(key) => path_key(cwd) == *key,
                        None => !metadata.summary.archived,
                    };
                if !wanted {
                    return None;
                }
                Some(json!({
                    "id": id.to_string(),
                    "title": metadata.display_title(),
                    "provider": metadata.summary.provider,
                    "status": self.plugin_status(id, cx),
                    "project": cwd,
                    "checkout": self.plugin_checkout(id, cwd, cx),
                    "updatedAt": metadata.summary.updated_at,
                }))
            })
            .collect();
        request.ok(json!({ "sessions": sessions }));
    }

    /// Starts a session with the user's defaults for the project (or the
    /// given provider), its prompt saved as a draft first and then sent, as
    /// the app access bridge's `sessions.start` does. The session shows up in
    /// the sidebar as usual and, unless `background`, opens. The plugin is
    /// recorded as the session's origin (`plugin-launch:<id>`). A plugin may
    /// lower the session's access to read-only but never raise it, and makes
    /// a new worktree only holding `workspace:worktrees` too.
    fn plugin_launch(&mut self, request: Request, cx: &mut Context<Self>) {
        let params = &request.params;
        let may_make_worktrees = request.has(CapabilityKind::WorkspaceWorktrees);
        let parsed = (|| {
            let prompt = plugin_prompt(params)?;
            let options = launch_options(params, may_make_worktrees)?;
            let project = self.plugin_project(params)?;
            let choice = self.plugin_provider_choice(params, &project)?;
            Ok::<_, Failure>((prompt, options, project, choice))
        })();
        let (prompt, options, project, choice) = match parsed {
            Ok(parsed) => parsed,
            Err((code, message)) => return request.fail(code, message),
        };
        let kind = choice.kind;
        let account = selected_account(kind, &project, cx);
        let defaults = super::session_loading::NewSessionDefaults::read(choice, &project, cx);
        let store = self.store.clone();
        let plugin = request.key.clone();
        let background = options.background;
        let work = cx.background_executor().spawn(async move {
            // The model list may ask the provider's CLI; checked before
            // anything is made.
            let model = match &options.model {
                Some(model) => Some(plugin_model(kind, &account, model)?),
                None => None,
            };
            let (mut summary, mut settings) = defaults
                .create(&*locked(&store).map_err(action_failed)?, &project, None)
                .map_err(action_failed)?;
            // Worktree checks and creation run Git; the store is not held
            // meanwhile.
            if let Err(error) = app::launch_checkout(
                &options.checkout,
                &project,
                summary.id,
                &prompt,
                &store,
                &mut settings,
            ) {
                let _ = locked(&store).map_err(action_failed)?.delete(summary.id);
                return Err(action_failed(error));
            }
            if let Some(model) = model
                && settings.model.as_deref() != Some(model.as_str())
            {
                // Another model's settings do not carry over, as in
                // `app::launch_settings`.
                settings.model = Some(model);
                settings.effort = None;
                settings.model_settings.clear();
                settings.fast = false;
                settings.thinking = None;
                settings.service_tier = None;
            }
            if options.read_only {
                settings.access = socode_core::agent::AccessMode::ReadOnly;
            }
            settings.plan = options.plan;
            settings.revision = 0;
            let title = options
                .title
                .clone()
                .unwrap_or_else(|| prompt.chars().take(MAX_TITLE).collect());
            let db = locked(&store).map_err(action_failed)?;
            let saved = (|| -> Result<(), String> {
                db.title(summary.id, &title)?;
                db.configure_agent(summary.id, &summary.provider, &settings)?;
                db.save_setting(&format!("plugin-launch:{}", summary.id), &plugin)?;
                db.prepare_app_prompt(
                    summary.id,
                    &format!("plugin:{plugin}:{}", summary.id),
                    &prompt,
                )?;
                Ok(())
            })();
            saved.map_err(action_failed)?;
            summary.title = title;
            summary.has_messages = true;
            Ok::<_, Failure>((summary, settings))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Err((code, message)) => request.fail(code, message),
                Ok((summary, settings)) => {
                    let id = summary.id;
                    this.draft_sessions.insert(id);
                    this.sidebar_hidden_sessions.remove(&id);
                    if settings.worktree_cwd.is_some() {
                        this.invalidate_rail_worktrees(cx);
                    }
                    this.session_worktrees
                        .insert(id, settings.worktree_cwd.clone());
                    this.add(summary, cx);
                    this.order.retain(|other| *other != id);
                    this.order.insert(0, id);
                    if let Some(view) = this.sessions.get(&id) {
                        view.update(cx, |view, cx| view.install_app_launch(settings, true, cx));
                    }
                    this.app_place_launch(id, None, !background, window, cx);
                    this.invalidate_chrome(cx);
                    cx.notify();
                    request.ok(json!({ "session": id.to_string() }));
                }
            });
        })
        .detach();
    }

    /// Sends a prompt to an idle session of the user's (not a Mono's), as
    /// the app access bridge's `sessions.send` does; a session whose history
    /// is not loaded yet sends it once loaded.
    fn plugin_send(&mut self, request: Request, cx: &mut Context<Self>) {
        let id = match session_param(&request.params) {
            Ok(id) => id,
            Err((code, message)) => return request.fail(code, message),
        };
        let prompt = match plugin_prompt(&request.params) {
            Ok(prompt) => prompt,
            Err((code, message)) => return request.fail(code, message),
        };
        if !self.plugin_controllable(id, cx) || self.plugin_off_for(&request.key, id, cx) {
            return request.fail(ErrorCode::NotFound, format!("No session {id}"));
        }
        if self.session_metadata(id, cx).summary.archived {
            return request.fail(ErrorCode::NotPermitted, "The session is archived");
        }
        let Some(view) = self.ensure_session(id, cx) else {
            return request.fail(ErrorCode::NotFound, format!("No session {id}"));
        };
        if view.read(cx).has_saved_draft() {
            return request.fail(
                ErrorCode::Conflict,
                "The session has an unsent draft; it was kept",
            );
        }
        view.update(cx, |view, cx| view.load(cx));
        let sent = if view.read(cx).ready_for_external(cx) {
            view.update(cx, |view, cx| {
                view.install_transfer(view.settings.clone(), Some(prompt), cx)
            });
            Ok(())
        } else {
            // Still loading: sent once its history is in.
            view.update(cx, |view, cx| view.mono_external_send(prompt, false, cx))
        };
        match sent {
            Ok(()) => request.ok(json!({})),
            Err(error) => request.fail(ErrorCode::Conflict, error),
        }
    }

    /// `agents.stop`, `agents.archive` and `agents.focus` on a session of
    /// the user's, as the app access bridge's `sessions.stop` and
    /// `sessions.archive` do and as a click on it in the sidebar opens it.
    /// Stopping also pauses its queued follow-ups; archiving stops it first.
    fn plugin_control(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let id = match session_param(&request.params) {
            Ok(id) => id,
            Err((code, message)) => return request.fail(code, message),
        };
        if !self.plugin_controllable(id, cx) || self.plugin_off_for(&request.key, id, cx) {
            return request.fail(ErrorCode::NotFound, format!("No session {id}"));
        }
        if request.method == "agents.focus" {
            self.open(id, window, cx);
            self.persist(cx);
            cx.notify();
            return request.ok(json!({}));
        }
        let archive = request.method == "agents.archive";
        if archive && self.session_metadata(id, cx).summary.archived {
            return request.ok(json!({}));
        }
        let Some(view) = self.ensure_session(id, cx) else {
            return request.fail(ErrorCode::NotFound, format!("No session {id}"));
        };
        view.update(cx, |view, cx| view.stop_app_session(cx));
        if !archive {
            return request.ok(json!({}));
        }
        let store = self.store.clone();
        let work = cx
            .background_executor()
            .spawn(async move { locked(&store)?.set_archived(id, true) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(()) => {
                    this.show_archived(id, window, cx);
                    this.invalidate_chrome(cx);
                    cx.notify();
                    request.ok(json!({}));
                }
                Err(error) => request.fail(ErrorCode::ActionFailed, error),
            });
        })
        .detach();
    }

    /// `agents.ask`: one question to a model with no conversation, no tools
    /// and nothing saved, through the text-only runs SOCode makes titles
    /// with (`provider::run_text`). The user's default provider and account
    /// for the focused project answer unless `provider` names another; the
    /// run is cancelled after [`ASK_DEADLINE`].
    fn plugin_ask(&mut self, request: Request, cx: &mut Context<Self>) {
        let params = &request.params;
        let cwd = self.workspace.project.clone();
        let parsed = (|| {
            let prompt = plugin_prompt(params)?;
            let system = ask_system(params)?;
            let model = optional_string(params, "model", 512)?;
            let choice = self.plugin_provider_choice(params, &cwd)?;
            if !socode_core::session_title::supports(choice.kind) {
                let able: Vec<&str> = Kind::ALL
                    .into_iter()
                    .filter(|kind| socode_core::session_title::supports(*kind))
                    .map(Kind::label)
                    .collect();
                return Err((
                    ErrorCode::NotPermitted,
                    format!(
                        "{} cannot answer one-off questions; these can: {}",
                        choice.kind.label(),
                        able.join(", ")
                    ),
                ));
            }
            Ok::<_, Failure>((ask_prompt(system.as_deref(), &prompt), model, choice))
        })();
        let (prompt, requested, choice) = match parsed {
            Ok(parsed) => parsed,
            Err((code, message)) => return request.fail(code, message),
        };
        let kind = choice.kind;
        let account = selected_account(kind, &cwd, cx);
        // A question asked outside any project runs in the home folder.
        let dir = if cwd.is_empty() {
            std::env::var_os("HOME").map(std::path::PathBuf::from)
        } else {
            Some(std::path::PathBuf::from(&cwd))
        };
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let executor = cx.background_executor().clone();
        {
            let (cancel, done, timed_out, timer) = (
                cancel.clone(),
                done.clone(),
                timed_out.clone(),
                executor.clone(),
            );
            executor
                .spawn(async move {
                    timer.timer(ASK_DEADLINE).await;
                    if !done.load(std::sync::atomic::Ordering::SeqCst) {
                        timed_out.store(true, std::sync::atomic::Ordering::SeqCst);
                        cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                })
                .detach();
        }
        executor
            .spawn(async move {
                let result = (|| {
                    let model = match requested {
                        Some(model) => Some(plugin_model(kind, &account, &model)?),
                        None => choice.model,
                    };
                    let binary = socode_core::provider::resolve(kind)
                        .ok_or_else(|| (ErrorCode::Unavailable, kind.unavailable_hint()))?;
                    let cwd = dir.ok_or_else(|| {
                        (
                            ErrorCode::Unavailable,
                            "No folder to run the question in".to_owned(),
                        )
                    })?;
                    let text = socode_core::provider::run_text_cut(
                        socode_core::provider::Request {
                            kind,
                            binary,
                            cwd,
                            prompt,
                            provider_id: None,
                            model: model.clone(),
                            settings: socode_core::agent::Settings {
                                account,
                                ..Default::default()
                            },
                        },
                        cancel,
                        ASK_TEXT,
                    )
                    .map_err(action_failed)?;
                    Ok::<_, Failure>((text, model))
                })();
                done.store(true, std::sync::atomic::Ordering::SeqCst);
                if timed_out.load(std::sync::atomic::Ordering::SeqCst) {
                    return request.fail(
                        ErrorCode::Timeout,
                        format!(
                            "{} did not answer within {} s",
                            kind.label(),
                            ASK_DEADLINE.as_secs()
                        ),
                    );
                }
                match result {
                    Ok((text, model)) => {
                        let mut answer = json!({ "text": text, "provider": kind.id() });
                        if let Some(model) = model {
                            answer["model"] = json!(model);
                        }
                        request.ok(answer);
                    }
                    Err((code, message)) => request.fail(code, message),
                }
            })
            .detach();
    }

    /// The newest messages of a session plugins see, as saved: user,
    /// assistant and tool messages (thinking and the app's own rows left
    /// out), read off the main thread.
    fn plugin_transcript(&mut self, request: Request, cx: &mut Context<Self>) {
        let id = match session_param(&request.params) {
            Ok(id) => id,
            Err((code, message)) => return request.fail(code, message),
        };
        let limit = match request.params.get("limit") {
            None | Some(Value::Null) => TRANSCRIPT_DEFAULT,
            Some(value) => match value.as_u64().filter(|n| *n >= 1) {
                Some(n) => (n as usize).min(TRANSCRIPT_MAX),
                None => {
                    return request.fail(
                        ErrorCode::InvalidParams,
                        "\"limit\" must be a whole number from 1",
                    );
                }
            },
        };
        if !self.plugin_visible(id, cx) || self.plugin_off_for(&request.key, id, cx) {
            return request.fail(ErrorCode::NotFound, format!("No session {id}"));
        }
        let store = self.store.clone();
        cx.background_executor()
            .spawn(async move {
                let loaded = locked(&store).and_then(|db| db.load(id));
                match loaded {
                    Ok(transcript) => request.ok(json!({
                        "session": id.to_string(),
                        "messages": transcript_messages(&transcript.rows, limit),
                    })),
                    Err(error) => request.fail(ErrorCode::ActionFailed, error),
                }
            })
            .detach();
    }

    /// `agents.usage`: the tokens a session plugins see used, summed off the
    /// main thread (`plugin_usage`).
    fn plugin_usage(&mut self, request: Request, cx: &mut Context<Self>) {
        let id = match session_param(&request.params) {
            Ok(id) => id,
            Err((code, message)) => return request.fail(code, message),
        };
        if !self.plugin_visible(id, cx) || self.plugin_off_for(&request.key, id, cx) {
            return request.fail(ErrorCode::NotFound, format!("No session {id}"));
        }
        let provider = self.session_metadata(id, cx).summary.provider.clone();
        super::plugin_usage::usage(request, id, provider, self.store.clone(), cx);
    }

    /// Tells plugins when a session's status changes (`agent.statusChanged`)
    /// and when one of its turns finished (`agent.turnFinished`). Called
    /// whenever the shell refreshes a session's mark; the first look at a
    /// session reports only a status other than idle.
    pub(super) fn plugin_agent_status(&mut self, id: i64, cx: &mut Context<Self>) {
        if !self.plugin_visible(id, cx) {
            return;
        }
        self.plugin_turn_finished(id, cx);
        let status = self.plugin_status(id, cx);
        let previous = cx.default_global::<Statuses>().0.insert(id, status);
        if previous == Some(status) || (previous.is_none() && status == "idle") {
            return;
        }
        let cwd = self.session_metadata(id, cx).summary.cwd.clone();
        cx.defer(move |cx| {
            crate::plugin_workers::emit_at(
                "agent.statusChanged",
                json!({ "session": id.to_string(), "status": status }),
                Some(&cwd),
                cx,
            );
        });
    }

    /// `agent.turnFinished`, once per turn: a turn seen running that no
    /// longer responds, or one the next turn (a queued follow-up, which
    /// starts only after a turn that went well) replaced between two looks.
    /// While no plugin subscribes nothing is tracked or read.
    fn plugin_turn_finished(&mut self, id: i64, cx: &mut Context<Self>) {
        if !crate::plugin_workers::subscribes(TURN_FINISHED, cx) {
            if cx
                .try_global::<Turns>()
                .is_some_and(|turns| !turns.0.is_empty())
            {
                cx.global_mut::<Turns>().0.clear();
            }
            return;
        }
        let Some(view) = self.sessions.get(&id).cloned() else {
            return;
        };
        let (responding, busy, generation) = {
            let chat = view.read(cx);
            (chat.responding(), chat.busy, chat.submission_generation)
        };
        let turns = &mut cx.default_global::<Turns>().0;
        let (seen, finished) = turn_finished(turns.get(&id).copied(), responding, busy, generation);
        match seen {
            Some(generation) => turns.insert(id, generation),
            None => turns.remove(&id),
        };
        let Some(finished) = finished else {
            return;
        };
        let chat = view.read(cx);
        let (outcome, error) = match finished {
            Finished::Replaced => ("done", None),
            Finished::Ended if chat.notification_was_cancelled() => ("stopped", None),
            Finished::Ended => match chat.turn_error() {
                Some(error) => ("failed", Some(cut(error))),
                None => ("done", None),
            },
        };
        let back = usize::from(finished == Finished::Replaced);
        let text = last_reply(chat.transcript.read(cx).rows(), back);
        let mut payload = json!({
            "session": id.to_string(),
            "outcome": outcome,
            "text": text,
        });
        if let Some(error) = error {
            payload["error"] = json!(error);
        }
        let cwd = self.session_metadata(id, cx).summary.cwd.clone();
        cx.defer(move |cx| crate::plugin_workers::emit_at(TURN_FINISHED, payload, Some(&cwd), cx));
    }
}

/// The account the user picked for `kind` in `project`.
fn selected_account(kind: Kind, project: &str, cx: &App) -> socode_core::accounts::Profile {
    crate::accounts::get(cx)
        .map(|center| center.read(cx).selected(kind, project))
        .unwrap_or_default()
}

/// A model a plugin names, as the provider's own id, if the provider offers
/// it (the list may ask the provider's CLI: off the main thread only).
fn plugin_model(
    kind: Kind,
    account: &socode_core::accounts::Profile,
    model: &str,
) -> Result<String, Failure> {
    let models = socode_core::catalog::models_for(kind, account)
        .map_err(|error| (ErrorCode::Unavailable, error))?;
    socode_core::store::native_model(model, kind.id())
        .filter(|id| models.iter().any(|offered| offered.id == *id))
        .ok_or_else(|| {
            let ids: Vec<&str> = models.iter().take(20).map(|m| m.id.as_str()).collect();
            (
                ErrorCode::InvalidParams,
                format!(
                    "{} has no model \"{model}\"; it offers {}",
                    kind.label(),
                    ids.join(", ")
                ),
            )
        })
}

/// How a turn ended, for `agent.turnFinished`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Finished {
    /// It stopped responding: done, failed or stopped.
    Ended,
    /// The next turn started before this one was seen ending.
    Replaced,
}

/// One look at a session for `agent.turnFinished`: from the generation of
/// the turn last seen running and what the session does now, the generation
/// to remember and whether a turn finished. Like the "Agent finished"
/// notice, a turn ends when the session neither responds nor is busy.
fn turn_finished(
    seen: Option<u64>,
    responding: bool,
    busy: bool,
    generation: u64,
) -> (Option<u64>, Option<Finished>) {
    match (seen, responding) {
        (Some(seen), true) if seen != generation => (Some(generation), Some(Finished::Replaced)),
        (_, true) => (Some(generation), None),
        (Some(seen), false) if busy => (Some(seen), None),
        (Some(_), false) => (None, Some(Finished::Ended)),
        (None, false) => (None, None),
    }
}

/// The assistant's last reply in the turn `back` turns before the newest
/// (a turn starts at a user prompt), its rows joined and cut at
/// [`TRANSCRIPT_TEXT`] bytes; empty when the turn has none.
fn last_reply(rows: &[socode_core::transcript::Row], back: usize) -> String {
    let prompt = |row: &socode_core::transcript::Row| row.role == "user" && row.first;
    let mut end = rows.len();
    let mut start = 0;
    for skipped in 0..=back {
        match rows[..end].iter().rposition(prompt) {
            Some(at) if skipped < back => end = at,
            Some(at) => start = at + 1,
            None if skipped < back => return String::new(),
            None => start = 0,
        }
    }
    let turn = &rows[start..end];
    let Some(last) = turn
        .iter()
        .rposition(|row| row.role == "assistant" && !row.text.trim().is_empty())
    else {
        return String::new();
    };
    let mut first = last;
    while first > 0 && !turn[first].first && turn[first - 1].role == "assistant" {
        first -= 1;
    }
    let text: String = turn[first..=last]
        .iter()
        .map(|row| row.text.as_str())
        .collect();
    cut(&text)
}

/// `agents.sessions`' `all`: every project's sessions instead of one's.
fn all_projects(params: &Value) -> Result<bool, Failure> {
    let invalid = |message: &str| Err((ErrorCode::InvalidParams, message.to_owned()));
    match params.get("all") {
        None | Some(Value::Null | Value::Bool(false)) => Ok(false),
        Some(Value::Bool(true)) if params.get("project").is_some_and(|p| !p.is_null()) => {
            invalid("Give \"project\" or \"all\", not both")
        }
        Some(Value::Bool(true)) => Ok(true),
        Some(_) => invalid("\"all\" must be true or false"),
    }
}

/// A session id from a plugin's `session`: a string (as plugins get them)
/// or a number.
fn session_param(params: &Value) -> Result<i64, Failure> {
    match params.get("session") {
        Some(Value::Number(id)) => id.as_i64(),
        Some(Value::String(id)) => id.trim().parse().ok(),
        _ => None,
    }
    .ok_or_else(|| {
        (
            ErrorCode::InvalidParams,
            "\"session\" must be a session id".to_owned(),
        )
    })
}

/// An optional non-empty string param of at most `max` bytes.
fn optional_string(params: &Value, name: &str, max: usize) -> Result<Option<String>, Failure> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => Err((
            ErrorCode::InvalidParams,
            format!("\"{name}\" must not be empty"),
        )),
        Some(Value::String(text)) if text.len() > max => Err((
            ErrorCode::TooLarge,
            format!("\"{name}\" is longer than {max} bytes"),
        )),
        Some(Value::String(text)) => Ok(Some(text.trim().to_owned())),
        Some(_) => Err((
            ErrorCode::InvalidParams,
            format!("\"{name}\" must be a string"),
        )),
    }
}

/// What `agents.launch` was asked for besides its prompt, project and
/// provider.
#[derive(Debug, PartialEq)]
struct LaunchOptions {
    /// The input `app::launch_checkout` takes: an existing checkout, a new
    /// worktree, or none (the project).
    checkout: Value,
    model: Option<String>,
    /// Lower the session's access to read-only; otherwise the user's default.
    read_only: bool,
    plan: bool,
    title: Option<String>,
    background: bool,
}

/// `agents.launch`'s options. `newWorktree` needs `workspace:worktrees`
/// (`may_make_worktrees`) and excludes `checkout`; `access` only ever lowers
/// the user's default.
fn launch_options(params: &Value, may_make_worktrees: bool) -> Result<LaunchOptions, Failure> {
    let invalid = |message: &str| (ErrorCode::InvalidParams, message.to_owned());
    let existing = match params.get("checkout") {
        None | Some(Value::Null) => None,
        Some(Value::String(path)) => Some(path.clone()),
        Some(_) => return Err(invalid("\"checkout\" must be a string")),
    };
    let checkout = match params.get("newWorktree") {
        None | Some(Value::Null) => match existing {
            Some(path) => json!({ "worktreeCwd": path }),
            None => json!({}),
        },
        Some(Value::Object(worktree)) => {
            if existing.is_some() {
                return Err(invalid("Give \"checkout\" or \"newWorktree\", not both"));
            }
            if !may_make_worktrees {
                return Err((
                    ErrorCode::CapabilityDenied,
                    "\"newWorktree\" needs the workspace:worktrees capability".to_owned(),
                ));
            }
            match worktree.get("base") {
                None | Some(Value::Null) => json!({ "workspaceMode": "worktree" }),
                Some(Value::String(base)) if !base.trim().is_empty() && base.len() <= 256 => {
                    json!({ "workspaceMode": "worktree", "worktreeBase": base.trim() })
                }
                Some(_) => {
                    return Err(invalid(
                        "\"newWorktree.base\" must be a branch or commit name",
                    ));
                }
            }
        }
        Some(_) => return Err(invalid("\"newWorktree\" must be an object")),
    };
    let read_only = match params.get("access") {
        None | Some(Value::Null) => false,
        Some(Value::String(access)) if access == "readOnly" => true,
        Some(Value::String(access)) if access == "default" => false,
        Some(_) => return Err(invalid("\"access\" must be \"readOnly\" or \"default\"")),
    };
    let flag = |name: &str| match params.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(invalid(&format!("\"{name}\" must be true or false"))),
    };
    let title = optional_string(params, "title", MAX_TITLE * 4)?;
    if title
        .as_ref()
        .is_some_and(|title| title.chars().count() > MAX_TITLE)
    {
        return Err(invalid("\"title\" is longer than 160 characters"));
    }
    Ok(LaunchOptions {
        checkout,
        model: optional_string(params, "model", 512)?,
        read_only,
        plan: flag("plan")?,
        title,
        background: flag("background")?,
    })
}

/// `agents.ask`'s `system`: at most [`MAX_SYSTEM`] bytes.
fn ask_system(params: &Value) -> Result<Option<String>, Failure> {
    optional_string(params, "system", MAX_SYSTEM)
}

/// What a text-only run is asked: the plugin's instructions, then its
/// prompt.
fn ask_prompt(system: Option<&str>, prompt: &str) -> String {
    match system {
        Some(system) => format!("{system}\n\n{prompt}"),
        None => prompt.to_owned(),
    }
}

/// A prompt from a plugin: a non-empty string of at most [`MAX_PROMPT`]
/// bytes, checked the way the app access bridge checks its prompts.
fn plugin_prompt(params: &Value) -> Result<String, Failure> {
    let Some(text) = params.get("prompt").and_then(Value::as_str) else {
        return Err((
            ErrorCode::InvalidParams,
            "\"prompt\" must be a string".to_owned(),
        ));
    };
    if text.len() > MAX_PROMPT {
        return Err((
            ErrorCode::TooLarge,
            format!("\"prompt\" is longer than {MAX_PROMPT} bytes"),
        ));
    }
    app::prompt(&json!({ "prompt": text })).map_err(|error| (ErrorCode::InvalidParams, error))
}

/// A saved transcript as `agents.transcript` gives it: rows continuing a
/// message joined into it, only user, assistant and tool messages, the
/// newest `limit` of them. `index` counts the messages given from the first.
fn transcript_messages(rows: &[socode_core::transcript::Row], limit: usize) -> Vec<Value> {
    let mut joined: Vec<(&str, String)> = Vec::new();
    for row in rows {
        match joined.last_mut() {
            Some((role, text)) if !row.first && *role == row.role => text.push_str(&row.text),
            _ => joined.push((row.role.as_str(), row.text.clone())),
        }
    }
    let messages: Vec<Value> = joined
        .into_iter()
        .filter_map(|(role, text)| match role {
            "user" | "assistant" => Some(json!({ "role": role, "text": cut(&text) })),
            "tool" => {
                let call: socode_core::tool::ToolCall = serde_json::from_str(&text).ok()?;
                let input = match serde_json::from_str::<Value>(&call.input) {
                    Ok(input) if call.input.len() <= TRANSCRIPT_TEXT => input,
                    _ => json!(cut(&call.input)),
                };
                Some(json!({
                    "role": "tool",
                    "text": call.name,
                    "tool": { "name": call.name, "input": input, "output": cut(&call.output) },
                }))
            }
            _ => None,
        })
        .collect();
    let skip = messages.len().saturating_sub(limit);
    messages
        .into_iter()
        .enumerate()
        .skip(skip)
        .map(|(index, mut message)| {
            message["index"] = json!(index);
            message
        })
        .collect()
}

/// `text` cut to [`TRANSCRIPT_TEXT`] bytes at a character boundary, saying
/// how much was left out.
fn cut(text: &str) -> String {
    if text.len() <= TRANSCRIPT_TEXT {
        return text.to_owned();
    }
    let mut end = TRANSCRIPT_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[cut: {} more bytes]", &text[..end], text.len() - end)
}

#[cfg(test)]
mod transcript_tests {
    use super::*;
    use socode_core::transcript::Row;

    fn row(role: &str, text: &str, first: bool) -> Row {
        Row {
            role: role.into(),
            text: text.into(),
            first,
            sent_at: None,
        }
    }

    #[test]
    fn transcripts_join_rows_and_keep_the_newest_messages() {
        let rows = [
            row("user", "hello", true),
            row("thinking", "hmm", true),
            row("assistant", "hi ", true),
            row("assistant", "there", false),
            row("user", "again", true),
            row("assistant", "yes", true),
        ];
        let all = transcript_messages(&rows, 50);
        let texts: Vec<&str> = all.iter().map(|m| m["text"].as_str().unwrap()).collect();
        assert_eq!(texts, ["hello", "hi there", "again", "yes"]);
        let newest = transcript_messages(&rows, 2);
        assert_eq!(newest.len(), 2);
        assert_eq!(newest[0]["index"], 2);
        assert_eq!(newest[1]["text"], "yes");
    }

    #[test]
    fn tool_messages_carry_their_call_and_long_texts_are_cut() {
        let call = json!({
            "id": "t1",
            "name": "Read",
            "input": "{\"path\":\"/a\"}",
            "output": "x".repeat(TRANSCRIPT_TEXT + 10),
            "state": "completed",
        });
        let rows = [row("tool", &call.to_string(), true)];
        let messages = transcript_messages(&rows, 50);
        assert_eq!(messages.len(), 1, "{messages:?}");
        let tool = &messages[0]["tool"];
        assert_eq!(tool["name"], "Read");
        assert_eq!(tool["input"]["path"], "/a");
        let output = tool["output"].as_str().unwrap();
        assert!(output.ends_with("[cut: 10 more bytes]"), "{output}");
    }

    #[test]
    fn cuts_fall_on_character_boundaries() {
        let text = format!("{}ş", "a".repeat(TRANSCRIPT_TEXT - 1));
        let cut = cut(&text);
        assert!(cut.starts_with(&"a".repeat(TRANSCRIPT_TEXT - 1)));
        assert!(cut.ends_with("[cut: 2 more bytes]"), "{cut}");
    }
}

#[cfg(test)]
mod agent_tests {
    use super::*;
    use socode_core::transcript::Row;

    fn row(role: &str, text: &str, first: bool) -> Row {
        Row {
            role: role.into(),
            text: text.into(),
            first,
            sent_at: None,
        }
    }

    fn code<T: std::fmt::Debug>(result: Result<T, Failure>) -> ErrorCode {
        result.unwrap_err().0
    }

    #[test]
    fn every_project_or_one_of_them() {
        assert!(!all_projects(&json!({})).unwrap());
        assert!(!all_projects(&json!({ "project": "/a", "all": false })).unwrap());
        assert!(all_projects(&json!({ "all": true, "project": null })).unwrap());
        for params in [
            json!({ "all": "yes" }),
            json!({ "all": true, "project": "/a" }),
        ] {
            assert_eq!(code(all_projects(&params)), ErrorCode::InvalidParams);
        }
    }

    /// What the shell answers a plugin that was granted everything.
    fn call(
        window: gpui::WindowHandle<Shell>,
        method: &str,
        params: Value,
        cx: &mut gpui::TestAppContext,
    ) -> Result<Value, socode_core::plugins::socode_plugins::protocol::WireError> {
        let (reply, answer) = std::sync::mpsc::channel();
        let granted = socode_core::plugin_host::Granted {
            tier: socode_core::plugins::socode_plugins::Tier::Script,
            capabilities: Vec::new(),
            status_items: Vec::new(),
            settings: Value::Null,
        };
        let request = Request::new("a.chat".into(), method.into(), params, granted, reply);
        window
            .update(cx, |shell, window, cx| {
                shell.plugin_agents_call(request, window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        answer.try_recv().unwrap()
    }

    fn ask(
        window: gpui::WindowHandle<Shell>,
        method: &str,
        params: Value,
        cx: &mut gpui::TestAppContext,
    ) -> Value {
        call(window, method, params, cx).unwrap()
    }

    #[gpui::test]
    fn sessions_of_every_project_are_listed_and_open(cx: &mut gpui::TestAppContext) {
        let (window, other, front) = super::tests::window(cx);
        cx.run_until_parked();
        let (other, front) = (other.to_string(), front.to_string());
        let list = |params: Value, cx: &mut gpui::TestAppContext| {
            let mut found: Vec<(String, String)> =
                ask(window, "agents.sessions", params, cx)["sessions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| {
                        let text = |name: &str| s[name].as_str().unwrap().to_owned();
                        (text("id"), text("project"))
                    })
                    .collect();
            found.sort();
            found
        };
        let in_other = (other.clone(), "/work/another-project".to_owned());
        let in_front = (front.clone(), "/work/monocode".to_owned());
        assert_eq!(
            list(json!({ "project": "/work/monocode" }), cx),
            std::slice::from_ref(&in_front)
        );
        assert_eq!(
            list(json!({ "all": true }), cx),
            [in_other.clone(), in_front.clone()]
        );

        // A project the plugin is turned off in stays out of it.
        let off = [(in_other.1.clone(), ["a.chat".to_owned()].into())].into();
        socode_core::plugin_scope::publish(off, &[]);
        let listed = list(json!({ "all": true }), cx);
        let named = list(json!({ "project": in_other.1 }), cx);
        let refused = [
            "agents.focus",
            "agents.stop",
            "agents.archive",
            "agents.transcript",
            "agents.usage",
        ]
        .map(|method| call(window, method, json!({ "session": in_other.0 }), cx));
        socode_core::plugin_scope::publish(Default::default(), &[]);
        assert_eq!(listed, [in_front]);
        assert!(named.is_empty());
        for answer in refused {
            assert_eq!(answer.unwrap_err().code, ErrorCode::NotFound);
        }

        for (id, project) in [&in_other, &(front, "/work/monocode".to_owned())] {
            ask(window, "agents.focus", json!({ "session": id }), cx);
            window
                .update(cx, |shell, _, _| {
                    assert_eq!(shell.workspace.active.unwrap().to_string(), *id);
                    assert_eq!(shell.workspace.project, *project);
                })
                .unwrap();
        }
    }

    #[test]
    fn session_ids_are_strings_or_numbers() {
        assert_eq!(session_param(&json!({ "session": "42" })).unwrap(), 42);
        assert_eq!(session_param(&json!({ "session": 42 })).unwrap(), 42);
        for bad in [
            json!({}),
            json!({ "session": "x" }),
            json!({ "session": 1.5 }),
        ] {
            assert_eq!(code(session_param(&bad)), ErrorCode::InvalidParams);
        }
    }

    #[test]
    fn launch_options_default_to_the_users_choices() {
        let options = launch_options(&json!({ "prompt": "hi" }), false).unwrap();
        assert_eq!(
            options,
            LaunchOptions {
                checkout: json!({}),
                model: None,
                read_only: false,
                plan: false,
                title: None,
                background: false,
            }
        );
        let options = launch_options(
            &json!({
                "checkout": "/p/wt",
                "model": "sonnet",
                "access": "readOnly",
                "plan": true,
                "title": " Fix the build ",
                "background": true,
            }),
            false,
        )
        .unwrap();
        assert_eq!(options.checkout, json!({ "worktreeCwd": "/p/wt" }));
        assert_eq!(options.model.as_deref(), Some("sonnet"));
        assert!(options.read_only && options.plan && options.background);
        assert_eq!(options.title.as_deref(), Some("Fix the build"));
    }

    #[test]
    fn access_can_only_be_lowered() {
        let access = |value: Value| launch_options(&json!({ "access": value }), false);
        assert!(!access(json!("default")).unwrap().read_only);
        for bad in [json!("fullAccess"), json!("full-access"), json!(true)] {
            assert_eq!(code(access(bad)), ErrorCode::InvalidParams);
        }
    }

    #[test]
    fn new_worktrees_need_their_capability_and_no_checkout() {
        let params = json!({ "newWorktree": { "base": "main" } });
        assert_eq!(
            code(launch_options(&params, false)),
            ErrorCode::CapabilityDenied
        );
        assert_eq!(
            launch_options(&params, true).unwrap().checkout,
            json!({ "workspaceMode": "worktree", "worktreeBase": "main" })
        );
        assert_eq!(
            launch_options(&json!({ "newWorktree": {} }), true)
                .unwrap()
                .checkout,
            json!({ "workspaceMode": "worktree" })
        );
        let both = json!({ "checkout": "/p", "newWorktree": {} });
        assert_eq!(code(launch_options(&both, true)), ErrorCode::InvalidParams);
        let bad_base = json!({ "newWorktree": { "base": 3 } });
        assert_eq!(
            code(launch_options(&bad_base, true)),
            ErrorCode::InvalidParams
        );
    }

    #[test]
    fn titles_and_flags_are_checked() {
        let long = "a".repeat(MAX_TITLE + 1);
        assert_eq!(
            code(launch_options(&json!({ "title": long }), false)),
            ErrorCode::InvalidParams
        );
        let fits = "ş".repeat(MAX_TITLE);
        assert!(launch_options(&json!({ "title": fits }), false).is_ok());
        assert_eq!(
            code(launch_options(&json!({ "title": "  " }), false)),
            ErrorCode::InvalidParams
        );
        assert_eq!(
            code(launch_options(&json!({ "plan": "yes" }), false)),
            ErrorCode::InvalidParams
        );
    }

    #[test]
    fn ask_params_are_bounded() {
        assert_eq!(ask_system(&json!({})).unwrap(), None);
        let system = "s".repeat(MAX_SYSTEM + 1);
        assert_eq!(
            code(ask_system(&json!({ "system": system }))),
            ErrorCode::TooLarge
        );
        assert_eq!(ask_prompt(Some("Be brief."), "Why?"), "Be brief.\n\nWhy?");
        assert_eq!(ask_prompt(None, "Why?"), "Why?");
    }

    #[test]
    fn turns_finish_once() {
        // Seen running, then neither responding nor busy: finished.
        let (seen, done) = turn_finished(None, true, true, 1);
        assert_eq!((seen, done), (Some(1), None));
        assert_eq!(turn_finished(seen, true, true, 1), (Some(1), None));
        assert_eq!(
            turn_finished(seen, false, false, 1),
            (None, Some(Finished::Ended))
        );
        // A later look at an idle session reports nothing.
        assert_eq!(turn_finished(None, false, false, 1), (None, None));
        // Still winding down.
        assert_eq!(turn_finished(seen, false, true, 1), (Some(1), None));
        // The next turn started between looks.
        assert_eq!(
            turn_finished(seen, true, true, 2),
            (Some(2), Some(Finished::Replaced))
        );
    }

    #[test]
    fn last_replies_come_from_the_turn_asked_for() {
        let rows = [
            row("user", "one", true),
            row("assistant", "first ", true),
            row("assistant", "answer", false),
            row("tool", "{}", true),
            row("assistant", "done", true),
            row("user", "two", true),
        ];
        assert_eq!(last_reply(&rows, 1), "done");
        assert_eq!(last_reply(&rows, 0), "", "the newest turn has no reply yet");
        assert_eq!(last_reply(&rows[..3], 0), "first answer");
        assert_eq!(last_reply(&rows, 5), "");
    }
}
