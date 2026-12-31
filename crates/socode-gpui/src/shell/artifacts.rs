//! The artifacts a chat published, the library that keeps them, and the one
//! way each of them opens: as a tab, of the chat's side panel where there is
//! one.
use super::session_menu::Output;
use super::*;
use crate::{
    artifact::{
        library::{Entry, library},
        library_view::in_project,
    },
    review::ReviewTab,
};
use socode_core::artifacts::{self, Published};
use std::path::Path;

/// Opens the artifact at an address.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = workspace, no_json)]
pub(crate) struct OpenArtifact(pub String);

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = workspace, no_json)]
pub(crate) struct OpenChat(pub i64);

impl Shell {
    /// What `host` published, newest first and each artifact once, with the id
    /// of the call.
    fn published_by(&self, host: i64, cx: &App) -> Vec<(String, Published)> {
        let Some(view) = self.sessions.get(&host) else {
            return Vec::new();
        };
        let mut made: Vec<(String, Published)> = Vec::new();
        let rows = view.read(cx).transcript.read(cx).history_rows();
        for row in rows.iter().filter(|row| row.role == "tool") {
            // The name is near the start, so other calls' long results are
            // not read on every draw.
            let named = (row.text.split_once("\"name\":\""))
                .and_then(|(_, rest)| rest.split('"').next())
                .is_some_and(artifacts::publishes);
            if !named {
                continue;
            }
            let Ok(call) = serde_json::from_str::<socode_core::tool::ToolCall>(&row.text) else {
                continue;
            };
            if artifacts::edits_document(&call) {
                (made.iter_mut()).for_each(|(_, made)| made.text = None);
            }
            let Some(mut new) = artifacts::published(&call) else {
                continue;
            };
            new.url = artifacts::address(&new.url).to_owned();
            if !new.path.is_empty() {
                let folder = Path::new(self.session_working_copy(host, cx));
                new.path = folder.join(&new.path).to_string_lossy().into_owned();
            } else if new.title.is_none() && made.iter().any(|(_, old)| old.url == new.url) {
                continue;
            }
            made.retain(|(_, old)| old.url != new.url);
            made.push((call.id, new));
        }
        made.reverse();
        made
    }

    pub(super) fn artifacts(&self, host: i64, cx: &App) -> Vec<Output> {
        let library = library(cx);
        let library = library.read(cx);
        (self.published_by(host, cx).into_iter())
            .map(|(_, made)| Output::Artifact {
                title: (library.find(&made.url))
                    .map_or_else(|| made.name(None), |artifact| artifact.title.clone()),
                tooltip: made.description.unwrap_or_else(|| made.url.clone()),
                url: made.url,
            })
            .collect()
    }

    /// Opens the artifact at `url`, which the library may not have.
    pub(super) fn open_artifact(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = artifacts::address(url);
        let kept = library(cx).read(cx).entry(url, cx);
        let made = || {
            let chat = self.workspace.active?;
            let (_, made) =
                (self.published_by(chat, cx).into_iter()).find(|(_, made)| made.url == url)?;
            Some((made.url.clone(), made.name(None), made.path))
        };
        let (url, title, path) = kept
            .map(|entry| (entry.url, entry.title, entry.path))
            .or_else(made)
            .unwrap_or_else(|| (url.to_owned(), "Artifact".into(), String::new()));
        let tab = ReviewTab::Artifact {
            cwd: self.workspace.project.clone(),
            url,
            path,
            title,
        };
        self.open_review_tab(tab, OpenIn::default(), window, cx);
    }

    pub(super) fn open_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let front = self
            .workspace
            .active
            .map(|id| self.workspace.session_for_pane(id));
        let tab = ReviewTab::Library {
            cwd: if self.workspace.in_chats() {
                String::new()
            } else {
                self.workspace.project.clone()
            },
            chat: front.filter(|id| self.is_chat(*id)),
        };
        self.open_review_tab(tab, OpenIn::default(), window, cx);
    }

    /// How many artifacts the library opens with.
    pub(super) fn library_count(&self, cx: &App) -> usize {
        let project = &self.workspace.project;
        let shown = |entry: &Entry| self.workspace.in_chats() || in_project(entry, project);
        (library(cx).read(cx).entries(cx).iter())
            .filter(|entry| shown(entry))
            .count()
    }

    pub(crate) fn chat_title(&self, id: i64) -> Option<String> {
        self.session_summaries
            .get(&id)
            .map(|chat| chat.title.clone())
    }

    /// After a change in `host`'s chat: the library keeps what it published
    /// anew.
    pub(super) fn keep_artifacts(&mut self, host: i64, cx: &mut Context<Self>) {
        for (call, made) in self.published_by(host, cx) {
            let key = (host, made.url.clone());
            let seen = (call.clone(), made.text.is_some());
            if self.artifacts_seen.get(&key) == Some(&seen) {
                continue;
            }
            self.artifacts_seen.insert(key, seen);
            let chat = self.session_metadata(host, cx).summary.clone();
            library(cx).update(cx, |library, cx| library.keep(chat, call, made, cx));
        }
    }
}

#[cfg(test)]
#[path = "artifacts_tests.rs"]
mod tests;
