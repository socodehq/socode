use super::*;
use crate::browser::import::{Importer, ImporterService, VaultMerge};
use crate::settings::{Preferences, Section, SettingsContext};
use gpui::{
    App, Bounds, TestAppContext, VisualTestContext, WindowBounds, WindowHandle, WindowOptions,
    point, size,
};
use socode_core::browser::import::{
    BookmarkRead, CookieRead, ImportData, ImportError, ImportedBookmark, ImportedCookie,
    ImportedLogin, LoginRead, SameSite, SourceProfile, TabRead,
};
use std::sync::{Arc, Mutex};

/// Two browsers, canned data, and a record of what was asked.
#[derive(Default)]
struct FakeImporter {
    fail: Option<ImportError>,
    requests: Mutex<Vec<ImportRequest>>,
    written: Mutex<usize>,
    saved: Mutex<usize>,
    /// What the password vault says instead of taking the logins.
    vault_refused: Option<String>,
    /// The profiles the cookies and the passwords went into.
    cookies_into: Mutex<Vec<crate::browser::Profile>>,
    logins_into: Mutex<Vec<crate::browser::Profile>>,
}

fn profile(browser: SourceBrowser, folder: &str, name: &str) -> SourceProfile {
    SourceProfile {
        browser,
        name: name.into(),
        folder: folder.into(),
        dir: format!("/fake/{}/{folder}", browser.id()).into(),
        has_cookies: true,
        has_logins: true,
        has_bookmarks: true,
        has_tabs: true,
    }
}

impl Importer for FakeImporter {
    fn discover(&self) -> Vec<InstalledBrowser> {
        [SourceBrowser::Chrome, SourceBrowser::Arc]
            .into_iter()
            .map(|browser| InstalledBrowser {
                browser,
                root: "/fake".into(),
                profiles: vec![
                    profile(browser, "Default", "Me"),
                    profile(browser, "Profile 1", "Work"),
                ],
            })
            .collect()
    }

    fn read(&self, request: &ImportRequest) -> Result<ImportData, ImportError> {
        self.requests.lock().unwrap().push(request.clone());
        if let Some(e) = &self.fail {
            return Err(e.clone());
        }
        let cookie = |name: &str| ImportedCookie {
            name: name.into(),
            value: "v".into(),
            host_key: ".example.com".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: SameSite::Lax,
            expires: None,
            creation: 0,
            last_access: 0,
        };
        Ok(ImportData {
            cookies: request.cookies.then(|| CookieRead {
                cookies: vec![cookie("a"), cookie("b")],
                skipped_google: 1,
                ..Default::default()
            }),
            logins: request.passwords.then(|| LoginRead {
                logins: vec![ImportedLogin {
                    origin: "https://example.com".into(),
                    signon_realm: "https://example.com/".into(),
                    username: "me".into(),
                    password: "pw".into(),
                    created_ms: 1,
                    last_used_ms: 1,
                    password_modified_ms: 1,
                    times_used: 1,
                }],
                never_save: vec!["https://never.example".into()],
                ..Default::default()
            }),
            bookmarks: request.bookmarks.then(|| BookmarkRead {
                bookmarks: vec![
                    ImportedBookmark::Page {
                        title: "Mail".into(),
                        url: "https://mail.example/".into(),
                    },
                    ImportedBookmark::Folder {
                        title: "Work".into(),
                        children: vec![ImportedBookmark::Page {
                            title: "Docs".into(),
                            url: "https://docs.example/".into(),
                        }],
                    },
                ],
                pages: 2,
                skipped_unsupported: 1,
                ..Default::default()
            }),
            tabs: request.tabs.then(|| TabRead {
                tabs: vec![
                    ImportedTab {
                        url: "https://a.example/".into(),
                        title: "A".into(),
                        pinned: false,
                    },
                    ImportedTab {
                        url: "https://b.example/".into(),
                        title: "B".into(),
                        pinned: true,
                    },
                ],
                skipped_unsupported: 1,
                encrypted: false,
            }),
        })
    }

