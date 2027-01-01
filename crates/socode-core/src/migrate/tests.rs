use super::*;
use crate::db::source::DbKind;
use crate::project_scan::Missing;
use crate::provider::Kind;
use crate::store::{read_outside_session, Store};
use serde_json::json;

/// A home folder with a repository, a worktree of it, and a folder that is
/// no repository, each with a Claude Code session.
struct Home {
    dir: tempfile::TempDir,
}

const MAIN: &str = "11111111-1111-4111-8111-111111111111";
const TREE: &str = "22222222-2222-4222-8222-222222222222";
const GONE: &str = "33333333-3333-4333-8333-333333333333";
const SUB: &str = "44444444-4444-4444-8444-444444444444";

impl Home {
    fn new() -> Self {
        // Not under the temporary folder's own name: that is no project.
        let dir = tempfile::tempdir().unwrap();
        let home = Self { dir };
        home.write(
            "work/trees/app-fix/.git",
            &format!("gitdir: {}\n", home.at("work/app/.git/worktrees/fix")),
        );
        home.write("work/app/.git/HEAD", "ref: refs/heads/main");
        home.write("work/app/.git/worktrees/fix/HEAD", "");
        home
    }

    fn at(&self, path: &str) -> String {
        let root = std::fs::canonicalize(self.dir.path()).unwrap();
        root.join(path).to_string_lossy().into_owned()
    }

