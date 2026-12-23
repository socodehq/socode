//! What the Memory panel shows, built off the UI thread from one process
//! sweep (`socode_core::memory`). The shell gathers `Inputs` (its projects,
//! chats, terminals, pages, code services and emulators) on the UI thread;
//! everything that reads the kernel happens in `Sampler::sample`.
use socode_core::memory::{self, CpuClock, Host, Root, Table, Usage};
use socode_core::project_appearance::ProjectAppearance;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// The kinds the bar, the legend and the tiles colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Agents,
    Code,
    Simulator,
    Terminals,
    Pages,
    App,
    Leftovers,
}

impl Kind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Kind::Agents => "Agents",
            Kind::Code => "Code",
            Kind::Simulator => "Simulator",
            Kind::Terminals => "Terminals",
            Kind::Pages => "Pages",
            Kind::App => "SOCode",
            Kind::Leftovers => "Leftovers",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AppPart {
    Interface,
    Chromium,
    Plugins,
    Helpers,
    /// An agent started ahead of a chat that has not sent yet.
    Prewarmed,
}

/// One row of the panel, stable across samples.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ItemId {
    Session(i64),
    /// A dock terminal, by its entity id.
    DockTerminal(u64),
    PaneTerminal(i64),
    Page(i64),
    Code(u32),
    Emulator(i64),
    Leftover(u32),
    App(AppPart),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CodeKind {
    LanguageServer,
    Run,
    Debugger,
}

// ---- What the shell gives, gathered on the UI thread ----

