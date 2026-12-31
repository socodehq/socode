//! SOCode's own copy of the artifacts chats published. The list is in the
//! native sidecar, so the shared desktop schema is untouched; the contents are
//! files in `<database>.artifacts/<artifact>/<version>.<type>` beside the
//! database, which keeps megabytes of pages out of it and of its backups.
//! Unlike a conversation's own files they stay when the conversation goes.
use super::{Session, Store};
use crate::artifacts::{address, Artifact, Found, Version, KEEP_VERSIONS};
use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};

/// A version stays listed without its `file`: its call is known then, and
/// neither a removed artifact nor a dropped version comes back with the chat.
const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS artifacts(
    id INTEGER PRIMARY KEY, address TEXT NOT NULL UNIQUE, path TEXT NOT NULL,
    project TEXT NOT NULL, session_id INTEGER NOT NULL, title TEXT NOT NULL,
    description TEXT, private INTEGER NOT NULL, removed INTEGER NOT NULL DEFAULT 0);
  CREATE TABLE IF NOT EXISTS artifact_versions(
    artifact INTEGER NOT NULL, number INTEGER NOT NULL, call TEXT NOT NULL UNIQUE,
    at INTEGER NOT NULL, file TEXT, PRIMARY KEY(artifact, number));";

fn sql<T>(result: rusqlite::Result<T>) -> Result<T, String> {
    result.map_err(|e| e.to_string())
}

impl Store {
    fn artifacts_db(&self) -> Result<Option<&Connection>, String> {
        let Some(conn) = self.native_db() else {
            return Ok(None);
        };
        sql(conn.execute_batch(SCHEMA))?;
        Ok(Some(conn))
    }

    fn artifact_dir(&self, id: i64) -> Option<PathBuf> {
        Some(self.companion(".artifacts")?.join(id.to_string()))
    }