    fn root(&self) -> std::path::PathBuf {
        std::fs::canonicalize(self.dir.path()).unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn database(&self, path: &str, sql: &str) {
        let path = self.root().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        rusqlite::Connection::open(path)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    fn claude(&self, id: &str, folder: &str, prompt: &str) {
        let folder = self.at(folder);
        let name: String = (folder.chars())
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let line = |kind: &str, text: &str, second: u32| {
            json!({"type": kind, "cwd": folder, "sessionId": id,
                "timestamp": format!("2026-12-01T10:00:{second:02}.000Z"),
                "message": {"role": kind, "content": [{"type": "text", "text": text}]}})
            .to_string()
        };
        self.write(
            &format!(".claude/projects/{name}/{id}.jsonl"),
            &format!(
                "{}\n{}\n",
                line("user", prompt, 1),
                line("assistant", "Done.", 2)
            ),
        );
    }

    fn support(&self, path: &str) -> String {
        let support = super::support(&self.root());
        let inside = support.strip_prefix(self.root()).unwrap();
        format!("{}/{path}", inside.display())
    }

    fn found(&self, tool: Tool) -> Found {
        (find(&self.root()).into_iter())
            .find(|(found, _)| *found == tool)
            .unwrap_or_else(|| panic!("{tool:?} was not found"))
            .1
    }
}

#[test]
fn a_home_without_these_tools_has_nothing() {
    let home = Home::new();
    assert!(find(&home.root()).is_empty());
    // Leftover folders are not a tool with data; Postman's is, since its
    // collections come from a file.
    for tool in Tool::ALL {
        std::fs::create_dir_all(tool.place(&home.root())).unwrap();
    }
    let found: Vec<Tool> = (find(&home.root()).iter()).map(|(tool, _)| *tool).collect();
    assert_eq!(found, [Tool::Postman]);
}

#[test]
fn sessions_go_to_their_repository_and_keep_their_worktree() {
    let home = Home::new();
    home.write("work/app/docs/a.md", "");
    home.claude(MAIN, "work/app", "Fix the build");
    home.claude(TREE, "work/trees/app-fix", "Try another way");
    home.claude(GONE, "work/deleted", "Lost");
    home.claude(SUB, "work/app/docs", "Write the docs");
    home.write(
        ".claude/projects/x/55555555-5555-4555-8555-555555555555.jsonl",
        r#"{"type":"user","isSidechain":true,"cwd":"/","message":{"role":"user","content":"x"}}"#,
    );
    let found = home.found(Tool::ClaudeCode);
    assert_eq!(found.projects, [home.at("work/app")]);
    let sessions = found.sessions;
    let of = |id: &str| sessions.iter().find(|session| session.id == id);
    assert_eq!(sessions.len(), 3);
    assert_eq!(of(MAIN).unwrap().project, home.at("work/app"));
    assert_eq!(of(SUB).unwrap().project, home.at("work/app"));
    let tree = of(TREE).unwrap();
    assert_eq!(tree.project, home.at("work/app"));
    assert_eq!(
        tree.worktree.as_deref(),
        Some(&*home.at("work/trees/app-fix"))
    );
}

#[test]
fn a_codex_thread_is_found_packed_or_not_and_a_subagents_is_not() {
    let home = Home::new();
    let meta = |id: &str, source: serde_json::Value| {
        format!(
            "{}\n",
            json!({"type": "session_meta", "payload":
                {"id": id, "cwd": home.at("work/app"), "source": source}})
        )
    };
    home.write(
        ".codex/sessions/2026/12/01/rollout-a.jsonl",
        &meta("a", json!("cli")),
    );
    home.write(
        ".codex/sessions/2026/12/01/rollout-b.jsonl",
        &meta("b", json!({"subagent": "review"})),
    );
    let packed = zstd::encode_all(meta("c", json!("vscode")).as_bytes(), 0).unwrap();
    std::fs::write(
        home.root()
            .join(".codex/sessions/2026/12/01/rollout-c.jsonl.zst"),
        packed,
    )
    .unwrap();
    home.write(
        ".codex/archived_sessions/rollout-d.jsonl",
        &meta("d", json!("cli")),
    );
    let mut ids: Vec<String> = (home.found(Tool::Codex).sessions.into_iter())
        .map(|session| session.id)
        .collect();
    ids.sort();
    assert_eq!(ids, ["a", "c"]);
}

#[test]
fn a_session_is_copied_once_with_its_name_time_and_worktree() {
    let home = Home::new();
    home.claude(TREE, "work/trees/app-fix", "Try another way\nand more");
    let session = home.found(Tool::ClaudeCode).sessions.remove(0);
    let mut store = Store::open_monocode(std::path::Path::new(":memory:")).unwrap();
    assert!(!store.outside_session_known(&session).unwrap());
    let copy = read_outside_session(&session).unwrap();
    store.add_outside_session(&session, copy).unwrap();
    assert!(store.outside_session_known(&session).unwrap());
    let saved = store.sessions().unwrap().remove(0);
    assert_eq!(saved.cwd, home.at("work/app"));
    assert_eq!(saved.title, "Try another way");
    assert_eq!(saved.updated_at, session.updated_at);
    // Another home's session cannot be resumed from here: history only.
    assert_eq!(saved.provider_id, None);
    let rows = store.load(saved.id).unwrap().rows;
    assert_eq!(rows[0].text, "Try another way\nand more");
    assert_eq!(
        store
            .agent_settings(saved.id)
            .unwrap()
            .unwrap()
            .worktree_cwd,
        session.worktree
    );
}

#[test]
fn orca_gives_its_projects_sessions_commands_and_automations() {
    let home = Home::new();
    home.claude(MAIN, "work/app", "Fix the build");
    home.claude(GONE, "work/trees/deleted", "Lost");
    let orca = home.support("orca");
    home.write(
        &format!("{orca}/orca-profile-index.json"),
        r#"{"activeProfileId":"me"}"#,
    );
    let repos = json!([
        {"id": "r1", "path": home.at("work/app"), "kind": "git"},
        {"id": "r2", "path": home.at("work/nowhere")},
        {"id": "r3", "path": "/srv/remote", "connectionId": "ssh-1"},
    ]);
    let settings = json!({"terminalQuickCommands": [
        {"id": "1", "label": "Dev", "action": "terminal-command", "command": "npm run dev",
         "scope": {"type": "repo", "repoId": "r1"}},
        {"id": "2", "label": "", "command": "htop", "scope": {"type": "global"}},
        {"id": "3", "label": "Ask", "action": "agent-prompt", "prompt": "Hi",
         "scope": {"type": "global"}},
        {"id": "4", "label": "Lost", "command": "x", "scope": {"type": "repo", "repoId": "r2"}},
    ]});
    let automation = |id: &str, rule: &str| {
        json!({"id": id, "name": "Nightly", "prompt": "Check", "agentId": "claude",
            "projectId": "r1", "executionTargetType": "local", "workspaceMode": "new_per_run",
            "rrule": rule, "enabled": true, "missedRunGraceMinutes": 30})
    };
    let automations = json!([
        automation("a", "FREQ=DAILY;BYHOUR=3;BYMINUTE=15"),
        automation("b", "FREQ=MONTHLY"),
    ]);
    let quoted = |value: &serde_json::Value| value.to_string().replace('\'', "''");
    home.database(
        &format!("{orca}/profiles/me/profile-state.db"),
        &format!(
            "CREATE TABLE profile_state_documents(domain TEXT, payload TEXT);
             INSERT INTO profile_state_documents VALUES
             ('repos','{}'),('settings','{}'),('automations','{}');",
            quoted(&repos),
            quoted(&settings),
            quoted(&automations)
        ),
    );
    let record = |id: &str, name: &str| {
        json!({"provider": "claude", "conversationName": name,
            "location": {"workspaceId": format!("r1::{}", home.at("work/app"))},
            "providerHandleChain": [{"handle": {"nativeId": id}}]})
    };
    home.database(
        &format!("{orca}/agent-session-domain.db"),
        &format!(
            "CREATE TABLE agent_session_records(record_json TEXT);
             INSERT INTO agent_session_records VALUES ('{}'),('{}'),('{}');",
            quoted(&record(MAIN, "The build")),
            quoted(&record(GONE, "Old work")),
            quoted(&record("unknown", "No file"))
        ),
    );
    let found = home.found(Tool::Orca);
    assert_eq!(found.projects, [home.at("work/app")]);
    let commands: Vec<_> = (found.commands.iter())
        .map(|c| (c.project.clone(), c.name.as_str(), c.command.as_str()))
        .collect();
    assert_eq!(
        commands,
        [
            (Some(home.at("work/app")), "Dev", "npm run dev"),
            (None, "htop", "htop"),
        ]
    );
    let mut names: Vec<_> = (found.sessions.iter())
        .map(|s| (s.title.as_deref().unwrap(), s.project.clone()))
        .collect();
    names.sort();
    // The one whose worktree is gone stays with its project.
    assert_eq!(
        names,
        [
            ("Old work", home.at("work/app")),
            ("The build", home.at("work/app"))
        ]
    );
    let [automation] = &found.automations[..] else {
        panic!("{:?}", found.automations);
    };
    assert!(!automation.enabled && automation.workspace_mode == "worktree");
    assert_eq!(
        (&*automation.schedule_kind, &*automation.time),
        ("daily", "03:15")
    );
    // Added once, switched off, and not again after it is deleted.
    let store = Store::open_monocode(std::path::Path::new(":memory:")).unwrap();
    assert!(store.add_outside_automation(automation).unwrap());
    assert!(!store.add_outside_automation(automation).unwrap());
}

#[test]
fn superset_and_conductor_find_their_sessions_in_the_agents_files() {
    let home = Home::new();
    home.claude(MAIN, "work/app", "Not theirs");
    home.claude(TREE, "work/trees/app-fix", "Theirs");
    let (app, tree) = (home.at("work/app"), home.at("work/trees/app-fix"));
    home.database(
        ".superset/local.db",
        &format!(
            "CREATE TABLE projects(id, main_repo_path, last_opened_at);
             CREATE TABLE worktrees(project_id, path);
             INSERT INTO projects VALUES('p','{app}',5),('q','/gone/away',9);
             INSERT INTO worktrees VALUES('p','{tree}');"
        ),
    );
    home.database(
        &home.support("com.conductor.app/conductor.db"),
        &format!(
            "CREATE TABLE repos(id, root_path);
             CREATE TABLE workspaces(id, repository_id);
             CREATE TABLE sessions(workspace_id, claude_session_id, title);
             INSERT INTO repos VALUES('r','{app}');
             INSERT INTO workspaces VALUES('w','r');
             INSERT INTO sessions VALUES('w','{TREE}','Named'),('w',NULL,'Empty');"
        ),
    );
    for tool in [Tool::Superset, Tool::Conductor] {
        let found = home.found(tool);
        assert_eq!(found.projects, std::slice::from_ref(&app), "{tool:?}");
        let [session] = &found.sessions[..] else {
            panic!("{tool:?}: {:?}", found.sessions);
        };
        assert_eq!(session.id, TREE);
        assert_eq!(session.worktree.as_ref(), Some(&tree));
    }
    assert_eq!(
        home.found(Tool::Conductor).sessions[0].title.as_deref(),
        Some("Named")
    );
}

#[test]
fn editors_give_their_recent_folders_and_cursor_its_chats() {
    let home = Home::new();
    home.write("work/notes/a.txt", "");
    let uri = |path: &str| {
        url::Url::from_file_path(home.at(path))
            .unwrap()
            .to_string()
            .replace('\'', "''")
    };
    let cursor = home.support("Cursor/User");
    home.write(
        &format!("{cursor}/workspaceStorage/ws/workspace.json"),
        &json!({ "folder": uri("work/app") }).to_string(),
    );
    home.database(
        &format!("{cursor}/globalStorage/state.vscdb"),
        &format!(
            r#"CREATE TABLE ItemTable(key TEXT UNIQUE, value BLOB);
            CREATE TABLE cursorDiskKV(key TEXT UNIQUE, value BLOB);
            CREATE TABLE composerHeaders(composerId TEXT PRIMARY KEY, workspaceId TEXT,
              createdAt INTEGER, lastUpdatedAt INTEGER, isArchived INTEGER, isSubagent INTEGER,
              value TEXT);
            INSERT INTO ItemTable VALUES('history.recentlyOpenedPathsList',
              '{{"entries":[{{"folderUri":"{}"}},{{"folderUri":"{}","remoteAuthority":"ssh"}},
                {{"fileUri":"file:///x"}},{{"folderUri":"{}"}}]}}');
            INSERT INTO composerHeaders VALUES
              ('c1','ws',1000,2000,0,0,'{{"name":"Rename it"}}'),
              ('empty','ws',1000,2000,0,0,'{{}}'),('sub','ws',1,2,0,1,'{{}}');
            INSERT INTO cursorDiskKV VALUES
              ('composerData:c1','{{"name":"Rename it","fullConversationHeadersOnly":
                 [{{"bubbleId":"b1"}},{{"bubbleId":"b2"}}]}}'),
              ('bubbleId:c1:b1','{{"type":1,"text":"Rename the class"}}'),
              ('bubbleId:c1:b2','{{"type":2,"text":"Renamed.","toolFormerData":
                 {{"name":"edit_file","toolCallId":"t1","params":"{{}}","result":"ok"}}}}'),
              ('bubbleId:sub:b1','{{"type":1,"text":"x"}}');"#,
            uri("work/trees/app-fix"),
            uri("work/notes"),
            uri("work/notes"),
        ),
    );
    let found = home.found(Tool::Cursor);
    // The worktree is its project.
    assert_eq!(found.projects, [home.at("work/app"), home.at("work/notes")]);
    let [chat] = &found.sessions[..] else {
        panic!("{:?}", found.sessions);
    };
    assert_eq!((chat.kind, chat.updated_at), (Kind::Cursor, 2000));
    let mut store = Store::open_monocode(std::path::Path::new(":memory:")).unwrap();
    let copy = read_outside_session(chat).unwrap();
    store.add_outside_session(chat, copy).unwrap();
    let saved = store.sessions().unwrap().remove(0);
    assert_eq!(saved.title, "Rename it");
    let roles: Vec<String> = (store.load(saved.id).unwrap().rows.into_iter())
        .map(|row| row.role)
        .collect();
    assert_eq!(roles, ["user", "assistant", "tool"]);

    home.database(
        &home.support("Zed/db/0-stable/db.sqlite"),
        &format!(
            "CREATE TABLE workspaces(paths TEXT, remote_connection_id INTEGER, timestamp TEXT);
             INSERT INTO workspaces VALUES('{}',NULL,'2026-01-01'),('{}\n{}',NULL,'2026-02-01'),
               ('/srv/x',1,'2026-03-01'),('',NULL,'2026-04-01');",
            home.at("work/app"),
            home.at("work/notes"),
            home.at("work/gone")
        ),
    );
    if !cfg!(target_os = "linux") {
        assert_eq!(
            home.found(Tool::Zed).projects,
            [home.at("work/notes"), home.at("work/app")]
        );
    }
}