    fn write_cookies(
        &self,
        _: &std::path::Path,
        target: &crate::browser::Profile,
        cookies: Vec<ImportedCookie>,
        _: &mut App,
    ) -> Task<Result<CookieWrite, String>> {
        self.cookies_into.lock().unwrap().push(target.clone());
        *self.written.lock().unwrap() += cookies.len();
        Task::ready(Ok(CookieWrite {
            written: cookies.len(),
            failed: 0,
        }))
    }

    fn save_logins(
        &self,
        target: &crate::browser::Profile,
        logins: Vec<ImportedLogin>,
        _: Vec<String>,
        _: &mut App,
    ) -> Task<Result<VaultMerge, String>> {
        self.logins_into.lock().unwrap().push(target.clone());
        if let Some(why) = &self.vault_refused {
            return Task::ready(Err(why.clone()));
        }
        *self.saved.lock().unwrap() += logins.len();
        Task::ready(Ok(VaultMerge {
            added: logins.len(),
            updated: 0,
        }))
    }
}

fn window(importer: Arc<FakeImporter>, cx: &mut TestAppContext) -> WindowHandle<SettingsView> {
    window_with(importer, SettingsContext::default(), cx)
}

fn window_with(
    importer: Arc<FakeImporter>,
    context: SettingsContext,
    cx: &mut TestAppContext,
) -> WindowHandle<SettingsView> {
    cx.update(|cx| cx.set_global(ImporterService(importer)));
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                // Tall enough that every General row is on screen.
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(1200.), px(6000.)),
                ))),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    let mut view =
                        SettingsView::new(Section::Browser, Preferences::default(), context, cx);
                    view.discovery_task = None;
                    view.discovery_loading = false;
                    view
                })
            },
        )
        .unwrap()
    });
    cx.run_until_parked();
    window
}

/// The bookmarks the import asked to keep: the user, the browser's name
/// and the top nodes.
type BookmarksAsked = Arc<Mutex<Vec<(Option<UserProfileId>, String, usize)>>>;

/// What the import asked to open, and for which browser user.
type TabsAsked = Arc<Mutex<Vec<(Option<UserProfileId>, Vec<ImportedTab>)>>>;

/// Stands in for the shell: takes the tabs the import asks to open and
/// answers that all of them were new.
fn open_tabs_as_the_shell(
    window: WindowHandle<SettingsView>,
    visual: &mut VisualTestContext,
) -> (TabsAsked, gpui::Subscription) {
    let (tabs, _, subscription) = stand_in_for_the_shell(window, visual);
    (tabs, subscription)
}

/// As [`open_tabs_as_the_shell`], and keeps the bookmarks too, answering
/// that one of them was new.
fn stand_in_for_the_shell(
    window: WindowHandle<SettingsView>,
    visual: &mut VisualTestContext,
) -> (TabsAsked, BookmarksAsked, gpui::Subscription) {
    let asked = TabsAsked::default();
    let kept = BookmarksAsked::default();
    let subscription = window
        .update(visual, |_, _, cx| {
            let (asked, kept) = (asked.clone(), kept.clone());
            cx.subscribe(&cx.entity(), move |_, _, event, _| match event {
                crate::settings::SettingsEvent::ImportBrowserTabs { user, tabs, opened } => {
                    asked.lock().unwrap().push((*user, tabs.clone()));
                    let _ = opened.try_send(tabs.len());
                }
                crate::settings::SettingsEvent::ImportBrowserBookmarks {
                    user,
                    source,
                    bookmarks,
                    added,
                } => {
                    (kept.lock().unwrap()).push((*user, source.clone(), bookmarks.bookmarks.len()));
                    let _ = added.try_send(Ok(1));
                }
                _ => {}
            })
        })
        .unwrap();
    (asked, kept, subscription)
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
        .center();
    visual.simulate_click(at, Default::default());
    visual.run_until_parked();
}

