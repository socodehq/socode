//! Orca: its projects, conversations, quick commands and automations. Its
//! state is a set of JSON documents in the active profile's database; its
//! conversations are Claude Code's and Codex's own files, which
//! `agent-session-domain.db` names.
use super::sessions::{by_id, claude as claude_files, existing, place_or, AgentFile, Places};
use super::{json_file, open_database, rows, Found, SavedCommand};
use crate::automations::AutomationUpsert;
use crate::provider::Kind;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub(super) fn read(
    place: &Path,
    claude: &[AgentFile],
    codex: &[AgentFile],
    places: &mut Places,
) -> Found {
    let profile = json_file(&place.join("orca-profile-index.json"))
        .and_then(|index| index["activeProfileId"].as_str().map(str::to_owned))
        .filter(|id| !id.contains(['/', '\\']) && !id.contains(".."))
        .unwrap_or_else(|| "default".into());
    let profile = place.join("profiles").join(profile);
    let mut state: HashMap<String, Value> = HashMap::new();
    if let Some(db) = open_database(&profile.join("profile-state.db")) {
        state.extend(rows(
            &db.conn,
            "SELECT domain, payload FROM profile_state_documents
             WHERE domain IN ('repos','settings','automations')",
            |row| {
                let payload: String = row.get(1)?;
                let payload = serde_json::from_str(&payload).unwrap_or_default();
                Ok((row.get(0)?, payload))
            },
        ));
    } else if let Some(Value::Object(whole)) = json_file(&profile.join("orca-data.json")) {
        // Before it had a database.
        state.extend(whole);
    }
    let none = Value::Null;
    let document = |name: &str| state.get(name).unwrap_or(&none);
    // Repositories on another machine name their connection.
    let repos: Vec<(&str, &str)> = (document("repos").as_array().into_iter().flatten())
        .filter(|repo| repo["connectionId"].is_null())
        .filter_map(|repo| Some((repo["id"].as_str()?, repo["path"].as_str()?)))
        .collect();
    let folder_of = |id: &str| {
        (repos.iter())
            .find(|(repo, path)| *repo == id && Path::new(path).is_dir())
            .map(|(_, path)| (*path).to_owned())
    };
    Found {
        projects: existing(repos.iter().map(|(_, path)| (*path).to_owned()).collect()),
        commands: commands(&document("settings")["terminalQuickCommands"], &folder_of),
        automations: (document("automations").as_array().into_iter().flatten())
            .filter_map(|automation| self::automation(automation, &folder_of))
            .collect(),
        sessions: sessions(place, claude, codex, places, &folder_of),
        ..Found::default()
    }
}

/// The commands it runs in a terminal. Those that prompt an agent have no
/// counterpart among actions.
fn commands(saved: &Value, folder_of: &dyn Fn(&str) -> Option<String>) -> Vec<SavedCommand> {
    (saved.as_array().into_iter().flatten())
        .filter(|command| command["action"] != "agent-prompt")
        .filter_map(|command| {
            let scope = &command["scope"];
            let project = match scope["repoId"].as_str() {
                Some(repo) => Some(folder_of(repo)?),
                None => None,
            };
            let line = command["command"].as_str()?.trim();
            let name = command["label"].as_str().unwrap_or("").trim();
            (!line.is_empty()).then(|| SavedCommand {
                project,
                name: if name.is_empty() { line } else { name }.to_owned(),
                command: line.to_owned(),
            })
        })
        .collect()
}

fn sessions(
    place: &Path,
    claude: &[AgentFile],
    codex: &[AgentFile],
    places: &mut Places,
    folder_of: &dyn Fn(&str) -> Option<String>,
) -> Vec<super::OutsideSession> {
    let Some(db) = open_database(&place.join("agent-session-domain.db")) else {
        return Vec::new();
    };
    let records: Vec<Value> = rows(
        &db.conn,
        "SELECT record_json FROM agent_session_records",
        |row| {
            let record: String = row.get(0)?;
            Ok(serde_json::from_str(&record).unwrap_or_default())
        },
    );
    // An account of Orca's own keeps its sessions in a home of its own.
    let homes: HashSet<&str> = (records.iter())
        .filter(|record| record["provider"] == "claude")
        .filter_map(|record| record["accountHome"]["path"].as_str())
        .collect();
    let others: Vec<AgentFile> = (homes.into_iter())
        .flat_map(|home| claude_files(Path::new(home)))
        .collect();
    let mut files = by_id(&others, &[]);
    files.extend(by_id(claude, codex));
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for record in &records {
        // The last of a chain is the one it went on in.
        let Some(file) = (record["providerHandleChain"]
            .as_array()
            .into_iter()
            .flatten())
        .rev()
        .flat_map(|link| ["nativeId", "sessionId", "threadId"].map(|key| &link["handle"][key]))
        .filter_map(Value::as_str)
        .find_map(|id| files.get(id).copied()) else {
            continue;
        };
        let workspace = record["location"]["workspaceId"].as_str().unwrap_or("");
        // "<repository>::<worktree's folder>".
        let main = (workspace.split_once("::")).and_then(|(repo, _)| folder_of(repo));
        let placed = match main {
            Some(main) => place_or(places, &file.folder, &main),
            None => places.of(&file.folder),
        };
        if let Some(placed) = placed.filter(|_| seen.insert(file.id.clone())) {
            let title = record["conversationName"].as_str().map(str::to_owned);
            found.push(file.at(placed, title));
        }
    }
    found
}