#[derive(Clone, Debug, Default)]
pub(crate) struct Inputs {
    pub(crate) own_pid: u32,
    pub(crate) projects: Vec<ProjectInput>,
    pub(crate) sessions: Vec<SessionInput>,
    pub(crate) terminals: Vec<TerminalInput>,
    pub(crate) pages: Vec<PageInput>,
    pub(crate) code: Vec<CodeInput>,
    pub(crate) emulators: Vec<EmulatorInput>,
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectInput {
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) appearance: ProjectAppearance,
    /// What the project's mark is drawn from, as the rail draws it: its
    /// folder name, or its path when it has a logo.
    pub(crate) mark: String,
    /// The project in front.
    pub(crate) active: bool,
    pub(crate) asleep: bool,
    /// Why Sleep project is unavailable now ("A chat is still working").
    pub(crate) sleep_blocker: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct SessionInput {
    pub(crate) id: i64,
    pub(crate) project: Option<String>,
    pub(crate) title: String,
    pub(crate) provider: String,
    /// Answering or waiting for an approval.
    pub(crate) busy: bool,
    pub(crate) updated_at_ms: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct TerminalInput {
    pub(crate) id: ItemId,
    pub(crate) project: Option<String>,
    pub(crate) title: String,
    pub(crate) pid: u32,
    /// What runs in it now, as the terminal last saw it.
    pub(crate) job: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct PageInput {
    pub(crate) id: ItemId,
    pub(crate) project: Option<String>,
    pub(crate) title: String,
    pub(crate) host: String,
    /// Chromium's id of the renderer drawing it (`--renderer-client-id`).
    pub(crate) client_id: Option<u32>,
}

#[derive(Clone, Debug)]
pub(crate) struct CodeInput {
    pub(crate) pid: u32,
    pub(crate) identity: String,
    pub(crate) label: String,
    pub(crate) kind: CodeKind,
    pub(crate) project: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct EmulatorInput {
    pub(crate) id: ItemId,
    pub(crate) project: Option<String>,
    pub(crate) name: String,
    /// The simulator's UDID, or the Android device's serial.
    pub(crate) device: String,
    pub(crate) ios: bool,
}

/// What the sampler reads beside the process table, off the UI thread.
#[derive(Clone, Debug, Default)]
pub(crate) struct Extras {
    /// Live provider processes: session, pid, birth stamp (`pid:sec:usec`).
    pub(crate) agents: Vec<(i64, u32, Option<String>)>,
    /// Idle agents kept ready: owner, pid, idle since.
    pub(crate) idle: Vec<(Option<i64>, u32, Instant)>,
    pub(crate) leftovers: Vec<(u32, String)>,
}

// ---- What the panel draws ----

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Glyph {
    Provider(String),
    Icon(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Detail {
    /// A chat answering, with the busiest tool it started.
    Answering {
        tool: Option<(String, f64)>,
    },
    /// An agent kept ready between turns.
    Ready {
        idle: Option<Duration>,
    },
    Text(String),
}

/// A row's one action. The view names it and asks first when work would be lost.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    StopAnswer,
    StopIdle,
    EndTerminal { job: Option<String> },
    SleepPage,
    StopCode { identity: String },
    ShutDown,
    EndLeftover,
}

impl Action {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Action::StopAnswer | Action::StopIdle | Action::StopCode { .. } => "Stop",
            Action::EndTerminal { .. } | Action::EndLeftover => "End",
            Action::SleepPage => "Sleep",
            Action::ShutDown => "Shut down",
        }
    }
    /// The question the row asks before acting, when work would be lost.
    pub(crate) fn ask(&self) -> Option<String> {
        match self {
            Action::StopAnswer => Some("Stops the answer in progress.".into()),
            Action::EndTerminal { job: Some(job) } => Some(format!("Stops {job} too.")),
            Action::ShutDown => Some("Closes the apps running in it.".into()),
            _ => None,
        }
    }
    pub(crate) fn tip(&self) -> Option<&'static str> {
        match self {
            Action::StopIdle => Some("The next message starts it again"),
            Action::SleepPage => Some("The page reloads when you show it"),
            Action::StopCode { .. } => Some("Starts again when it is needed"),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Item {
    pub(crate) id: ItemId,
    pub(crate) kind: Kind,
    pub(crate) glyph: Glyph,
    pub(crate) title: String,
    pub(crate) detail: Detail,
    pub(crate) memory: u64,
    pub(crate) cpu: f64,
    pub(crate) action: Option<Action>,
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectGroup {
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) appearance: ProjectAppearance,
    pub(crate) mark: String,
    pub(crate) items: Vec<Item>,
    pub(crate) memory: u64,
    /// How long it has gone unused, when long enough to offer Sleep.
    pub(crate) idle: Option<Duration>,
    pub(crate) sleep_blocker: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OfferId {
    IdleAgents,
    Sleep(String),
    Leftovers,
}

#[derive(Clone, Debug)]
pub(crate) struct Offer {
    pub(crate) id: OfferId,
    pub(crate) title: String,
    pub(crate) detail: String,
    pub(crate) memory: u64,
    /// The sessions whose idle agents it stops.
    pub(crate) sessions: Vec<i64>,
    pub(crate) pids: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProcRow {
    pub(crate) pid: u32,
    pub(crate) name: String,
    pub(crate) place: String,
    pub(crate) kind: Kind,
    pub(crate) memory: u64,
    pub(crate) cpu: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct Asleep {
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) appearance: ProjectAppearance,
    pub(crate) mark: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Model {
    pub(crate) host: Host,
    /// Everything SOCode uses, its own processes and what it started.
    pub(crate) total: u64,
    pub(crate) kinds: Vec<(Kind, u64)>,
    pub(crate) projects: Vec<ProjectGroup>,
    /// Work whose project is not open (a chat of a closed project).
    pub(crate) other: Vec<Item>,
    pub(crate) leftovers: Vec<Item>,
    pub(crate) app: Vec<Item>,
    pub(crate) asleep: Vec<Asleep>,
    pub(crate) offers: Vec<Offer>,
    pub(crate) processes: Vec<ProcRow>,
}

impl Model {
    pub(crate) fn other_apps(&self) -> u64 {
        self.host.used.saturating_sub(self.total)
    }
    pub(crate) fn item(&self, id: &ItemId) -> Option<&Item> {
        self.projects
            .iter()
            .flat_map(|p| p.items.iter())
            .chain(self.other.iter())
            .chain(self.leftovers.iter())
            .chain(self.app.iter())
            .find(|item| &item.id == id)
    }
    pub(crate) fn offers_total(&self, picked: &HashSet<OfferId>) -> u64 {
        self.offers
            .iter()
            .filter(|offer| picked.contains(&offer.id))
            .map(|offer| offer.memory)
            .sum()
    }
}

/// How long an agent waits idle before it is offered for stopping.
const IDLE_AGENT_OFFER: Duration = Duration::from_secs(10 * 60);
/// How long a project goes unused before Sleep is offered for it.
const IDLE_PROJECT_OFFER: Duration = Duration::from_secs(60 * 60);

// ---- Sampling ----

/// Kept between samples: CPU times and the command lines already read.
#[derive(Default)]
pub(crate) struct Sampler {
    clock: CpuClock,
    /// Command lines by (pid, birth), read once per process.
    args: HashMap<(u32, (u64, u64)), Option<String>>,
}

impl Sampler {
    /// One full sample. Blocking, a few milliseconds.
    pub(crate) fn sample(&mut self, inputs: &Inputs, extras: &Extras) -> Model {
        let table = Table::read();
        let host = memory::host();
        let now = Instant::now();
        let now_ms = socode_core::time::now_ms();
        self.build(
            inputs,
            extras,
            &table,
            host,
            now,
            now_ms,
            memory::usage,
            memory::command_line,
        )
    }

    fn command_line(
        &mut self,
        table: &Table,
        pid: u32,
        read: &mut impl FnMut(u32) -> Option<String>,
    ) -> Option<String> {
        let start = table.get(pid)?.start;
        self.args
            .entry((pid, start))
            .or_insert_with(|| read(pid))
            .clone()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build(
        &mut self,
        inputs: &Inputs,
        extras: &Extras,
        table: &Table,
        host: Host,
        now: Instant,
        now_ms: u64,
        read: impl FnMut(u32) -> Option<Usage>,
        mut args: impl FnMut(u32) -> Option<String>,
    ) -> Model {
        // Forget command lines of processes that have gone.
        self.args
            .retain(|(pid, start), _| table.get(*pid).is_some_and(|p| p.start == *start));

        // Chromium's helpers: their type, and which renderer is which page.
        let mut helper_type: HashMap<u32, String> = HashMap::new();
        let mut renderer_by_client: HashMap<u32, u32> = HashMap::new();
        // Every process of SOCode's own tree is read once (cached by birth),
        // since names are cut short and only the arguments say for sure.
        let helpers: Vec<u32> = table
            .subtree(inputs.own_pid, &HashSet::new())
            .into_iter()
            .filter(|&pid| pid != inputs.own_pid)
            .collect();
        for pid in helpers {
            let Some(line) = self.command_line(table, pid, &mut args) else {
                continue;
            };
            if let Some(kind) = flag(&line, "--type=") {
                helper_type.insert(pid, kind.to_owned());
            }
            if let Some(client) = flag(&line, "--renderer-client-id=").and_then(|v| v.parse().ok())
            {
                renderer_by_client.insert(client, pid);
            }
        }

        // Simulators and emulators are not SOCode's children: find their roots.
        let mut emulator_roots: Vec<(ItemId, u32)> = Vec::new();
        if !inputs.emulators.is_empty() {
            let candidates: Vec<u32> = table
                .pids()
                .filter(|&pid| {
                    table.get(pid).is_some_and(|p| {
                        p.name == "launchd_sim" || p.name.starts_with("qemu-system")
                    })
                })
                .collect();
            let lines: Vec<(u32, String, String)> = candidates
                .into_iter()
                .filter_map(|pid| {
                    let name = table.get(pid)?.name.clone();
                    Some((pid, name, self.command_line(table, pid, &mut args)?))
                })
                .collect();
            let androids = inputs.emulators.iter().filter(|e| !e.ios).count();
            let qemus = lines.iter().filter(|(_, n, _)| n != "launchd_sim").count();
            for emulator in &inputs.emulators {
                let found = lines.iter().find(|(_, name, line)| {
                    if emulator.ios {
                        name == "launchd_sim" && line.contains(&emulator.device)
                    } else {
                        name != "launchd_sim"
                            && (android_matches(line, &emulator.device, &emulator.name)
                                || (androids == 1 && qemus == 1))
                    }
                });
                if let Some((pid, ..)) = found {
                    emulator_roots.push((emulator.id.clone(), *pid));
                }
            }
        }

        // Roots in the order they claim processes: chats first, so a build a
        // chat started is the chat's, then terminals, code services, pages,
        // devices and leftovers. What is left of SOCode's tree is the app.
        let mut roots: Vec<Root<ItemId>> = Vec::new();
        for (session, pid, stamp) in &extras.agents {
            roots.push(Root {
                pid: *pid,
                start: stamp.as_deref().and_then(stamp_start),
                key: ItemId::Session(*session),
            });
        }
        for (owner, pid, _) in &extras.idle {
            roots.push(Root {
                pid: *pid,
                start: None,
                key: owner.map_or(ItemId::App(AppPart::Prewarmed), ItemId::Session),
            });
        }
        for terminal in &inputs.terminals {
            roots.push(Root {
                pid: terminal.pid,
                start: None,
                key: terminal.id.clone(),
            });
        }
        for code in &inputs.code {
            roots.push(Root {
                pid: code.pid,
                start: identity_start(&code.identity),
                key: ItemId::Code(code.pid),
            });
        }
        for page in &inputs.pages {
            if let Some(pid) = page.client_id.and_then(|c| renderer_by_client.get(&c)) {
                roots.push(Root {
                    pid: *pid,
                    start: None,
                    key: page.id.clone(),
                });
            }
        }
        for (id, pid) in &emulator_roots {
            roots.push(Root {
                pid: *pid,
                start: None,
                key: id.clone(),
            });
        }
        for (pid, _) in &extras.leftovers {
            roots.push(Root {
                pid: *pid,
                start: None,
                key: ItemId::Leftover(*pid),
            });
        }
        let own = ItemId::App(AppPart::Helpers);
        let claims = memory::attribute(
            table,
            &roots,
            Some((inputs.own_pid, own.clone())),
            &mut self.clock,
            now,
            read,
        );

        // Merge claims by key (a chat can hold a busy and an idle process),
        // and split the app's own tree by what each process is.
        let mut usage: HashMap<ItemId, (u64, f64, Vec<memory::Counted>)> = HashMap::new();
        for claim in claims {
            if claim.key == own {
                for proc in claim.procs {
                    let part = if proc.pid == inputs.own_pid {
                        AppPart::Interface
                    } else if helper_type.contains_key(&proc.pid) {
                        AppPart::Chromium
                    } else if proc.name.contains("plugin") {
                        AppPart::Plugins
                    } else {
                        AppPart::Helpers
                    };
                    let entry = usage.entry(ItemId::App(part)).or_default();
                    entry.0 += proc.memory;
                    entry.1 += proc.cpu;
                    entry.2.push(proc);
                }
                continue;
            }
            let entry = usage.entry(claim.key).or_default();
            entry.0 += claim.memory;
            entry.1 += claim.cpu;
            entry.2.extend(claim.procs);
        }

        let agent_roots: HashSet<u32> = extras
            .agents
            .iter()
            .map(|(_, pid, _)| *pid)
            .chain(extras.idle.iter().map(|(_, pid, _)| *pid))
            .collect();
        let idle_since: HashMap<i64, Instant> = extras
            .idle
            .iter()
            .filter_map(|(owner, _, since)| Some(((*owner)?, *since)))
            .collect();

        let mut items: Vec<(Option<String>, Item)> = Vec::new();
        let mut processes: Vec<ProcRow> = Vec::new();
        let sessions: HashMap<i64, &SessionInput> =
            inputs.sessions.iter().map(|s| (s.id, s)).collect();
        let project_name = |path: &Option<String>| -> String {
            path.as_ref()
                .and_then(|p| inputs.projects.iter().find(|q| &q.path == p))
                .map(|q| q.name.clone())
                .unwrap_or_else(|| "SOCode".into())
        };

        for (id, (memory_bytes, cpu, procs)) in &usage {
            let (project, item) = match id {
                ItemId::Session(session) => {
                    let input = sessions.get(session);
                    let busy = input.is_some_and(|s| s.busy);
                    let tool = procs
                        .iter()
                        .filter(|p| !agent_roots.contains(&p.pid) && p.cpu >= 50.)
                        .max_by(|a, b| a.cpu.total_cmp(&b.cpu))
                        .map(|p| {
                            let name = self
                                .command_line(table, p.pid, &mut args)
                                .map(|line| short_command(&line))
                                .unwrap_or_else(|| p.name.clone());
                            (name, p.cpu)
                        });
                    let detail = if busy {
                        Detail::Answering { tool }
                    } else {
                        Detail::Ready {
                            idle: idle_since
                                .get(session)
                                .map(|at| now.saturating_duration_since(*at)),
                        }
                    };
                    (
                        input.and_then(|s| s.project.clone()),
                        Item {
                            id: id.clone(),
                            kind: Kind::Agents,
                            glyph: input.map_or(Glyph::Icon("chatting"), |s| {
                                Glyph::Provider(s.provider.clone())
                            }),
                            title: input.map_or_else(|| "Chat".into(), |s| s.title.clone()),
                            action: Some(if busy {
                                Action::StopAnswer
                            } else {
                                Action::StopIdle
                            }),
                            detail,
                            memory: *memory_bytes,
                            cpu: *cpu,
                        },
                    )
                }
                ItemId::DockTerminal(_) | ItemId::PaneTerminal(_) => {
                    let Some(input) = inputs.terminals.iter().find(|t| &t.id == id) else {
                        continue;
                    };
                    (
                        input.project.clone(),
                        Item {
                            id: id.clone(),
                            kind: Kind::Terminals,
                            glyph: Glyph::Icon("terminal"),
                            title: input.title.clone(),
                            detail: Detail::Text(match &input.job {
                                Some(job) => format!("Terminal · running {job}"),
                                None => "Terminal".into(),
                            }),
                            memory: *memory_bytes,
                            cpu: *cpu,
                            action: Some(Action::EndTerminal {
                                job: input.job.clone(),
                            }),
                        },
                    )
                }
                ItemId::Page(_) => {
                    let Some(input) = inputs.pages.iter().find(|p| &p.id == id) else {
                        continue;
                    };
                    (
                        input.project.clone(),
                        Item {
                            id: id.clone(),
                            kind: Kind::Pages,
                            glyph: Glyph::Icon("globe"),
                            title: input.title.clone(),
                            detail: Detail::Text(input.host.clone()),
                            memory: *memory_bytes,
                            cpu: *cpu,
                            action: Some(Action::SleepPage),
                        },
                    )
                }
                ItemId::Code(pid) => {
                    let Some(input) = inputs.code.iter().find(|c| c.pid == *pid) else {
                        continue;
                    };
                    let (title, detail) = code_title(input);
                    (
                        input.project.clone(),
                        Item {
                            id: id.clone(),
                            kind: Kind::Code,
                            glyph: Glyph::Icon(match input.kind {
                                CodeKind::Run => "play",
                                CodeKind::Debugger => "bug",
                                CodeKind::LanguageServer => "source-code",
                            }),
                            title,
                            detail: Detail::Text(detail),
                            memory: *memory_bytes,
                            cpu: *cpu,
                            action: Some(Action::StopCode {
                                identity: input.identity.clone(),
                            }),
                        },
                    )
                }
                ItemId::Emulator(_) => {
                    let Some(input) = inputs.emulators.iter().find(|e| &e.id == id) else {
                        continue;
                    };
                    (
                        input.project.clone(),
                        Item {
                            id: id.clone(),
                            kind: Kind::Simulator,
                            glyph: Glyph::Icon("smart-phone"),
                            title: input.name.clone(),
                            detail: Detail::Text(
                                if input.ios {
                                    "iOS Simulator"
                                } else {
                                    "Android emulator"
                                }
                                .into(),
                            ),
                            memory: *memory_bytes,
                            cpu: *cpu,
                            action: Some(Action::ShutDown),
                        },
                    )
                }
                ItemId::Leftover(pid) => {
                    let name = extras
                        .leftovers
                        .iter()
                        .find(|(p, _)| p == pid)
                        .map_or("agent", |(_, n)| n.as_str());
                    (
                        Some(LEFTOVERS.into()),
                        Item {
                            id: id.clone(),
                            kind: Kind::Leftovers,
                            glyph: Glyph::Icon("ghost"),
                            title: name.to_owned(),
                            detail: Detail::Text(format!(
                                "PID {pid} · its SOCode quit unexpectedly"
                            )),
                            memory: *memory_bytes,
                            cpu: *cpu,
                            action: Some(Action::EndLeftover),
                        },
                    )
                }
                ItemId::App(part) => {
                    let (glyph, title, detail) = match part {
                        AppPart::Interface => {
                            ("app-window", "Interface", "Windows, text and images")
                        }
                        AppPart::Chromium => ("globe", "Chromium", "Graphics, network and pages"),
                        AppPart::Plugins => ("zap", "Plugins", "Plugin workers"),
                        AppPart::Helpers => ("terminal", "Helpers", "Terminal and tool helpers"),
                        AppPart::Prewarmed => (
                            "sparkles",
                            "Agent kept ready",
                            "Starts your next chat at once",
                        ),
                    };
                    (
                        Some(APP.into()),
                        Item {
                            id: id.clone(),
                            kind: if *part == AppPart::Prewarmed {
                                Kind::Agents
                            } else {
                                Kind::App
                            },
                            glyph: Glyph::Icon(glyph),
                            title: title.into(),
                            detail: Detail::Text(detail.into()),
                            memory: *memory_bytes,
                            cpu: *cpu,
                            action: None,
                        },
                    )
                }
            };
            let place = match project.as_deref() {
                Some(LEFTOVERS) => "Leftovers".to_owned(),
                Some(APP) => "SOCode".to_owned(),
                _ => project_name(&project),
            };
            for proc in procs {
                processes.push(ProcRow {
                    pid: proc.pid,
                    name: proc.name.clone(),
                    place: if item.title == proc.name {
                        place.clone()
                    } else {
                        format!("{place} · {}", item.title)
                    },
                    kind: item.kind,
                    memory: proc.memory,
                    cpu: proc.cpu,
                });
            }
            if item.memory > 0 || item.cpu > 0. {
                items.push((project, item));
            }
        }
        processes.sort_by(|a, b| b.memory.cmp(&a.memory).then(a.pid.cmp(&b.pid)));

        // Group by project, in the panel's order: biggest first.
        let mut model = Model {
            host,
            processes,
            ..Model::default()
        };
        let mut groups: HashMap<String, Vec<Item>> = HashMap::new();
        for (project, item) in items {
            match project.as_deref() {
                Some(LEFTOVERS) => model.leftovers.push(item),
                Some(APP) => model.app.push(item),
                Some(path) if inputs.projects.iter().any(|p| p.path == path) => {
                    groups.entry(path.to_owned()).or_default().push(item)
                }
                _ => model.other.push(item),
            }
        }
        for list in [&mut model.leftovers, &mut model.app, &mut model.other] {
            sort_items(list);
        }
        for project in &inputs.projects {
            if project.asleep {
                model.asleep.push(Asleep {
                    path: project.path.clone(),
                    name: project.name.clone(),
                    appearance: project.appearance.clone(),
                    mark: project.mark.clone(),
                });
                continue;
            }
            let Some(mut items) = groups.remove(&project.path) else {
                continue;
            };
            sort_items(&mut items);
            let last_used = inputs
                .sessions
                .iter()
                .filter(|s| s.project.as_deref() == Some(project.path.as_str()))
                .map(|s| s.updated_at_ms)
                .max();
            let any_busy = inputs
                .sessions
                .iter()
                .any(|s| s.busy && s.project.as_deref() == Some(project.path.as_str()));
            let idle = last_used
                .map(|at| Duration::from_millis(now_ms.saturating_sub(at)))
                .filter(|idle| !project.active && !any_busy && *idle >= IDLE_PROJECT_OFFER);
            model.projects.push(ProjectGroup {
                path: project.path.clone(),
                name: project.name.clone(),
                appearance: project.appearance.clone(),
                mark: project.mark.clone(),
                memory: items.iter().map(|i| i.memory).sum(),
                items,
                idle,
                sleep_blocker: project.sleep_blocker.clone(),
            });
        }
        model
            .projects
            .sort_by(|a, b| b.memory.cmp(&a.memory).then(a.name.cmp(&b.name)));

        let mut kinds: HashMap<Kind, u64> = HashMap::new();
        for item in model
            .projects
            .iter()
            .flat_map(|p| p.items.iter())
            .chain(model.other.iter())
            .chain(model.leftovers.iter())
            .chain(model.app.iter())
        {
            *kinds.entry(item.kind).or_default() += item.memory;
        }
        model.total = kinds.values().sum();
        let mut kinds: Vec<_> = kinds.into_iter().filter(|(_, m)| *m > 0).collect();
        kinds.sort_by_key(|a| std::cmp::Reverse(a.1));
        model.kinds = kinds;

        // Offers: idle agents of projects not offered whole, idle projects,
        // and leftovers.
        let sleepable: Vec<&ProjectGroup> = model
            .projects
            .iter()
            .filter(|p| p.idle.is_some() && p.sleep_blocker.is_none())
            .collect();
        let mut idle_sessions = Vec::new();
        let mut idle_memory = 0;
        for project in &model.projects {
            if sleepable.iter().any(|p| p.path == project.path) {
                continue;
            }
            for item in &project.items {
                if let (ItemId::Session(id), Detail::Ready { idle: Some(idle) }) =
                    (&item.id, &item.detail)
                    && *idle >= IDLE_AGENT_OFFER
                {
                    idle_sessions.push(*id);
                    idle_memory += item.memory;
                }
            }
        }
        if !idle_sessions.is_empty() {
            let n = idle_sessions.len();
            model.offers.push(Offer {
                id: OfferId::IdleAgents,
                title: format!("Stop {n} idle agent{}", if n == 1 { "" } else { "s" }),
                detail: if n == 1 {
                    "Its next message starts it again".into()
                } else {
                    "Their next messages start them again".into()
                },
                memory: idle_memory,
                sessions: idle_sessions,
                pids: Vec::new(),
            });
        }
        for project in sleepable {
            model.offers.push(Offer {
                id: OfferId::Sleep(project.path.clone()),
                title: format!("Sleep {}", project.name),
                detail: format!(
                    "Unused for {} · chats, tabs and drafts stay",
                    duration_label(project.idle.unwrap_or_default())
                ),
                memory: project.memory,
                sessions: Vec::new(),
                pids: Vec::new(),
            });
        }
        if !model.leftovers.is_empty() {
            let n = model.leftovers.len();
            model.offers.push(Offer {
                id: OfferId::Leftovers,
                title: format!("End {n} leftover process{}", if n == 1 { "" } else { "es" }),
                detail: "Left running by a SOCode that quit".into(),
                memory: model.leftovers.iter().map(|i| i.memory).sum(),
                sessions: Vec::new(),
                pids: model
                    .leftovers
                    .iter()
                    .filter_map(|i| match i.id {
                        ItemId::Leftover(pid) => Some(pid),
                        _ => None,
                    })
                    .collect(),
            });
        }
        model
    }
}

const LEFTOVERS: &str = "\u{0}leftovers";
const APP: &str = "\u{0}app";

fn sort_items(items: &mut [Item]) {
    items.sort_by(|a, b| b.memory.cmp(&a.memory).then(a.title.cmp(&b.title)));
}

/// The value of `--name=value` in a command line.
fn flag<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    line.split_whitespace()
        .find_map(|part| part.strip_prefix(name))
}

/// `pid:sec:usec` (`resources::identity`) to the birth time it records.
fn stamp_start(stamp: &str) -> Option<(u64, u64)> {
    let mut parts = stamp.split(':');
    let _pid = parts.next()?;
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

fn identity_start(identity: &str) -> Option<(u64, u64)> {
    // Code processes fall back to `code:<pid>` when no birth time was read.
    if identity.starts_with("code:") {
        None
    } else {
        stamp_start(identity)
    }
}

/// An emulator's qemu runs with `-avd <name>` and `-port <port>`; the serial
/// is `emulator-<port>`.
fn android_matches(line: &str, serial: &str, name: &str) -> bool {
    let port = serial.strip_prefix("emulator-");
    let mut words = line.split_whitespace();
    while let Some(word) = words.next() {
        match word {
            "-avd" | "@"
                if words
                    .next()
                    .is_some_and(|avd| avd == name || avd.replace('_', " ") == name) =>
            {
                return true;
            }
            "-port" if words.next().is_some_and(|p| Some(p) == port) => return true,
            _ => {}
        }
    }
    false
}

/// "/Users/x/.cargo/bin/cargo build -p socode-gpui --release" → "cargo build".
fn short_command(line: &str) -> String {
    let mut words = line.split_whitespace();
    let program = words
        .next()
        .map(|p| p.rsplit('/').next().unwrap_or(p).to_owned())
        .unwrap_or_default();
    match words
        .next()
        .filter(|w| !w.starts_with('-') && !w.contains('/'))
    {
        Some(sub) if sub.len() <= 16 => format!("{program} {sub}"),
        _ => program,
    }
}

/// A code service's title and detail from its label ("rust-analyzer in /path").
fn code_title(input: &CodeInput) -> (String, String) {
    let name = input
        .label
        .split_once(" in ")
        .map_or(input.label.as_str(), |(name, _)| name)
        .to_owned();
    let detail = match input.kind {
        CodeKind::LanguageServer => "Language server",
        CodeKind::Run => "Run",
        CodeKind::Debugger => "Debugger",
    };
    (name, detail.into())
}

/// "14 min", "2 h", "3 d".
pub(crate) fn duration_label(duration: Duration) -> String {
    let minutes = duration.as_secs() / 60;
    if minutes < 60 {
        format!("{} min", minutes.max(1))
    } else if minutes < 48 * 60 {
        format!("{} h", minutes / 60)
    } else {
        format!("{} d", minutes / (24 * 60))
    }
}

/// "9.1 GB", "653 MB", "<1 MB".
pub(crate) fn bytes_label(bytes: u64) -> String {
    let mb = bytes as f64 / 1024. / 1024.;
    if mb < 1. {
        "<1 MB".into()
    } else if mb < 1000. {
        format!("{} MB", mb.round())
    } else {
        format!("{:.1} GB", mb / 1024.)
    }
}

/// The number and unit apart, for the headline: ("9.1", "GB").
pub(crate) fn bytes_parts(bytes: u64) -> (String, &'static str) {
    let mb = bytes as f64 / 1024. / 1024.;
    if mb < 1000. {
        (format!("{}", mb.round()), "MB")
    } else {
        (format!("{:.1}", mb / 1024.), "GB")
    }
}

pub(crate) fn cpu_label(cpu: f64) -> String {
    if cpu < 0.5 {
        "0%".into()
    } else {
        format!("{}%", cpu.round())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use socode_core::memory::Proc;

    fn proc(pid: u32, parent: u32, name: &str) -> Proc {
        Proc {
            pid,
            parent,
            start: (pid as u64, 0),
            name: name.into(),
        }
    }

    const MB: u64 = 1024 * 1024;

    fn project(path: &str, active: bool) -> ProjectInput {
        ProjectInput {
            path: path.into(),
            name: path.trim_start_matches('/').into(),
            appearance: ProjectAppearance::default(),
            mark: path.trim_start_matches('/').into(),
            active,
            asleep: false,
            sleep_blocker: None,
        }
    }

    /// SOCode (100) with an agent (110) building (111), a shell (120), a
    /// renderer (130) for page 7, a GPU helper (140), a language server
    /// (150), an idle agent (160) and an unrelated app (900).
    fn world() -> (Inputs, Extras, Table) {
        let table = Table::from_procs([
            proc(1, 0, "launchd"),
            proc(100, 1, "SOCode"),
            proc(110, 100, "claude"),
            proc(111, 110, "cargo"),
            proc(120, 100, "zsh"),
            proc(130, 100, "SOCode Helper (R"),
            proc(140, 100, "SOCode Helper (G"),
            proc(150, 100, "rust-analyzer"),
            proc(160, 100, "codex"),
            proc(170, 1, "launchd_sim"),
            proc(171, 170, "SpringBoard"),
            proc(900, 1, "Safari"),
        ]);
        let inputs = Inputs {
            own_pid: 100,
            projects: vec![project("/socode", true), project("/korsan", false)],
            sessions: vec![
                SessionInput {
                    id: 1,
                    project: Some("/socode".into()),
                    title: "Design".into(),
                    provider: "claude".into(),
                    busy: true,
                    updated_at_ms: 10_000_000,
                },
                SessionInput {
                    id: 2,
                    project: Some("/korsan".into()),
                    title: "Redesign".into(),
                    provider: "codex".into(),
                    busy: false,
                    updated_at_ms: 0,
                },
            ],
            terminals: vec![TerminalInput {
                id: ItemId::DockTerminal(9),
                project: Some("/socode".into()),
                title: "zsh".into(),
                pid: 120,
                job: None,
            }],
            pages: vec![PageInput {
                id: ItemId::Page(7),
                project: Some("/korsan".into()),
                title: "Docs".into(),
                host: "localhost:3000".into(),
                client_id: Some(4),
            }],
            code: vec![CodeInput {
                pid: 150,
                identity: "code:150".into(),
                label: "rust-analyzer in /socode".into(),
                kind: CodeKind::LanguageServer,
                project: Some("/socode".into()),
            }],
            emulators: vec![EmulatorInput {
                id: ItemId::Emulator(3),
                project: Some("/socode".into()),
                name: "iPhone 16 Pro".into(),
                device: "ABCD-1234".into(),
                ios: true,
            }],
        };
        let extras = Extras {
            agents: vec![(1, 110, None)],
            idle: vec![(Some(2), 160, Instant::now() - Duration::from_secs(30 * 60))],
            leftovers: Vec::new(),
        };
        (inputs, extras, table)
    }

    fn args(pid: u32) -> Option<String> {
        Some(match pid {
            111 => "/Users/me/.cargo/bin/cargo build -p socode-gpui".into(),
            130 => "/App/Helper --type=renderer --renderer-client-id=4".into(),
            140 => "/App/Helper --type=gpu-process".into(),
            170 => "launchd_sim /Users/me/Library/Developer/CoreSimulator/Devices/ABCD-1234/data/var/run/launchd_bootstrap.plist".into(),
            _ => String::new(),
        })
    }

    fn build(inputs: &Inputs, extras: &Extras, table: &Table) -> Model {
        let mut sampler = Sampler::default();
        let usage = |pid: u32| {
            Some(Usage {
                memory: pid as u64 * MB,
                cpu_ns: 0,
            })
        };
        let host = Host {
            total: 24 * 1024 * MB,
            used: 16 * 1024 * MB,
        };
        let now = Instant::now();
        // Two samples, so the second has CPU rates to compare.
        sampler.build(inputs, extras, table, host, now, 20_000_000, usage, args);
        sampler.build(inputs, extras, table, host, now, 20_000_000, usage, args)
    }

    #[test]
    fn every_process_lands_in_one_place_by_project_and_kind() {
        let (inputs, extras, table) = world();
        let model = build(&inputs, &extras, &table);
        let socode = model.projects.iter().find(|p| p.path == "/socode").unwrap();
        let ids: Vec<&ItemId> = socode.items.iter().map(|i| &i.id).collect();
        assert!(ids.contains(&&ItemId::Session(1)));
        assert!(ids.contains(&&ItemId::DockTerminal(9)));
        assert!(ids.contains(&&ItemId::Code(150)));
        assert!(ids.contains(&&ItemId::Emulator(3)));
        // The build the chat started is the chat's.
        let chat = model.item(&ItemId::Session(1)).unwrap();
        assert_eq!(chat.memory, (110 + 111) * MB);
        // The simulator's own tree is counted, though it is not SOCode's child.
        assert_eq!(
            model.item(&ItemId::Emulator(3)).unwrap().memory,
            (170 + 171) * MB
        );
        // The renderer is page 7's, in the project the page belongs to.
        let korsan = model.projects.iter().find(|p| p.path == "/korsan").unwrap();
        assert!(
            korsan
                .items
                .iter()
                .any(|i| i.id == ItemId::Page(7) && i.memory == 130 * MB)
        );
        assert!(korsan.items.iter().any(|i| i.id == ItemId::Session(2)));
        // The app keeps itself and the GPU helper.
        let app = |part| model.item(&ItemId::App(part)).map(|i| i.memory);
        assert_eq!(app(AppPart::Interface), Some(100 * MB));
        assert_eq!(app(AppPart::Chromium), Some(140 * MB));
        // Safari is never SOCode's, and nothing is counted twice.
        let counted: u64 = model.kinds.iter().map(|(_, m)| m).sum();
        assert_eq!(counted, model.total);
        let all = [100, 110, 111, 120, 130, 140, 150, 160, 170, 171];
        assert_eq!(model.total, all.iter().sum::<u64>() * MB);
        assert!(model.processes.iter().all(|p| p.pid != 900));
        assert_eq!(model.other_apps(), 16 * 1024 * MB - model.total);
    }

    #[test]
    fn details_name_the_state_and_the_busiest_tool() {
        let (inputs, extras, table) = world();
        let mut sampler = Sampler::default();
        let mut cpu = 0;
        let mut model = Model::default();
        let start = Instant::now();
        for step in 0..2u64 {
            cpu += 2_000_000_000;
            let usage = |pid: u32| {
                Some(Usage {
                    memory: MB,
                    cpu_ns: if pid == 111 { cpu } else { 0 },
                })
            };
            model = sampler.build(
                &inputs,
                &extras,
                &table,
                Host::default(),
                start + Duration::from_secs(step),
                0,
                usage,
                args,
            );
        }
        match &model.item(&ItemId::Session(1)).unwrap().detail {
            Detail::Answering {
                tool: Some((name, cpu)),
            } => {
                assert_eq!(name, "cargo build");
                assert!((*cpu - 200.).abs() < 0.5, "{cpu}");
            }
            other => panic!("{other:?}"),
        }
        let idle = model.item(&ItemId::Session(2)).unwrap();
        assert_eq!(idle.action, Some(Action::StopIdle));
        assert!(
            matches!(idle.detail, Detail::Ready { idle: Some(d) } if d >= Duration::from_secs(29 * 60))
        );
    }

    #[test]
    fn offers_sleep_an_unused_project_whole_instead_of_its_agents() {
        let (inputs, extras, table) = world();
        let model = build(&inputs, &extras, &table);
        let ids: Vec<&OfferId> = model.offers.iter().map(|o| &o.id).collect();
        // korsan is not in front and unused for hours: Sleep it, and its
        // idle agent is not offered separately.
        assert_eq!(ids, [&OfferId::Sleep("/korsan".into())]);
        let korsan = model.projects.iter().find(|p| p.path == "/korsan").unwrap();
        assert_eq!(model.offers[0].memory, korsan.memory);
    }

    #[test]
    fn a_blocked_or_active_project_is_not_offered_for_sleep() {
        let (mut inputs, extras, table) = world();
        inputs.projects[1].sleep_blocker = Some("A chat is still working".into());
        let model = build(&inputs, &extras, &table);
        // The idle agent is offered instead.
        assert_eq!(
            model.offers.iter().map(|o| &o.id).collect::<Vec<_>>(),
            [&OfferId::IdleAgents]
        );
        assert_eq!(model.offers[0].sessions, [2]);
    }

    #[test]
    fn asleep_projects_are_listed_apart_and_use_nothing() {
        let (mut inputs, extras, table) = world();
        inputs.projects.push(ProjectInput {
            asleep: true,
            ..project("/radar", false)
        });
        let model = build(&inputs, &extras, &table);
        assert_eq!(model.asleep.len(), 1);
        assert!(model.projects.iter().all(|p| p.path != "/radar"));
    }

    #[test]
    fn labels_read_like_the_mockup() {
        assert_eq!(bytes_label(512 * 1024), "<1 MB");
        assert_eq!(bytes_label(653 * MB), "653 MB");
        assert_eq!(bytes_label(9 * 1024 * MB + 100 * MB), "9.1 GB");
        assert_eq!(bytes_parts(9 * 1024 * MB), ("9.0".into(), "GB"));
        assert_eq!(duration_label(Duration::from_secs(14 * 60)), "14 min");
        assert_eq!(duration_label(Duration::from_secs(2 * 3600 + 5)), "2 h");
        assert_eq!(cpu_label(0.2), "0%");
        assert_eq!(cpu_label(394.4), "394%");
        assert_eq!(short_command("/x/cargo build -p socode"), "cargo build");
        assert_eq!(short_command("/usr/bin/node /a/b/server.js"), "node");
        assert!(android_matches(
            "qemu -avd Pixel_8 -port 5554",
            "emulator-5554",
            "x"
        ));
        assert!(android_matches("qemu -avd Pixel_8", "x", "Pixel 8"));
        assert_eq!(stamp_start("12:34:56"), Some((34, 56)));
    }
}