#[gpui::test]
fn importing_picks_a_browser_and_reports_what_came_over(cx: &mut TestAppContext) {
    let importer = Arc::new(FakeImporter::default());
    let window = window(importer.clone(), cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    assert!(
        visual.debug_bounds("settings-browser-import-run").is_none(),
        "closed at first"
    );
    window
        .update(visual, |view, _, cx| view.open_browser_import(cx))
        .unwrap();
    visual.run_until_parked();
    window
        .update(visual, |view, _, _| {
            let panel = &view.browser_import;
            assert_eq!(panel.browser, Some(SourceBrowser::Chrome));
            assert_eq!(panel.profile.as_deref(), Some("Default"));
            assert!(panel.cookies && panel.passwords && panel.tabs && panel.bookmarks);
        })
        .unwrap();
    let (tabs_asked, bookmarks_asked, _shell) = stand_in_for_the_shell(window, visual);

    click(visual, "settings-browser-import-browser-arc");
    // Passwords off and on again: the toggles answer.
    click(visual, "settings-toggle-browser-import-passwords");
    window
        .update(visual, |view, _, _| assert!(!view.browser_import.passwords))
        .unwrap();
    click(visual, "settings-toggle-browser-import-passwords");
    click(visual, "settings-browser-import-run");

    let requests = importer.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].profile.browser, SourceBrowser::Arc);
    assert_eq!(requests[0].profile.folder, "Default");
    assert!(requests[0].cookies && requests[0].passwords && requests[0].tabs);
    assert!(requests[0].bookmarks);
    // The bookmarks go to the user on screen, with the browser's name.
    assert_eq!(
        *bookmarks_asked.lock().unwrap(),
        [(None, "Arc".to_owned(), 2)]
    );
    {
        // The tabs go to the user on screen, pinned ones marked.
        let asked = tabs_asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].0, None);
        let urls: Vec<(&str, bool)> = (asked[0].1.iter())
            .map(|tab| (tab.url.as_str(), tab.pinned))
            .collect();
        assert_eq!(
            urls,
            [("https://a.example/", false), ("https://b.example/", true)]
        );
    }
    assert_eq!(*importer.written.lock().unwrap(), 2);
    assert_eq!(*importer.saved.lock().unwrap(), 1);
    // Without users nor a project profile: the shared default profile.
    let default = vec![crate::browser::Profile::Default];
    assert_eq!(*importer.cookies_into.lock().unwrap(), default);
    assert_eq!(*importer.logins_into.lock().unwrap(), default);
    window
        .update(visual, |view, _, _| {
            let ImportStatus::Done { lines, notes } = &view.browser_import.status else {
                panic!("{:?}", view.browser_import.status);
            };
            assert_eq!(
                lines,
                &[
                    "Cookies: 2 imported, 1 skipped (1 Google)".to_owned(),
                    "Passwords: 1 read (1 new, 0 updated), 1 never-save sites".to_owned(),
                    "Bookmarks: 1 added, 1 already there, 1 skipped (not web pages)".to_owned(),
                    "Tabs: 2 opened, 1 skipped (not web pages)".to_owned(),
                ]
            );
            assert!(
                notes
                    .iter()
                    .any(|n| n.contains("sign in to Google in SOCode"))
            );
        })
        .unwrap();
    assert!(
        visual
            .debug_bounds("settings-browser-import-status")
            .is_some()
    );

    // Tabs alone: nothing else is asked for, and nothing else is written.
    click(visual, "settings-toggle-browser-import-cookies");
    click(visual, "settings-toggle-browser-import-passwords");
    click(visual, "settings-toggle-browser-import-bookmarks");
    click(visual, "settings-browser-import-run");
    let requests = importer.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert!(!requests[1].cookies && !requests[1].passwords && requests[1].tabs);
    assert!(!requests[1].bookmarks);
    assert_eq!(bookmarks_asked.lock().unwrap().len(), 1);
    assert_eq!(tabs_asked.lock().unwrap().len(), 2);
    assert_eq!(*importer.written.lock().unwrap(), 2);
    // With the tabs off too there is nothing to import.
    click(visual, "settings-toggle-browser-import-tabs");
    click(visual, "settings-browser-import-run");
    assert_eq!(importer.requests.lock().unwrap().len(), 2);
}