/// An automation that runs on time in a project here; a bot's, and one on
/// another machine, has nothing to run it.
fn automation(
    from: &Value,
    folder_of: &dyn Fn(&str) -> Option<String>,
) -> Option<AutomationUpsert> {
    if !from["bot"].is_null() || from["executionTargetType"] == "ssh" {
        return None;
    }
    let repo = (from["runContext"]["repoId"].as_str()).or(from["projectId"].as_str())?;
    let (schedule, time, day) = schedule(from["rrule"].as_str()?)?;
    Some(AutomationUpsert {
        id: format!("orca-{}", from["id"].as_str()?),
        name: from["name"].as_str()?.chars().take(120).collect(),
        prompt: from["prompt"].as_str()?.to_owned(),
        harness: Kind::parse(from["agentId"].as_str()?)?.id().to_owned(),
        model: "default".into(),
        model_settings: HashMap::new(),
        cwd: folder_of(repo)?,
        workspace_mode: if from["workspaceMode"] == "new_per_run" {
            "worktree"
        } else {
            "current"
        }
        .into(),
        worktree_cwd: String::new(),
        session_folder_id: String::new(),
        reuse_session: from["reuseSession"] == true,
        runtime_mode: "supervised".into(),
        trigger_kind: "time".into(),
        trigger_event: String::new(),
        schedule_kind: schedule.into(),
        minute: i64::from(time.1),
        time: format!("{:02}:{:02}", time.0, time.1),
        day_of_week: day,
        triggers: None,
        missed_run_grace_minutes: (from["missedRunGraceMinutes"].as_i64().unwrap_or(60))
            .clamp(0, 43_200),
        enabled: false,
        next_run_at: crate::time::now_ms() as i64 + 24 * 60 * 60 * 1000,
    })
}

/// The schedule of a repeat rule, its hour and minute, and its day (0 is
/// Sunday); `None` for one that has no counterpart here.
fn schedule(rule: &str) -> Option<(&'static str, (u32, u32), i64)> {
    let rule = rule.trim().trim_start_matches("RRULE:");
    let parts: HashMap<&str, &str> = (rule.split(';'))
        .filter_map(|part| part.split_once('='))
        .collect();
    if parts.get("INTERVAL").is_some_and(|every| *every != "1") {
        return None;
    }
    let number = |key: &str, most: u32| match parts.get(key) {
        Some(text) => text.parse::<u32>().ok().filter(|n| *n <= most),
        None => Some(0),
    };
    let at = (number("BYHOUR", 23)?, number("BYMINUTE", 59)?);
    const DAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];
    let days: Vec<&str> = parts
        .get("BYDAY")
        .map_or(Vec::new(), |days| days.split(',').collect());
    let weekdays = days.len() == 5 && DAYS[1..6].iter().all(|day| days.contains(day));
    match (*parts.get("FREQ")?, days.as_slice()) {
        ("HOURLY", []) => Some(("hourly", at, 1)),
        ("DAILY", []) => Some(("daily", at, 1)),
        ("DAILY" | "WEEKLY", _) if weekdays => Some(("weekdays", at, 1)),
        ("WEEKLY", [day]) => {
            let day = DAYS.iter().position(|known| known == day)?;
            Some(("weekly", at, day as i64))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_rules_become_schedules_or_are_left_out() {
        assert_eq!(
            schedule("FREQ=DAILY;BYHOUR=9;BYMINUTE=30"),
            Some(("daily", (9, 30), 1))
        );
        assert_eq!(
            schedule("RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR;BYHOUR=8;BYMINUTE=0"),
            Some(("weekdays", (8, 0), 1))
        );
        assert_eq!(
            schedule("FREQ=WEEKLY;BYDAY=SU;BYHOUR=7;BYMINUTE=5"),
            Some(("weekly", (7, 5), 0))
        );
        for odd in [
            "FREQ=MONTHLY",
            "FREQ=DAILY;INTERVAL=2",
            "FREQ=WEEKLY;BYDAY=MO,WE",
            "FREQ=DAILY;BYHOUR=99",
            "",
        ] {
            assert_eq!(schedule(odd), None, "{odd}");
        }
    }
}
