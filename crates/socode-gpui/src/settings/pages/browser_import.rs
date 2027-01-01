//! Browser → "Import from another browser": pick a browser and one of its
//! profiles, choose cookies, passwords, bookmarks and open tabs, and import once. Importing again merges.
use crate::browser::import::{CookieWrite, importer};
use crate::modes::{BrowseUser, user_engine_profile};
use crate::settings::{
    SettingsView, model,
    widgets::{primary_button, secondary_button},
};
use crate::theme::content;
use gpui::{AnyElement, Context, SharedString, Task, div, prelude::*, px};
use socode_browser::profiles::UserProfileId;
use socode_core::browser::import::{
    BookmarkRead, ImportRequest, ImportSummary, ImportedTab, InstalledBrowser, SourceBrowser,
};

#[cfg(test)]
#[path = "browser_import_tests.rs"]
mod tests;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ImportStatus {
    Idle,
    /// What the import is doing.
    Running(String),
    Done {
        lines: Vec<String>,
        notes: Vec<String>,
    },
    Failed(String),
}

pub(crate) struct ImportPanel {
    pub(in crate::settings) open: bool,
    /// The browsers found, once looked for.
    pub(in crate::settings) browsers: Option<Vec<InstalledBrowser>>,
    pub(in crate::settings) browser: Option<SourceBrowser>,
    /// The chosen profile's folder.
    pub(in crate::settings) profile: Option<String>,
    pub(in crate::settings) cookies: bool,
    pub(in crate::settings) passwords: bool,
    /// The source profile's bookmarks, kept as the browser user's pinned
    /// tabs in a folder.
    pub(in crate::settings) bookmarks: bool,
    /// The tabs open in the source profile, opened as the browser user's.
    pub(in crate::settings) tabs: bool,
    /// Into the project's isolated profile rather than a browser user's.
    pub(in crate::settings) into_project: bool,
    /// The browser user whose profile the import goes into; `None`: the
    /// user on screen.
    pub(in crate::settings) into_user: Option<UserProfileId>,
    pub(in crate::settings) status: ImportStatus,
    task: Option<Task<()>>,
}

impl Default for ImportPanel {
    fn default() -> Self {
        ImportPanel {
            open: false,
            browsers: None,
            browser: None,
            profile: None,
            cookies: true,
            passwords: true,
            bookmarks: true,
            tabs: true,
            into_project: false,
            into_user: None,
            status: ImportStatus::Idle,
            task: None,
        }
    }
}

impl ImportPanel {
    fn running(&self) -> bool {
        matches!(self.status, ImportStatus::Running(_))
    }

    fn chosen(&self) -> Option<&InstalledBrowser> {
        let browsers = self.browsers.as_ref()?;
        browsers.iter().find(|b| Some(b.browser) == self.browser)
    }

    /// Picks the first browser and its first profile when the choice is
    /// gone or was never made.
    fn settle_choice(&mut self) {
        let Some(browsers) = &self.browsers else {
            return;
        };
        if !browsers.iter().any(|b| Some(b.browser) == self.browser) {
            self.browser = browsers.first().map(|b| b.browser);
            self.profile = None;
        }
        let profiles = self
            .chosen()
            .map(|b| b.profiles.clone())
            .unwrap_or_default();
        if !profiles
            .iter()
            .any(|p| Some(&p.folder) == self.profile.as_ref())
        {
            self.profile = profiles.first().map(|p| p.folder.clone());
        }
    }
}

impl SettingsView {
    /// Opens the import rows and brings them into view (the command
    /// palette's "Import from Another Browser…").
    pub(crate) fn open_browser_import(&mut self, cx: &mut Context<Self>) {
        self.show_browser_import(cx);
        self.go(
            model::SearchResult {
                section: crate::settings::Section::Browser,
                setting: Some("browser-import"),
                label: "Import from another browser",
            },
            cx,
        );
    }

