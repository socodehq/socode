//! SOCode's library of artifacts as its views share it: what the chats
//! published, from the store, and the documents Monos wrote, from the roster.
use super::{ICON, Read};
use crate::{
    monos::Monos,
    runtime::{Database, locked},
};
use gpui::{App, AppContext, Context, Entity, Global, Task, WeakEntity};
use socode_core::{
    artifacts::{self, Artifact, Found, Published},
    mono::Document,
    store::Session,
    time::now_ms,
};
use std::path::PathBuf;

const MONO: &str = "mono:";

struct Current(Entity<Library>);
impl Global for Current {}

pub(crate) fn library(cx: &App) -> Entity<Library> {
    cx.global::<Current>().0.clone()
}

pub(crate) struct Library {
    store: Database,
    monos: WeakEntity<Monos>,
    artifacts: Vec<Artifact>,
    /// One change after the other, each read back when it is done.
    work: Task<()>,
}

/// One row of the library.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    /// The address on claude.ai, or a Mono's document.
    pub url: String,
    pub path: String,
    pub title: String,
    pub description: Option<String>,
    pub at: u64,
    pub versions: usize,
    /// SOCode has its content.
    pub saved: bool,
    pub private: bool,
    pub projects: Vec<String>,
    /// Its id in the store and the chat that published it last.
    pub kept: Option<(i64, i64)>,
    pub mono: Option<String>,
}

impl Entry {
    pub(crate) fn icon(&self) -> &'static str {
        if artifacts::is_html(&self.path) {
            "internet"
        } else if artifacts::is_markdown(&self.path) || self.path.is_empty() {
            "file"
        } else {
            ICON
        }
    }
}

/// Where an artifact's content is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    /// The first of these that is still there.
    Files(Vec<PathBuf>),
    Text {
        html: bool,
        text: String,
    },
    /// A Mono's document, by its id in the store.
    Stored {
        html: bool,
        id: String,
    },
}

impl Library {
    /// Makes the app's library, which first takes in what the stored chats
    /// published before there was one.
    pub(crate) fn install(store: Database, monos: WeakEntity<Monos>, cx: &mut App) -> Entity<Self> {
        let library = cx.new(|cx| {
            let mut this = Self {
                store,
                monos,
                artifacts: Vec::new(),
                work: Task::ready(()),
            };
            this.change(
                Task::ready(()),
                |store, _| locked(store)?.clear_shared_files(),
                cx,
            );
            this.change(Task::ready(()), |store, _| artifacts::fill(store), cx);
            this
        });
        cx.set_global(Current(library.clone()));
        library
    }

    /// The data mode's folder, where the browser keeps its profiles too.
    pub(super) fn data_dir(&self) -> Option<PathBuf> {
        Some(locked(&self.store).ok()?.data_dir()?.to_path_buf())
    }