#[test]
fn connections_come_with_what_they_still_need() {
    let home = Home::new();
    home.write(
        &home.support("com.tinyapp.TablePlus/Data/Connections.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><array>
        <dict><key>ConnectionName</key><string>Shop</string><key>Driver</key><string>PostgreSQL</string>
        <key>DatabaseHost</key><string>db.example.com</string><key>DatabasePort</key><string>6432</string>
        <key>DatabaseName</key><string>shop</string><key>DatabaseUser</key><string>ada</string></dict>
        <dict><key>ConnectionName</key><string>Inside</string><key>Driver</key><string>PostgreSQL</string>
        <key>DatabaseHost</key><string>10.0.0.5</string><key>DatabasePort</key><string></string>
        <key>isOverSSH</key><true/><key>ServerAddress</key><string>jump.example.com</string>
        <key>ServerPort</key><string>2222</string><key>ServerUser</key><string>ops</string></dict>
        <dict><key>ConnectionName</key><string>Cache</string><key>Driver</key><string>Redis</string>
        <key>DatabaseHost</key><string>127.0.0.1</string></dict>
        <dict><key>ConnectionName</key><string>Old</string><key>Driver</key><string>MySQL</string></dict>
        </array></plist>"#,
    );
    let found = home.found(Tool::TablePlus).databases;
    let [shop, inside, cache] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!(
        (&*shop.source.name, shop.source.address()),
        ("Shop", "db.example.com:6432".into())
    );
    assert_eq!(shop.missing, [Missing::Password]);
    assert!(shop.source.projects.is_empty() && shop.origin == "TablePlus");
    let tunnel = inside.source.tunnel.as_ref().unwrap();
    assert_eq!(inside.source.host, "127.0.0.1");
    assert!(
        tunnel.command.contains("-p 2222")
            && tunnel
                .command
                .contains(&format!("{}:10.0.0.5:5432", inside.source.port))
            && tunnel.command.ends_with("ops@jump.example.com"),
        "{}",
        tunnel.command
    );
    assert_eq!((cache.source.kind, cache.missing.len()), (DbKind::Redis, 0));

    let dbeaver = Tool::DBeaver.place(std::path::Path::new(""));
    home.write(
        &format!(
            "{}/workspace6/General/.dbeaver/data-sources.json",
            dbeaver.display()
        ),
        r#"{"folders":{},"connections":{
          "postgres-1":{"provider":"postgresql","driver":"postgres-jdbc","name":"Billing",
            "configuration":{"host":"localhost","port":"5433","database":"billing"}},
          "sqlite-1":{"provider":"generic","driver":"sqlite_jdbc","name":"File",
            "configuration":{"database":"/work/a.db"}},
          "mysql-1":{"provider":"mysql","driver":"mysql8","name":"No","configuration":{}}}}"#,
    );
    let found = home.found(Tool::DBeaver).databases;
    let [billing, file] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!(billing.missing, [Missing::User, Missing::Password]);
    assert_eq!(billing.source.port, 5433);
    assert_eq!(file.source.database, "/work/a.db");
}