    fn show_browser_import(&mut self, cx: &mut Context<Self>) {
        self.browser_import.open = true;
        let importer = importer(cx);
        let found = cx
            .background_executor()
            .spawn(async move { importer.discover() });
        self.browser_import.task = Some(cx.spawn(async move |this, cx| {
            let browsers = found.await;
            let _ = this.update(cx, |this, cx| {
                this.browser_import.browsers = Some(browsers);
                this.browser_import.settle_choice();
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The browser user the import goes into, unless it goes into the
    /// project's profile: the one chosen while it is still there, else the
    /// user on screen. `None` without users (the default profile's).
    fn import_user(&self) -> Option<&BrowseUser> {
        let users = &self.ctx.browser_users;
        (self.browser_import.into_user)
            .and_then(|chosen| users.iter().find(|user| user.profile == chosen))
            .or_else(|| users.get(self.ctx.browser_active_user))
    }

    /// The profile the cookies and passwords go to: the project's own, or
    /// the browser user's (Chromium's default for the first user).
    pub(in crate::settings) fn import_target(&self) -> crate::browser::Profile {
        if self.browser_import.into_project && self.ctx.browser_project_isolated {
            crate::browser::Profile::for_project(&socode_core::files::path_key(&self.ctx.cwd))
        } else {
            match self.import_user() {
                Some(user) => user_engine_profile(user.profile),
                None => crate::browser::Profile::Default,
            }
        }
    }

    /// Where the import goes, as the "Import into" select's value.
    fn import_into_value(&self) -> String {
        if self.browser_import.into_project && self.ctx.browser_project_isolated {
            return "project".into();
        }
        match self.import_user() {
            Some(user) => format!("user:{}", user.index),
            None => "shared".into(),
        }
    }

    /// The "Import into" row: a select of the browser users (and the
    /// project's profile when it has one) with more than one user; the
    /// shared or project profile with one user and a project of its own.
    fn import_into_row(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let isolated = self.ctx.browser_project_isolated;
        let project =
            isolated.then(|| format!("{} has its own browser profile.", self.ctx.project_label));
        if self.ctx.browser_users.len() > 1 {
            let mut options: Vec<(String, SharedString, Option<AnyElement>)> =
                (self.ctx.browser_users.iter())
                    .map(|user| {
                        (
                            format!("user:{}", user.index),
                            SharedString::from(user.name.clone()),
                            Some(
                                div()
                                    .size(px(10.))
                                    .rounded_full()
                                    .bg(user.tint.swatch())
                                    .into_any_element(),
                            ),
                        )
                    })
                    .collect();
            if isolated {
                options.push(("project".into(), "This project's profile".into(), None));
            }
            let value = self.import_into_value();
            let note = match project {
                Some(project) => {
                    format!("Each browser user keeps its own cookies and passwords. {project}")
                }
                None => "Each browser user keeps its own cookies and passwords.".into(),
            };
            let select = self.select(
                "browser-import-into-user",
                "Import into",
                &value,
                options,
                Some(208.),
                cx,
                |this, value, cx| {
                    let panel = &mut this.browser_import;
                    panel.into_project = value == "project";
                    if let Some(index) = value.strip_prefix("user:") {
                        panel.into_user = (index.parse::<usize>().ok())
                            .and_then(|index| this.ctx.browser_users.get(index))
                            .map(|user| user.profile);
                    }
                    cx.notify();
                },
            );
            return Some(self.row(None, false, "Import into", Some(note.into()), vec![select]));
        }
        let project = project?;
        let into = if self.browser_import.into_project {
            "project"
        } else {
            "shared"
        };
        Some(self.row(
            None,
            false,
            "Import into",
            Some(project.into()),
            vec![self.segmented(
                "browser-import-into",
                "Import into",
                into,
                &[
                    ("shared", "Shared profile"),
                    ("project", "This project's profile"),
                ],
                cx,
                |this, v, cx| {
                    this.browser_import.into_project = v == "project";
                    cx.notify();
                },
            )],
        ))
    }

    /// Whether the import can bring bookmarks and open tabs: they become a
    /// browser user's, so not when it goes into the project's profile.
    fn import_into_a_user(&self) -> bool {
        !(self.browser_import.into_project && self.ctx.browser_project_isolated)
    }

    fn import_opens_tabs(&self) -> bool {
        self.browser_import.tabs && self.import_into_a_user()
    }

    fn import_keeps_bookmarks(&self) -> bool {
        self.browser_import.bookmarks && self.import_into_a_user()
    }

    pub(in crate::settings) fn run_browser_import(&mut self, cx: &mut Context<Self>) {
        let panel = &self.browser_import;
        let tabs = self.import_opens_tabs();
        let bookmarks = self.import_keeps_bookmarks();
        if panel.running() || !(panel.cookies || panel.passwords || tabs || bookmarks) {
            return;
        }
        let Some(profile) = panel.chosen().and_then(|b| {
            b.profiles
                .iter()
                .find(|p| Some(&p.folder) == panel.profile.as_ref())
                .cloned()
        }) else {
            return;
        };
        let request = ImportRequest {
            profile,
            cookies: panel.cookies,
            passwords: panel.passwords,
            bookmarks,
            tabs,
        };
        let label = request.profile.browser.label();
        let target = self.import_target();
        let user = self.import_user().map(|user| user.profile);
        let root = self
            .browser_root()
            .unwrap_or_else(|| std::env::temp_dir().join("socode-browser"));
        let importer = importer(cx);
        self.browser_import.status =
            ImportStatus::Running(if request.cookies || request.passwords {
                format!(
                    "Reading {label}… macOS may ask to allow access to \"{}\" in the Keychain.",
                    request.profile.browser.keychain_item().0
                )
            } else {
                format!("Reading {label}…")
            });
        self.browser_import.task = Some(cx.spawn(async move |this, cx| {
            let set = |status: ImportStatus, cx: &mut gpui::AsyncApp| {
                let _ = this.update(cx, |this, cx| {
                    this.browser_import.status = status;
                    cx.notify();
                });
            };
            // The shell opens the tabs (Settings has no browser of its own)
            // and answers with how many were new.
            let open_tabs = {
                let this = this.clone();
                async move |tabs: Vec<ImportedTab>, cx: &mut gpui::AsyncApp| {
                    let (opened, count) = async_channel::bounded(1);
                    let _ = this.update(cx, |_, cx| {
                        cx.emit(crate::settings::SettingsEvent::ImportBrowserTabs {
                            user,
                            tabs,
                            opened,
                        })
                    });
                    count.recv().await.unwrap_or_default()
                }
            };
            // The bookmarks too: the shell knows where they go.
            let keep_bookmarks = {
                let this = this.clone();
                async move |bookmarks: BookmarkRead, cx: &mut gpui::AsyncApp| {
                    let (added, count) = async_channel::bounded(1);
                    let _ = this.update(cx, |_, cx| {
                        cx.emit(crate::settings::SettingsEvent::ImportBrowserBookmarks {
                            user,
                            source: label.to_owned(),
                            bookmarks,
                            added,
                        })
                    });
                    (count.recv().await).unwrap_or_else(|_| Err("the browser is not open".into()))
                }
            };
            let status = import_browser_profile(
                importer,
                root,
                target,
                request,
                cx,
                set,
                (keep_bookmarks, open_tabs),
            )
            .await;
            set(status, cx);
        }));
        cx.notify();
    }

    pub(in crate::settings) fn browser_import_rows(
        &mut self,
        first: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let open = self.browser_import.open;
        let mut rows = vec![self.row(
            Some("browser-import"),
            first,
            "Import from another browser",
            Some("Cookies, saved passwords, bookmarks and open tabs from Chrome, Arc, Brave, Dia, Edge or Vivaldi, once; importing again merges, and the newer password wins. Passwords go to Saved passwords below, and bookmarks to a pinned folder named after the browser (Arc's Favorites and pinned tabs arrive as they are). Google sign-ins stay behind: sign in to Google in SOCode directly.".into()),
            vec![
                secondary_button("browser-import-open", "Import…", false, false)
                    .child(if open { "Close" } else { "Import…" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.browser_import.open {
                            this.browser_import.open = false;
                            cx.notify();
                        } else {
                            this.show_browser_import(cx);
                        }
                    }))
                    .into_any_element(),
            ],
        )];
        if !open {
            return rows;
        }
        let panel = &self.browser_import;
        let Some(browsers) = panel.browsers.clone() else {
            rows.push(self.row(None, false, "Looking for browsers…", None, vec![]));
            return rows;
        };
        if browsers.is_empty() {
            rows.push(self.row(
                None,
                false,
                "No browser to import from",
                Some("None of Chrome, Arc, Brave, Dia, Edge or Vivaldi is installed for this user.".into()),
                vec![],
            ));
            return rows;
        }
        let running = panel.running();
        let options: Vec<(&'static str, &str)> = browsers
            .iter()
            .map(|b| (b.browser.id(), b.browser.label()))
            .collect();
        let current = panel.browser.map(|b| b.id()).unwrap_or_default();
        rows.push(self.row(
            None,
            false,
            "Browser",
            None,
            vec![self.segmented(
                "browser-import-browser",
                "Browser",
                current,
                &options,
                cx,
                |this, id, cx| {
                    this.browser_import.browser =
                        SourceBrowser::ALL.into_iter().find(|b| b.id() == id);
                    this.browser_import.settle_choice();
                    cx.notify();
                },
            )],
        ));
        let profiles = panel
            .chosen()
            .map(|b| b.profiles.clone())
            .unwrap_or_default();
        let profile = panel.profile.clone().unwrap_or_default();
        let chosen = profiles.iter().find(|p| p.folder == profile);
        let missing = match chosen {
            Some(p) if !p.has_cookies && !p.has_logins && !p.has_tabs && !p.has_bookmarks => {
                Some("This profile has no cookies, passwords, bookmarks or open tabs.")
            }
            Some(p) if !p.has_cookies && !p.has_logins => {
                Some("This profile has no cookies or passwords.")
            }
            Some(p) if !p.has_logins => Some("This profile has no saved passwords."),
            Some(p) if !p.has_cookies => Some("This profile has no cookies."),
            _ => None,
        };
        rows.push(self.row(
            None,
            false,
            "Profile",
            missing.map(SharedString::from),
            vec![self.select(
                "browser-import-profile",
                "Profile",
                &profile,
                profiles
                    .iter()
                    .map(|p| (p.folder.clone(), SharedString::from(p.name.clone()), None))
                    .collect(),
                Some(208.),
                cx,
                |this, folder, cx| {
                    this.browser_import.profile = Some(folder);
                    cx.notify();
                },
            )],
        ));
        let (cookies, passwords, tabs) = (panel.cookies, panel.passwords, panel.tabs);
        let bookmarks = panel.bookmarks;
        let opens_tabs = self.import_opens_tabs() || self.import_keeps_bookmarks();
        rows.push(self.row(
            None,
            false,
            "What to import",
            None,
            vec![
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .text_size(px(12.))
                        .text_color(content(0.7))
                        .child(div().flex().items_center().gap_2().child("Cookies").child(
                            self.toggle(
                                "browser-import-cookies",
                                "Cookies",
                                cookies,
                                running,
                                cx,
                                |this, on, cx| {
                                    this.browser_import.cookies = on;
                                    cx.notify();
                                },
                            ),
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child("Passwords")
                                .child(self.toggle(
                                    "browser-import-passwords",
                                    "Passwords",
                                    passwords,
                                    running,
                                    cx,
                                    |this, on, cx| {
                                        this.browser_import.passwords = on;
                                        cx.notify();
                                    },
                                )),
                        )
                        .child(div().flex().items_center().gap_2().child("Bookmarks").child(
                            self.toggle(
                                "browser-import-bookmarks",
                                "Bookmarks",
                                bookmarks,
                                running,
                                cx,
                                |this, on, cx| {
                                    this.browser_import.bookmarks = on;
                                    cx.notify();
                                },
                            ),
                        ))
                        .child(div().flex().items_center().gap_2().child("Open tabs").child(
                            self.toggle(
                                "browser-import-tabs",
                                "Open tabs",
                                tabs,
                                running,
                                cx,
                                |this, on, cx| {
                                    this.browser_import.tabs = on;
                                    cx.notify();
                                },
                            ),
                        ))
                        .into_any_element(),
                ],
        ));
        rows.extend(self.import_into_row(cx));
        let status = self.browser_import.status.clone();
        let disabled = running || !(cookies || passwords || opens_tabs) || chosen.is_none();
        let (label, text): (&str, Option<SharedString>) = match &status {
            ImportStatus::Idle => ("Import", None),
            ImportStatus::Running(what) => ("Importing…", Some(what.clone().into())),
            ImportStatus::Done { lines, notes } => (
                "Import again",
                Some(
                    lines
                        .iter()
                        .chain(notes)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n")
                        .into(),
                ),
            ),
            ImportStatus::Failed(why) => ("Try again", Some(why.clone().into())),
        };
        rows.push(
            div()
                .debug_selector(|| "settings-browser-import-status".into())
                .child(self.row(
                    None,
                    false,
                    match status {
                        ImportStatus::Failed(_) => "Import failed",
                        ImportStatus::Done { .. } => "Imported",
                        _ => "",
                    },
                    text,
                    vec![
                            primary_button("browser-import-run", label, disabled)
                                .debug_selector(|| "settings-browser-import-run".into())
                                .child(label.to_owned())
                                .when(!disabled, |d| {
                                    d.on_click(
                                        cx.listener(|this, _, _, cx| this.run_browser_import(cx)),
                                    )
                                })
                                .into_any_element(),
                        ],
                ))
                .into_any_element(),
        );
        rows
    }
}

/// Reads `request`'s profile and keeps its cookies (in `target`, under
/// `root`) and passwords, telling `progress` what it is doing; its
/// bookmarks go to `keep_bookmarks`, which answers with how many it added
/// or why it could not, and its open
/// tabs go to `open_tabs` last, once their cookies are there, which answers
/// with how many it opened. Returns how it ended: `Done` with what it
/// brought over, or `Failed`.
pub(crate) async fn import_browser_profile(
    importer: std::sync::Arc<dyn crate::browser::import::Importer>,
    root: std::path::PathBuf,
    target: crate::browser::Profile,
    request: ImportRequest,
    cx: &mut gpui::AsyncApp,
    progress: impl Fn(ImportStatus, &mut gpui::AsyncApp),
    (keep_bookmarks, open_tabs): (
        impl AsyncFnOnce(BookmarkRead, &mut gpui::AsyncApp) -> Result<usize, String>,
        impl AsyncFnOnce(Vec<ImportedTab>, &mut gpui::AsyncApp) -> usize,
    ),
) -> ImportStatus {
    let reader = importer.clone();
    let read = cx
        .background_executor()
        .spawn(async move { reader.read(&request) })
        .await;
    let data = match read {
        Ok(data) => data,
        Err(e) => return ImportStatus::Failed(e.to_string()),
    };
    let mut summary = ImportSummary::of_read(&data);
    let mut notes = Vec::new();
    if let Some(read) = data.cookies {
        let count = read.cookies.len();
        progress(
            ImportStatus::Running(format!("Writing {count} cookies…")),
            cx,
        );
        let write = cx.update(|cx| importer.write_cookies(&root, &target, read.cookies, cx));
        match write.await {
            Ok(CookieWrite { written, failed }) => {
                summary.cookies_imported = written;
                summary.cookies_failed += failed;
            }
            Err(why) => {
                summary.cookies_failed += count;
                notes.push(format!("Cookies could not be written: {why}"));
            }
        }
        if summary.cookies_google > 0 {
            notes.push(
                "Google and YouTube cookies were left out: sign in to Google in SOCode directly."
                    .into(),
            );
        }
        if summary.cookies_app_bound > 0 {
            notes.push(
                "App-bound cookies (v20) can only be read by the browser that made them.".into(),
            );
        }
    }
    if let Some(read) = data.logins
        && !(read.logins.is_empty() && read.never_save.is_empty())
    {
        progress(
            ImportStatus::Running(format!(
                "Saving {} passwords… macOS may ask to allow SOCode to use its Keychain item.",
                read.logins.len()
            )),
            cx,
        );
        let saved = cx.update(|cx| importer.save_logins(&target, read.logins, read.never_save, cx));
        match saved.await {
            Ok(merge) => {
                summary.logins_added = merge.added;
                summary.logins_updated = merge.updated;
            }
            Err(why) => notes.push(format!("Passwords were read but not saved: {why}")),
        }
    }
    if let Some(read) = data.bookmarks
        && read.pages > 0
    {
        progress(
            ImportStatus::Running(format!("Adding {} bookmarks…", read.pages)),
            cx,
        );
        match keep_bookmarks(read, cx).await {
            Ok(added) => summary.bookmarks_added = added,
            Err(why) => notes.push(format!("Bookmarks were read but not added: {why}")),
        }
    }
    if let Some(read) = data.tabs
        && !read.tabs.is_empty()
    {
        progress(
            ImportStatus::Running(format!("Opening {} tabs…", read.tabs.len())),
            cx,
        );
        summary.tabs_opened = open_tabs(read.tabs, cx).await;
    }
    ImportStatus::Done {
        lines: summary.lines(),
        notes,
    }
}