    /// `prepared` starts at once; `work` waits for the changes before it.
    fn change<T: Send + 'static>(
        &mut self,
        prepared: Task<T>,
        work: impl FnOnce(&Database, T) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let before = std::mem::replace(&mut self.work, Task::ready(()));
        let store = self.store.clone();
        self.work = cx.spawn(async move |this, cx| {
            before.await;
            let prepared = prepared.await;
            let listed = cx
                .background_executor()
                .spawn(async move {
                    let done = work(&store, prepared);
                    let listed = locked(&store)?.artifacts();
                    done.and(listed)
                })
                .await;
            let _ = this.update(cx, |this, cx| match listed {
                Ok(listed) if listed != this.artifacts => {
                    this.artifacts = listed;
                    cx.notify();
                }
                Ok(_) => {}
                Err(error) => eprintln!("The artifact library: {error}"),
            });
        });
    }

    /// Keeps what a chat's finished `call` published, as the file is now.
    pub(crate) fn keep(
        &mut self,
        chat: Session,
        call: String,
        mut made: Published,
        cx: &mut Context<Self>,
    ) {
        let path = PathBuf::from(&made.path);
        let text = made.text.take().map(String::into_bytes);
        let content = (cx.background_executor())
            .spawn(async move { text.or_else(|| artifacts::read(&path)) });
        let work = move |store: &Database, content| {
            let found = Found {
                call,
                made,
                at: None,
                content,
            };
            locked(store)?.save_artifact(&chat, &found, now_ms())
        };
        self.change(content, work, cx);
    }

    pub(crate) fn remove(&mut self, id: i64, cx: &mut Context<Self>) {
        let work = move |store: &Database, _| locked(store)?.remove_artifact(id);
        self.change(Task::ready(()), work, cx);
    }

    /// The published artifact at `url`.
    pub(crate) fn find(&self, url: &str) -> Option<&Artifact> {
        (self.artifacts.iter()).find(|artifact| artifacts::same_artifact(&artifact.url, url))
    }

    fn documents(&self, cx: &App) -> Vec<(String, Vec<String>, Document, bool)> {
        let Some(monos) = self.monos.upgrade() else {
            return Vec::new();
        };
        (monos.read(cx).roster.monos.iter())
            .flat_map(|mono| {
                (mono.documents.iter())
                    // A visual is part of its chat, not a page.
                    .filter(|document| document.kind != "visual")
                    .map(|document| {
                        let stored = mono.desktop_document_ids.contains(&document.id);
                        let document = document.clone();
                        (mono.label(), mono.projects.clone(), document, stored)
                    })
            })
            .collect()
    }

    /// All of it, newest first.
    pub(crate) fn entries(&self, cx: &App) -> Vec<Entry> {
        let documents = (self.documents(cx).into_iter()).map(|(mono, projects, document, _)| {
            let kind = if document.kind == "html" {
                "html"
            } else {
                "md"
            };
            Entry {
                url: format!("{MONO}{}", document.id),
                path: format!("{}.{kind}", document.title),
                title: document.title,
                description: Some(document.summary).filter(|text| !text.is_empty()),
                at: document.updated_at,
                versions: 1,
                saved: true,
                private: false,
                projects,
                kept: None,
                mono: Some(mono),
            }
        });
        let mut entries: Vec<_> = (self.artifacts.iter())
            .map(|artifact| Entry {
                url: artifact.url.clone(),
                path: artifact.path.clone(),
                title: artifact.title.clone(),
                description: artifact.description.clone(),
                at: artifact.versions[0].at,
                versions: artifact.versions.len(),
                saved: artifact.versions.iter().any(|v| v.file.is_some()),
                private: artifact.private,
                projects: vec![artifact.project.clone()],
                kept: Some((artifact.id, artifact.session)),
                mono: None,
            })
            .chain(documents)
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.at));
        entries
    }

    pub(crate) fn entry(&self, url: &str, cx: &App) -> Option<Entry> {
        (self.entries(cx).into_iter()).find(|entry| artifacts::same_artifact(&entry.url, url))
    }

    /// Where the content of `url` is, in `version` or else the newest one:
    /// SOCode's copy, then the file it was published from, which only the
    /// newest version may still be in.
    pub(crate) fn source(&self, url: &str, version: Option<u32>, path: &str, cx: &App) -> Source {
        if let Some(id) = url.strip_prefix(MONO) {
            let document = (self.documents(cx).into_iter()).find(|(.., d, _)| d.id == id);
            return match document {
                Some((.., document, stored)) => {
                    let html = document.kind == "html";
                    if stored {
                        Source::Stored {
                            html,
                            id: document.id,
                        }
                    } else {
                        let text = document.body;
                        Source::Text { html, text }
                    }
                }
                None => Source::Files(Vec::new()),
            };
        }
        let file = |path: &str| (!path.is_empty()).then(|| PathBuf::from(path));
        let Some(artifact) = self.find(url) else {
            return Source::Files(file(path).into_iter().collect());
        };
        let at = (version.and_then(|n| artifact.versions.iter().position(|v| v.number == n)))
            .unwrap_or(0);
        let newest = (at == 0).then(|| file(&artifact.path)).flatten();
        Source::Files(
            (artifact.versions[at].file.clone().into_iter())
                .chain(newest)
                .collect(),
        )
    }

    pub(crate) fn read(&self, source: Source, cx: &App) -> Task<Read> {
        let store = self.store.clone();
        (cx.background_executor()).spawn(async move { super::read(source, &store) })
    }

    pub(crate) fn share_file(
        &self,
        name: String,
        content: Vec<u8>,
        cx: &App,
    ) -> Task<Result<PathBuf, String>> {
        let store = self.store.clone();
        (cx.background_executor()).spawn(async move { locked(&store)?.share_file(&name, &content) })
    }
}