#[test]
fn insomnia_becomes_collections_without_secrets() {
    let home = Home::new();
    let insomnia = home.support("Insomnia");
    let lines = |docs: &[serde_json::Value]| {
        (docs.iter())
            .map(|doc| format!("{doc}\n"))
            .collect::<String>()
    };
    home.write(
        &format!("{insomnia}/insomnia.Workspace.db"),
        &lines(&[
            json!({"_id": "wrk_1", "name": "Old name"}),
            json!({"_id": "wrk_1", "name": "Shop", "scope": "collection"}),
            json!({"_id": "wrk_2", "name": "Empty"}),
        ]),
    );
    home.write(
        &format!("{insomnia}/insomnia.RequestGroup.db"),
        &lines(&[json!({"_id": "fld_1", "parentId": "wrk_1", "name": "Orders"})]),
    );
    home.write(
        &format!("{insomnia}/insomnia.Request.db"),
        &lines(&[
            json!({"_id": "req_1", "parentId": "fld_1", "name": "List", "method": "POST",
                "url": "{{ _.base }}/orders?api_key=abc123",
                "headers": [{"name": "X-Api-Key", "value": "hunter2"},
                            {"name": "Accept", "value": "text/plain"}],
                "parameters": [{"name": "page", "value": "1"}],
                "body": {"mimeType": "application/json", "text": "{\"a\": 1, \"max_tokens\": 64, \"id\": {{id}}, \"refresh_token\": \"r3fresh\", \"note\": \"eyJhbGciOiJIUzI1NiJ9.eyJzdWIi.c2ln\", \"pass\": \"{{password}}\"}"},
                "authentication": {"type": "bearer", "token": "sk-live-1"}}),
            json!({"_id": "req_2", "parentId": "wrk_1", "name": "Me", "method": "GET",
                "url": "{{base}}/me", "authentication": {"type": "bearer", "token": "{{ _.token }}"}}),
            json!({"_id": "req_3", "parentId": "wrk_1", "name": "Gone", "url": "x"}),
            json!({"_id": "req_3", "$$deleted": true}),
        ]),
    );
    home.write(
        &format!("{insomnia}/insomnia.Environment.db"),
        &lines(&[
            json!({"_id": "env_1", "parentId": "wrk_1", "name": "Base",
                "data": {"base": "https://x", "token": "t0p", "db": {"name": "n"}}}),
            json!({"_id": "env_2", "parentId": "env_1", "name": "Staging",
                "data": {"base": "https://staging"}}),
        ]),
    );
    let found = home.found(Tool::Insomnia);
    let [shop] = &found.collections[..] else {
        panic!("{:?}", found.collections);
    };
    assert_eq!((&*shop.name, shop.requests), ("Shop", 2));
    for secret in ["abc123", "hunter2", "sk-live-1", "r3fresh", "eyJhbG"] {
        assert!(!shop.json.contains(secret), "{secret} is in {}", shop.json);
    }
    assert!(shop.json.contains("{{base}}/orders") && shop.json.contains("{{token}}"));
    let collection = crate::api::Collection::parse(&shop.json).unwrap();
    let list = collection.request(&[0, 0]).unwrap();
    assert_eq!((&*list.name, &*list.method), ("List", "POST"));
    assert!(list.query.iter().any(|q| q.key == "page" && q.value == "1"));
    assert!(
        matches!(&list.body, crate::api::Body::Raw { text, .. } if text.contains("\"a\": 1, \"max_tokens\": 64, \"id\": {{id}}, \"refresh_token\": \"\"")
            && text.contains("{{password}}"))
    );
    let [staging] = &found.environments[..] else {
        panic!("{:?}", found.environments);
    };
    assert_eq!(
        (&*staging.name, staging.collection),
        ("Shop Staging", Some(0))
    );
    let values = crate::api::Environment::parse(&staging.json)
        .unwrap()
        .values();
    let value = |key: &str| values.iter().find(|v| v.key == key).unwrap();
    assert_eq!(value("base").value, "https://staging");
    assert_eq!(value("db.name").value, "n");
    assert!(value("token").value.is_empty() && value("token").secret);
}