#[gpui::test]
fn a_denied_keychain_is_said_plainly(cx: &mut TestAppContext) {
    let importer = Arc::new(FakeImporter {
        fail: Some(ImportError::KeychainDenied(SourceBrowser::Chrome)),
        ..Default::default()
    });
    let window = window(importer.clone(), cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(visual, |view, _, cx| view.open_browser_import(cx))
        .unwrap();
    visual.run_until_parked();
    click(visual, "settings-browser-import-run");
    window
        .update(visual, |view, _, _| {
            assert_eq!(
                view.browser_import.status,
                ImportStatus::Failed(
                    "Keychain access to \"Chrome Safe Storage\" was denied. Import again and choose Allow."
                        .into()
                )
            );
        })
        .unwrap();
    assert_eq!(*importer.written.lock().unwrap(), 0);
}

#[gpui::test]
fn passwords_the_vault_refuses_are_said_to_be_read_but_not_saved(cx: &mut TestAppContext) {
    let importer = Arc::new(FakeImporter {
        vault_refused: Some("the Keychain did not give the key".into()),
        ..Default::default()
    });
    let window = window(importer.clone(), cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(visual, |view, _, cx| view.open_browser_import(cx))
        .unwrap();
    visual.run_until_parked();
    click(visual, "settings-browser-import-run");
    window
        .update(visual, |view, _, _| {
            let ImportStatus::Done { lines, notes } = &view.browser_import.status else {
                panic!("{:?}", view.browser_import.status);
            };
            // Read, none of it new or updated: the vault kept nothing.
            assert_eq!(lines[1], "Passwords: 1 read, 1 never-save sites");
            assert!(
                notes.contains(
                    &"Passwords were read but not saved: the Keychain did not give the key"
                        .to_owned()
                ),
                "{notes:?}"
            );
        })
        .unwrap();
    // The cookies went in all the same.
    assert_eq!(*importer.written.lock().unwrap(), 2);
    assert_eq!(*importer.saved.lock().unwrap(), 0);
}

#[gpui::test]
fn an_import_goes_into_the_browser_user_chosen_the_one_on_screen_at_first(cx: &mut TestAppContext) {
    let mut browse = crate::modes::BrowseState::default();
    let work = browse
        .add_user("Work", crate::modes::BrowseTint::Blue)
        .unwrap();
    browse.switch_user(work).unwrap();
    let work_user = browse.users()[work].profile;
    let work_profile = crate::browser::Profile::Isolated("user-profile-2".into());
    let importer = Arc::new(FakeImporter::default());
    let context = SettingsContext {
        browser_users: browse.users(),
        browser_active_user: work,
        ..Default::default()
    };
    let window = window_with(importer.clone(), context, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    window
        .update(visual, |view, _, cx| view.open_browser_import(cx))
        .unwrap();
    visual.run_until_parked();
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.import_target(), work_profile)
        })
        .unwrap();
    let (tabs_asked, _shell) = open_tabs_as_the_shell(window, visual);
    click(visual, "settings-browser-import-run");
    assert_eq!(
        importer.cookies_into.lock().unwrap().as_slice(),
        std::slice::from_ref(&work_profile)
    );
    // The tabs open as that user's too.
    assert_eq!(tabs_asked.lock().unwrap()[0].0, Some(work_user));
    assert_eq!(*importer.logins_into.lock().unwrap(), [work_profile]);
    // The first user, from the select: Chromium's default profile.
    click(visual, "settings-select-browser-import-into-user");
    click(visual, "settings-option-browser-import-into-user-0");
    window
        .update(visual, |view, _, _| {
            assert_eq!(view.import_target(), crate::browser::Profile::Default)
        })
        .unwrap();
    click(visual, "settings-browser-import-run");
    assert_eq!(
        importer.logins_into.lock().unwrap().last(),
        Some(&crate::browser::Profile::Default)
    );
    let first_user = browse.users()[0].profile;
    assert_eq!(tabs_asked.lock().unwrap()[1].0, Some(first_user));
}
