//! The artifacts a chat published, and the one way each of them opens: as a
//! tab of the chat's side panel.
use super::session_menu::Output;
use super::*;
use crate::{
    artifact::{self, Published},
    review::ReviewTab,
};
use std::path::Path;

/// The publish of an artifact the shell knows of.
pub(super) struct Seen {
    call: String,
    title: Option<String>,
}

impl Shell {
    /// What `host` published, newest first and each artifact once, with the
    /// transcript row and the id of the call.
    fn published_by(&self, host: i64, cx: &App) -> Vec<(usize, String, Published)> {
        let Some(view) = self.sessions.get(&host) else {
            return Vec::new();
        };
        let mut made: Vec<(usize, String, Published)> = Vec::new();
        let rows = view.read(cx).transcript.read(cx).history_rows();
        for (at, row) in (rows.iter().enumerate()).filter(|(_, row)| row.role == "tool") {
            // The name is near the start, so other calls' long results are
            // not read on every draw.
            let named = (row.text.split_once("\"name\":\""))
                .is_some_and(|(_, rest)| rest.starts_with("Artifact\""));
            if !named {
                continue;
            }
            let Ok(call) = serde_json::from_str::<socode_core::tool::ToolCall>(&row.text) else {
                continue;
            };
            let Some(mut new) = artifact::published(&call) else {
                continue;
            };
            let folder = Path::new(self.session_working_copy(host, cx));
            new.path = folder.join(&new.path).to_string_lossy().into_owned();
            made.retain(|(.., old)| !artifact::same_address(&old.url, &new.url));
            made.push((at, call.id, new));
        }
        made.reverse();
        made
    }

    pub(super) fn artifacts(&self, host: i64, cx: &App) -> Vec<Output> {
        (self.published_by(host, cx).into_iter())
            .map(|(row, _, made)| {
                let title = (self.artifacts_seen.get(&(host, made.url.clone())))
                    .and_then(|seen| seen.title.clone())
                    .unwrap_or_else(|| artifact::title(&made.path, None));
                Output::Artifact {
                    tooltip: made.description.unwrap_or_else(|| made.url.clone()),
                    url: made.url,
                    path: made.path,
                    row,
                    title,
                }
            })
            .collect()
    }

    /// Opens the artifact at `address` if `host` published it.
    pub(super) fn open_artifact(
        &mut self,
        host: i64,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let found = (self.artifacts(host, cx).into_iter()).find_map(|output| match output {
            Output::Artifact {
                url, path, title, ..
            } if artifact::same_address(&url, address) => Some((url, path, title)),
            _ => None,
        });
        let Some((url, path, title)) = found else {
            return false;
        };
        let tab = ReviewTab::Artifact {
            cwd: self.session_working_copy(host, cx).to_owned(),
            url,
            path,
            title,
        };
        self.focus_pane(host, window, cx);
        self.open_review_tab(tab, OpenIn::default(), window, cx);
        true
    }

    /// After a change in `host`'s chat: what it published anew gets its title
    /// from the file, and an open tab of it shows the new version.
    pub(super) fn sync_artifacts(&mut self, host: i64, cx: &mut Context<Self>) {
        if !self.session_panel_on() {
            return;
        }
        for (_, call, made) in self.published_by(host, cx) {
            let key = (host, made.url.clone());
            let old = self.artifacts_seen.get(&key);
            if old.is_some_and(|seen| seen.call == call) {
                continue;
            }
            if old.is_some() {
                for review in self.reviews.values() {
                    review.update(cx, |r, cx| r.republished(&made.url, &made.path, cx));
                }
            }
            let title = old.and_then(|seen| seen.title.clone());
            self.artifacts_seen
                .insert(key.clone(), Seen { call, title });
            if !artifact::is_html(&made.path) {
                continue;
            }
            let work = cx.background_executor().spawn(async move {
                let page = std::fs::read(&made.path).ok()?;
                Some(artifact::title(
                    &made.path,
                    Some(&String::from_utf8_lossy(&page)),
                ))
            });
            cx.spawn(async move |this, cx| {
                let title = work.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(seen) = this.artifacts_seen.get_mut(&key) {
                        seen.title = title;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    pub(super) fn artifact_items(&self, host: i64, cx: &App) -> Vec<MenuAction> {
        (self.artifacts(host, cx).into_iter())
            .filter_map(|output| match output {
                Output::Artifact { url, title, .. } => {
                    Some(MenuAction::new(url, title).icon(artifact::ICON))
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn artifacts_menu(
        &self,
        host: i64,
        cx: &App,
    ) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        let items = self.artifact_items(host, cx).into_iter().map(Into::into);
        (
            "Artifacts".into(),
            items.collect(),
            280.,
            MenuStyle::Explorer,
        )
    }
}

#[cfg(test)]
#[path = "artifacts_tests.rs"]
mod tests;