#[test]
fn an_exported_file_is_read_whichever_kind_it_is() {
    let home = Home::new();
    let read = |text: &str| {
        home.write("export.json", text);
        read_file(&home.root().join("export.json"))
    };
    let found = read(
        r#"{"info":{"name":"Shop","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
        "item":[{"name":"Me","request":{"method":"GET","url":"https://x/me",
          "auth":{"type":"basic","basic":[{"key":"username","value":"ada"},{"key":"password","value":"pw1"}]}},
          "response":[{"body":"session=1"}]}]}"#,
    )
    .unwrap();
    let json = &found.collections[0].json;
    assert!(json.contains("ada") && !json.contains("pw1") && !json.contains("session=1"));
    // Postman's own dump, in its first format.
    let found = read(
        r#"{"version":1,"collections":[{"id":"c","name":"Old","order":["r1"],"folders_order":["f"],
          "folders":[{"id":"f","name":"Inner","order":["r2"]}],
          "requests":[{"id":"r1","name":"One","method":"GET","url":"https://x?a=1","headers":"A: b\n"},
            {"id":"r2","name":"Two","method":"POST","url":"https://y","dataMode":"raw","rawModeData":"{}"}]}],
          "environments":[{"name":"Dev","values":[{"key":"host","value":"h"},{"key":"k","value":"v","type":"secret"}]}]}"#,
    )
    .unwrap();
    assert_eq!(found.collections[0].requests, 2);
    assert!(found.environments[0].json.contains("\"h\""));
    assert!(!found.environments[0].json.contains("\"v\""));
    for odd in ["", "[]", "{}", r#"{"name":"package","version":"1"}"#] {
        assert!(read(odd).is_err(), "{odd}");
    }
}

/// What this computer's own tools hold, by count alone:
/// `cargo test -p socode-core this_computer -- --ignored --nocapture`.
#[test]
#[ignore]
fn this_computer() {
    let start = std::time::Instant::now();
    let found = find(&crate::accounts::home().unwrap());
    println!("read in {:?}", start.elapsed());
    for (tool, found) in &found {
        println!(
            "{:12} projects {:3} sessions {:4} commands {} automations {} shortcuts {} \
             collections {} environments {} databases {}",
            tool.label(),
            found.projects.len(),
            found.sessions.len(),
            found.commands.len(),
            found.automations.len(),
            found.shortcuts.len(),
            found.collections.len(),
            found.environments.len(),
            found.databases.len()
        );
        // A few of each, read whole.
        let start = std::time::Instant::now();
        let copies: Vec<_> = (found.sessions.iter().take(12))
            .map(read_outside_session)
            .collect();
        let resumed = (copies.iter().flatten()).filter(|c| c.resumable()).count();
        if !copies.is_empty() {
            println!(
                "{:12} {} of {} read, {resumed} can go on, {:?}",
                "",
                copies.iter().flatten().count(),
                copies.len(),
                start.elapsed()
            );
        }
    }
}