    /// Keeps what `session` published at `now`, unless the call is known.
    pub fn save_artifact(&self, session: &Session, found: &Found, now: u64) -> Result<(), String> {
        let Some(conn) = self.artifacts_db()? else {
            return Ok(());
        };
        let made = &found.made;
        let known = sql(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM artifact_versions WHERE call=?1)",
            [&found.call],
            |r| r.get(0),
        ))?;
        if known {
            // The chat changed the document since.
            return match made.is_document() && found.content.is_none() {
                true => self.drop_document(conn, &found.call),
                false => Ok(()),
            };
        }
        let tx = sql(conn.unchecked_transaction())?;
        if made.is_document() {
            // Only the call that made it says more than that it is there.
            let listed = "SELECT id FROM artifacts WHERE address=?1";
            if made.title.is_some() {
                sql(tx.execute(
                    &format!("DELETE FROM artifact_versions WHERE artifact=({listed})"),
                    [address(&made.url)],
                ))?;
            } else if sql(tx.prepare(listed))?
                .exists([address(&made.url)])
                .map_err(|e| e.to_string())?
            {
                return Ok(());
            }
        }
        let page = (found.content.as_deref()).map(String::from_utf8_lossy);
        let name = made.name(page.as_deref());
        sql(tx.execute(
            "INSERT OR IGNORE INTO artifacts(address,path,project,session_id,title,private)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                address(&made.url),
                made.path,
                session.cwd,
                session.id,
                name,
                made.private
            ],
        ))?;
        let (id, newest): (i64, u32) = sql(tx.query_row(
            "SELECT id,COALESCE((SELECT MAX(number) FROM artifact_versions WHERE artifact=id),0)
             FROM artifacts WHERE address=?1",
            [address(&made.url)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ))?;
        let taken = |number: &u32| -> Result<bool, String> {
            sql(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM artifact_versions WHERE artifact=?1 AND number=?2)",
                params![id, number],
                |r| r.get(0),
            ))
        };
        let number = match made.version {
            Some(number) if !taken(&number)? => number,
            _ => newest + 1,
        };
        if number > newest {
            sql(tx.execute(
                "UPDATE artifacts SET path=?2,project=?3,session_id=?4,private=?5,removed=0,
                 title=CASE WHEN ?6 OR title='' THEN ?7 ELSE title END,
                 description=COALESCE(?8,description) WHERE id=?1",
                params![
                    id,
                    made.path,
                    session.cwd,
                    session.id,
                    made.private,
                    page.is_some() || made.title.is_some(),
                    name,
                    made.description
                ],
            ))?;
        }
        let file = match (&found.content, self.artifact_dir(id)) {
            (Some(content), Some(dir)) => {
                let extension = (Path::new(&made.path).extension())
                    .and_then(|e| e.to_str())
                    .filter(|e| e.bytes().all(|b| b.is_ascii_alphanumeric()))
                    .unwrap_or(if made.path.is_empty() { "md" } else { "txt" });
                let file = format!("{number}.{}", extension.to_ascii_lowercase());
                write_copy(&dir, &file, content).map_err(|e| e.to_string())?;
                Some(file)
            }
            _ => None,
        };
        sql(tx.execute(
            "INSERT INTO artifact_versions(artifact,number,call,at,file) VALUES(?1,?2,?3,?4,?5)",
            params![id, number, found.call, found.at.unwrap_or(now) as i64, file],
        ))?;
        self.drop_old_versions(&tx, id)?;
        sql(tx.commit())
    }

    fn drop_document(&self, conn: &Connection, call: &str) -> Result<(), String> {
        let id = sql(conn.query_row(
            "UPDATE artifact_versions SET file=NULL WHERE call=?1 RETURNING artifact",
            [call],
            |r| r.get(0),
        ))?;
        match self.artifact_dir(id).filter(|dir| dir.exists()) {
            Some(dir) => std::fs::remove_dir_all(dir).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    fn drop_old_versions(&self, conn: &Connection, id: i64) -> Result<(), String> {
        let Some(dir) = self.artifact_dir(id) else {
            return Ok(());
        };
        let mut query = sql(conn.prepare(
            "SELECT number,file FROM artifact_versions WHERE artifact=?1 AND file IS NOT NULL
             ORDER BY number DESC LIMIT -1 OFFSET ?2",
        ))?;
        let old = sql(query.query_map(params![id, KEEP_VERSIONS as i64], |r| {
            Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?))
        }))?;
        for row in old {
            let (number, file) = sql(row)?;
            let _ = std::fs::remove_file(dir.join(file));
            sql(conn.execute(
                "UPDATE artifact_versions SET file=NULL WHERE artifact=?1 AND number=?2",
                params![id, number],
            ))?;
        }
        Ok(())
    }

    /// Every artifact, the one published last first.
    pub fn artifacts(&self) -> Result<Vec<Artifact>, String> {
        let Some(conn) = self.artifacts_db()? else {
            return Ok(Vec::new());
        };
        let mut query = sql(conn.prepare(
            "SELECT id,address,path,project,session_id,title,description,private,number,at,file
             FROM artifacts JOIN artifact_versions ON artifact=id
             WHERE removed=0 ORDER BY id,number DESC",
        ))?;
        let rows = sql(query.query_map([], |r| {
            let id = r.get(0)?;
            let file: Option<String> = r.get(10)?;
            let version = Version {
                number: r.get(8)?,
                at: r.get::<_, i64>(9)?.max(0) as u64,
                file: file
                    .and_then(|file| Some(self.artifact_dir(id)?.join(file)))
                    .filter(|file| file.is_file()),
            };
            Ok(Artifact {
                id,
                url: r.get(1)?,
                path: r.get(2)?,
                project: r.get(3)?,
                session: r.get(4)?,
                title: r.get(5)?,
                description: r.get(6)?,
                private: r.get(7)?,
                versions: vec![version],
            })
        }))?;
        let mut all: Vec<Artifact> = Vec::new();
        for row in rows {
            let next = sql(row)?;
            match all.last_mut() {
                Some(last) if last.id == next.id => last.versions.extend(next.versions),
                _ => all.push(next),
            }
        }
        all.sort_by_key(|artifact| std::cmp::Reverse(artifact.versions[0].at));
        Ok(all)
    }

    /// Deletes SOCode's copy. claude.ai is not told.
    pub fn remove_artifact(&self, id: i64) -> Result<(), String> {
        let Some(conn) = self.artifacts_db()? else {
            return Ok(());
        };
        if let Some(dir) = self.artifact_dir(id).filter(|dir| dir.exists()) {
            std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tx = sql(conn.unchecked_transaction())?;
        sql(tx.execute(
            "UPDATE artifact_versions SET file=NULL WHERE artifact=?1",
            [id],
        ))?;
        sql(tx.execute(
            "UPDATE artifacts SET removed=1,title='',description=NULL WHERE id=?1",
            [id],
        ))?;
        sql(tx.commit())
    }

    /// A copy of `content` under `name` for another app to take. It replaces
    /// the last one, and goes when the app starts again.
    pub fn share_file(&self, name: &str, content: &[u8]) -> Result<PathBuf, String> {
        self.clear_shared_files()?;
        let dir = self.shared_files().ok_or("There is no place for a copy")?;
        std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(dir.join(name), content))
            .map_err(|e| e.to_string())?;
        Ok(dir.join(name))
    }

    pub fn clear_shared_files(&self) -> Result<(), String> {
        match self.shared_files().filter(|dir| dir.exists()) {
            Some(dir) => std::fs::remove_dir_all(dir).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    fn shared_files(&self) -> Option<PathBuf> {
        Some(self.companion(".artifacts")?.join("shared"))
    }
}

/// Read-only, so that an editor showing a copy does not change it.
fn write_copy(dir: &Path, name: &str, content: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let part = dir.join(format!(".{name}.part"));
    let _ = std::fs::remove_file(&part);
    std::fs::write(&part, content)?;
    let mut permissions = std::fs::metadata(&part)?.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&part, permissions)?;
    std::fs::rename(part, dir.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        artifacts::{fill, Published, MAX_BYTES},
        tool::{ToolCall, ToolState},
        transcript::Row,
    };
    use serde_json::json;
    use std::sync::Mutex;
    use tempfile::TempDir;

    const PLAN: &str = "https://claude.ai/artifact/plan-1";

    fn open() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_monocode(&dir.path().join("socode.db")).unwrap();
        (dir, store)
    }

    fn found(call: &str, url: &str, version: u32, content: Option<&str>) -> Found {
        Found {
            call: call.into(),
            made: Published {
                url: url.into(),
                path: "/work/plan.html".into(),
                title: None,
                text: None,
                description: Some("Seven days".into()),
                version: Some(version),
                private: true,
            },
            at: Some(u64::from(version)),
            content: content.map(|c| c.as_bytes().to_vec()),
        }
    }

    fn texts(artifact: &Artifact) -> Vec<(u32, Option<String>)> {
        (artifact.versions.iter())
            .map(|v| {
                let text = |file: &PathBuf| std::fs::read_to_string(file).unwrap();
                (v.number, v.file.as_ref().map(text))
            })
            .collect()
    }

    #[test]
    fn versions_are_kept_once_and_the_newest_names_the_artifact() {
        let (_dir, mut store) = open();
        let chat = store.create("claude", "/work").unwrap();
        let other = store.create("claude", "/other").unwrap();
        let second = found("b", PLAN, 2, Some("<title>Second</title>"));
        store.save_artifact(&chat, &second, 9).unwrap();
        store.save_artifact(&chat, &second, 9).unwrap();
        // An older one found later changes nothing but the list.
        let first = found("a", &format!("{PLAN}?x=1"), 1, Some("<title>First</title>"));
        store.save_artifact(&other, &first, 9).unwrap();
        let all = store.artifacts().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].title.as_str(), all[0].session), ("Second", chat.id));
        assert_eq!((all[0].project.as_str(), all[0].private), ("/work", true));
        assert_eq!(
            texts(&all[0]),
            [
                (2, Some("<title>Second</title>".into())),
                (1, Some("<title>First</title>".into()))
            ]
        );
        let copy = all[0].versions[0].file.as_ref().unwrap();
        assert!(std::fs::metadata(copy).unwrap().permissions().readonly());

        // The chat goes, the artifact stays.
        store.delete(chat.id).unwrap();
        assert_eq!(store.artifacts().unwrap(), all);
        // The shared desktop database has no table of it.
        let desktop = Connection::open(store.path.clone()).unwrap();
        let tables: i64 = desktop
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'artifact%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 0);
    }

    #[test]
    fn old_versions_lose_their_copy_and_stay_listed() {
        let (_dir, store) = open();
        let chat = store.create("claude", "/work").unwrap();
        for n in 1..=KEEP_VERSIONS as u32 + 2 {
            let next = found(&n.to_string(), PLAN, n, Some("x"));
            store.save_artifact(&chat, &next, 0).unwrap();
        }
        let all = store.artifacts().unwrap();
        let kept = (all[0].versions.iter()).filter(|v| v.file.is_some());
        assert_eq!(kept.count(), KEEP_VERSIONS);
        assert!(all[0].versions[KEEP_VERSIONS].file.is_none());
        let folder = all[0].versions[0].file.as_ref().unwrap().parent().unwrap();
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), KEEP_VERSIONS);
        // Copies deleted by hand are not claimed to be there.
        std::fs::remove_dir_all(folder).unwrap();
        let all = store.artifacts().unwrap();
        assert!(all[0].versions.iter().all(|v| v.file.is_none()));
    }

    #[test]
    fn a_removed_artifact_comes_back_only_when_published_again() {
        let (_dir, store) = open();
        let chat = store.create("claude", "/work").unwrap();
        let first = found("a", PLAN, 1, Some("<title>First</title>"));
        store.save_artifact(&chat, &first, 0).unwrap();
        let made = store.artifacts().unwrap().remove(0);
        let copy = made.versions[0].file.clone().unwrap();
        store.remove_artifact(made.id).unwrap();
        assert!(!copy.exists() && !copy.parent().unwrap().exists());
        store.save_artifact(&chat, &first, 0).unwrap();
        assert!(store.artifacts().unwrap().is_empty());

        store
            .save_artifact(&chat, &found("b", PLAN, 2, None), 0)
            .unwrap();
        let all = store.artifacts().unwrap();
        assert_eq!(all[0].title, "plan");
        assert_eq!(texts(&all[0]), [(2, None), (1, None)]);
    }

    #[test]
    fn only_the_last_shared_file_is_kept() {
        let (_dir, store) = open();
        let first = store.share_file("One.html", b"1").unwrap();
        let second = store.share_file("Two.html", b"2").unwrap();
        assert!(!first.exists());
        assert_eq!(std::fs::read(&second).unwrap(), b"2");
        store.clear_shared_files().unwrap();
        assert!(!second.exists());
    }

    fn tool(id: &str, name: &str, input: serde_json::Value, output: String) -> Row {
        let mut call = ToolCall::new(id, name);
        call.input = input.to_string();
        call.output = output;
        call.state = ToolState::Completed;
        Row {
            role: "tool".into(),
            text: serde_json::to_string(&call).unwrap(),
            first: true,
            sent_at: None,
        }
    }

    const DOC: &str = "https://claude.ai/artifact/trip-3";

    /// A Claude Docs call about the document at [`DOC`].
    fn docs(id: &str, name: &str, input: serde_json::Value) -> Row {
        let answer = json!({"verdict": "ok", "frame": {"url": DOC, "artifactUrl": DOC}});
        let name = format!("mcp__claude_ai_Claude_Docs__{name}");
        tool(id, &name, input, format!("{answer}\n\nMore for the agent."))
    }

    fn made_of(markdown: &str) -> serde_json::Value {
        let made = json!({"name": "Trip notes", "doc": {"markdown": markdown}});
        json!({"batch": [], "container": {"kind": "project", "create": made}})
    }

    #[test]
    fn a_second_look_adds_what_has_no_file_and_nothing_twice() {
        let (_dir, mut store) = open();
        let chat = store.create("claude", "/work").unwrap();
        let file = json!({"file_path": "/work/plan.html"});
        let plan = format!("Published /work/plan.html at {PLAN} (Version 1, private)");
        let board = "Published at https://claude.ai/artifact/board-2 (Version 1, version id 0a)";
        let rows = [
            tool("a", "Artifact", file.clone(), plan),
            tool(
                "b",
                "Artifact",
                json!({"title": "Team board"}),
                board.into(),
            ),
            docs("c", "batch", made_of("# Trip\n\nMonday.")),
            docs("d", "read", json!({"ref": {}})),
        ];
        store.write_rows(chat.id, 0, &rows).unwrap();
        // Another chat read it, too.
        let other = store.create("claude", "/other").unwrap();
        let read = docs("e", "read", json!({"ref": {}}));
        store.write_rows(other.id, 0, &[read]).unwrap();
        // The first look is over, and what it found was removed.
        let first = found("a", PLAN, 1, Some("<title>Plan</title>"));
        store.save_artifact(&chat, &first, 0).unwrap();
        store
            .save_artifact(&chat, &found("z", PLAN, 2, None), 0)
            .unwrap();
        store.save_setting("artifact-library-filled", "1").unwrap();

        let store = Mutex::new(store);
        for _ in 0..2 {
            fill(&store).unwrap();
            let mut all = store.lock().unwrap().artifacts().unwrap();
            all.sort_by(|a, b| a.title.cmp(&b.title));
            let listed: Vec<_> = (all.iter())
                .map(|a| (a.title.as_str(), a.session, texts(a)))
                .collect();
            assert_eq!(
                listed,
                [
                    (
                        "Plan",
                        chat.id,
                        vec![(2, None), (1, Some("<title>Plan</title>".into()))]
                    ),
                    ("Team board", chat.id, vec![(1, None)]),
                    (
                        "Trip notes",
                        chat.id,
                        vec![(1, Some("# Trip\n\nMonday.".into()))]
                    ),
                ]
            );
        }
    }

    #[test]
    fn a_document_that_is_changed_loses_its_copy_and_stays() {
        let (_dir, store) = open();
        let chat = store.create("claude", "/work").unwrap();
        let mut whole = found("c", DOC, 1, Some("# Trip"));
        whole.made = Published {
            url: DOC.into(),
            title: Some("Trip notes".into()),
            ..Default::default()
        };
        store.save_artifact(&chat, &whole, 0).unwrap();
        let copy = store.artifacts().unwrap()[0].versions[0].file.clone();
        assert!(copy
            .as_ref()
            .is_some_and(|copy| copy.extension().unwrap() == "md"));
        whole.content = None;
        for _ in 0..2 {
            store.save_artifact(&chat, &whole, 0).unwrap();
        }
        assert!(!copy.unwrap().exists());
        let all = store.artifacts().unwrap();
        assert_eq!((all.len(), texts(&all[0])), (1, vec![(1, None)]));
        // Removed, it does not come back for being read.
        store.remove_artifact(all[0].id).unwrap();
        whole.call = "r".into();
        whole.made.title = None;
        store.save_artifact(&chat, &whole, 0).unwrap();
        assert!(store.artifacts().unwrap().is_empty());
    }

    #[test]
    fn stored_chats_fill_the_library_once() {
        let (dir, mut store) = open();
        let folder = dir.path().to_string_lossy().into_owned();
        std::fs::write(dir.path().join("here.html"), "<title>Here</title>").unwrap();
        let big = std::fs::File::create(dir.path().join("big.html")).unwrap();
        big.set_len(MAX_BYTES + 1).unwrap();
        let publish = |name: &str| {
            let path = format!("{folder}/{name}.html");
            let output = format!(
                "Published {path} at https://claude.ai/artifact/{name} (Version 1, private)"
            );
            tool(name, "Artifact", json!({"file_path": path}), output)
        };
        let lost = json!({"file_path": format!("{folder}/lost.html"), "content": "<p>Lost"});
        let rows = [
            Row {
                role: "user".into(),
                text: "Make them".into(),
                first: true,
                sent_at: Some(70),
            },
            tool("w", "Write", lost, String::new()),
            publish("lost"),
            publish("here"),
            publish("gone"),
            publish("big"),
        ];
        let chat = store.create("claude", &folder).unwrap().id;
        store.write_rows(chat, 0, &rows).unwrap();
        store.create("claude", &folder).unwrap();

        let store = Mutex::new(store);
        fill(&store).unwrap();
        let mut all = store.lock().unwrap().artifacts().unwrap();
        all.sort_by(|a, b| a.title.cmp(&b.title));
        let listed: Vec<_> = (all.iter())
            .map(|a| (a.title.as_str(), texts(a).remove(0).1))
            .collect();
        assert_eq!(
            listed,
            [
                ("Here", Some("<title>Here</title>".to_owned())),
                ("big", None),
                ("gone", None),
                ("lost", Some("<p>Lost".to_owned())),
            ]
        );
        assert!(all.iter().all(|a| a.session == chat));

        // Not again.
        store.lock().unwrap().remove_artifact(all[0].id).unwrap();
        let late = tool(
            "late",
            "Artifact",
            json!({"file_path": "/x.html"}),
            format!("Published /x.html at {PLAN} (Version 1, private)"),
        );
        let rows = store.lock().unwrap().load(chat).unwrap().rows.len();
        (store.lock().unwrap().write_rows(chat, rows, &[late])).unwrap();
        fill(&store).unwrap();
        assert_eq!(store.lock().unwrap().artifacts().unwrap().len(), 3);
    }
}
