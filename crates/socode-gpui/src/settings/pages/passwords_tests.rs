use super::*;
use crate::modes::BrowseState;
use crate::settings::{Preferences, Section, SettingsContext};
use gpui::{
    AppContext, Bounds, TestAppContext, VisualTestContext, WindowBounds, WindowHandle,
    WindowOptions, point, size,
};

/// Two users, the first one's default profile and Work.
fn users() -> Vec<BrowseUser> {
    let mut browse = BrowseState::default();
    browse.add_user("Work", BrowseTint::Blue).unwrap();
    browse.users()
}

/// A project's own profile, as `socode_cef::profile_id` names one.
const PROJECT: &str = "shop-0123456789abcdef";

fn window(
    users: Vec<BrowseUser>,
    active: usize,
    cx: &mut TestAppContext,
) -> WindowHandle<SettingsView> {
    cx.update(|cx| {
        crate::input::bind(cx);
        crate::popover::bind(cx);
    });
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(1200.), px(6000.)),
                ))),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    let ctx = SettingsContext {
                        browser_users: users,
                        browser_active_user: active,
                        ..Default::default()
                    };
                    let mut view =
                        SettingsView::new(Section::Browser, Preferences::default(), ctx, cx);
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

fn save(store: &str, url: &str, username: &str, password: &str, cx: &mut TestAppContext) {
    cx.update(|cx| {
        vaults::with_vault(store, cx, |v| v.save(url, username, password, 1))
            .unwrap()
            .unwrap();
        vaults::changed(cx);
    });
}

fn logins(store: &str, cx: &mut TestAppContext) -> Vec<(String, String, String)> {
    cx.update(|cx| {
        vaults::with_vault(store, cx, |v| {
            let mut out = Vec::new();
            for login in v.logins(None)? {
                let password = v.password(login.id)?;
                out.push((login.origin, login.username, password));
            }
            Ok(out)
        })
        .unwrap()
        .unwrap()
    })
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
        .center();
    visual.simulate_click(at, Default::default());
    visual.run_until_parked();
}

fn drawn(visual: &mut VisualTestContext, selector: &'static str) -> bool {
    visual.debug_bounds(selector).is_some()
}

#[test]
fn a_hand_added_login_needs_a_web_site_and_a_password() {
    assert_eq!(
        new_login_origin(" example.com/login ", "pw"),
        Ok("https://example.com".into())
    );
    assert_eq!(
        new_login_origin("http://localhost:3000/x", "pw"),
        Ok("http://localhost:3000".into())
    );
    assert_eq!(
        new_login_origin("HTTPS://Example.COM", "pw"),
        Ok("https://example.com".into())
    );
    assert_eq!(
        new_login_origin("  ", "pw"),
        Err("Enter the site's address.")
    );
    for site in [
        "ftp://example.com",
        "not a site",
        "mailto:me@example.com",
        "me@example.com",
    ] {
        assert!(
            new_login_origin(site, "pw").unwrap_err().contains("http"),
            "{site}"
        );
    }
    assert_eq!(
        new_login_origin("example.com", ""),
        Err("Enter the password.")
    );
    // A password with spaces is kept as typed.
    assert!(new_login_origin("example.com", " ").is_ok());
}

#[test]
fn a_vault_is_named_by_its_browser_user_or_its_profile() {
    let users = users();
    // The users' vaults are their pages' (the default profile's is "default").
    for user in &users {
        let profile = crate::modes::user_engine_profile(user.profile);
        assert_eq!(Some(user_store(user)), vaults::store_name(&profile));
    }
    let projects = vec![("shop-ffffffffffffffff".to_owned(), "Shop".to_owned())];
    let label = |store: &str| profile_label(store, &users, &projects);
    assert_eq!(
        label("default"),
        ProfileLabel {
            name: users[0].name.clone(),
            tint: Some(users[0].tint)
        }
    );
    assert_eq!(
        label("user-profile-2"),
        ProfileLabel {
            name: "Work".into(),
            tint: Some(BrowseTint::Blue)
        }
    );
    let name = |store: &str| label(store).name;
    assert_eq!(name("shop-ffffffffffffffff"), "Shop (project)");
    assert_eq!(name(PROJECT), "shop (project)");
    assert_eq!(name("project-0123456789abcdef"), "A project");
    assert_eq!(name("user-profile-7"), "Removed user");
    assert_eq!(name("plugin-notes"), "Plugin pages");
    assert_eq!(name("something"), "something profile");
    assert_eq!(label(PROJECT).tint, None);
    // Without users, the default profile is called so.
    assert_eq!(profile_label("default", &[], &[]).name, "Default profile");
}

#[test]
fn the_user_filter_applies_with_two_users_only() {
    let users = users();
    let work = LoginFilter::Store("user-profile-2".into());
    assert_eq!(work.effective(&users), work);
    assert_eq!(work.effective(&users[..1]), LoginFilter::All);
    // A user that is gone shows everyone's.
    let gone = LoginFilter::Store("user-profile-9".into());
    assert_eq!(gone.effective(&users), LoginFilter::All);
    assert!(work.shows("user-profile-2", &users));
    assert!(!work.shows("default", &users));
    assert!(LoginFilter::Other.shows(PROJECT, &users));
    assert!(!LoginFilter::Other.shows("default", &users));
    assert!(LoginFilter::All.shows(PROJECT, &users));
    for filter in [LoginFilter::All, LoginFilter::Other, work] {
        assert_eq!(LoginFilter::from_value(&filter.value()), filter);
    }
}

#[gpui::test]
fn logins_name_their_user_and_filter_by_user(cx: &mut TestAppContext) {
    cx.update(vaults::open_for_test);
    save("default", "https://a.test/login", "alice", "pw-a", cx);
    save("user-profile-2", "https://b.test/login", "bob", "pw-b", cx);
    save(PROJECT, "https://c.test/login", "carol", "pw-c", cx);
    let users = users();
    let work = users[1].profile;
    let window = window(users, 0, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    let a = "browser-password-login-default-a.test";
    let b = "browser-password-login-user-profile-2-b.test";
    let c = "browser-password-login-shop-0123456789abcdef-c.test";
    assert!(drawn(visual, "browser-passwords-filter"));
    assert!(drawn(visual, a) && drawn(visual, b) && drawn(visual, c));

    // The user card's "Passwords…": Work's alone.
    window
        .update(visual, |view, _, cx| {
            view.open_browser_passwords_of(work, cx)
        })
        .unwrap();
    visual.run_until_parked();
    assert!(!drawn(visual, a) && drawn(visual, b) && !drawn(visual, c));

    // The select: the profiles of no user, then everyone's.
    click(visual, "settings-select-browser-passwords-user");
    // All users, the first user, Work, Other profiles.
    click(visual, "settings-option-browser-passwords-user-3");
    assert!(!drawn(visual, a) && !drawn(visual, b) && drawn(visual, c));
    click(visual, "settings-select-browser-passwords-user");
    click(visual, "settings-option-browser-passwords-user-0");
    assert!(drawn(visual, a) && drawn(visual, b) && drawn(visual, c));
}

#[gpui::test]
fn one_user_has_no_filter(cx: &mut TestAppContext) {
    cx.update(vaults::open_for_test);
    save("default", "https://a.test/login", "alice", "pw-a", cx);
    let users = users()[..1].to_vec();
    let window = window(users, 0, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    assert!(drawn(visual, "browser-password-login-default-a.test"));
    assert!(!drawn(visual, "browser-passwords-filter"));
}

#[gpui::test]
fn a_password_is_added_by_hand_for_the_chosen_user(cx: &mut TestAppContext) {
    cx.update(vaults::open_for_test);
    let users = users();
    // Work on screen: the form starts with Work.
    let window = window(users, 1, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    click(visual, "browser-password-add");
    assert!(drawn(visual, "browser-password-new"));
    let fields = window
        .update(visual, |view, window, cx| {
            let form = view.passwords.adding.as_ref().unwrap();
            assert_eq!(form.store, "user-profile-2");
            assert!(form.site.focus_handle(cx).is_focused(window));
            assert!(!form.shown, "the password starts hidden");
            (
                form.site.clone(),
                form.username.clone(),
                form.password.clone(),
            )
        })
        .unwrap();
    let (site, username, password) = fields;
    let error = |visual: &mut VisualTestContext| {
        window
            .update(visual, |view, _, _| {
                view.passwords.adding.as_ref().and_then(|f| f.error.clone())
            })
            .unwrap()
    };

    // Not a web site, then no password: the form says so and stays.
    window
        .update(visual, |view, _, cx| {
            site.update(cx, |i, cx| i.set_text("ftp://files.test".into(), cx));
            view.save_new_login(cx);
        })
        .unwrap();
    assert!(error(visual).unwrap().contains("http"));
    window
        .update(visual, |view, _, cx| {
            site.update(cx, |i, cx| i.set_text("shop.test/login".into(), cx));
            username.update(cx, |i, cx| i.set_text(" me ".into(), cx));
            view.save_new_login(cx);
        })
        .unwrap();
    assert_eq!(error(visual).as_deref(), Some("Enter the password."));

    // The eye shows the password as typed, and hides it again.
    let shown = |visual: &mut VisualTestContext| {
        window
            .update(visual, |view, _, _| {
                view.passwords.adding.as_ref().unwrap().shown
            })
            .unwrap()
    };
    click(visual, "browser-password-new-toggle");
    assert!(shown(visual));
    click(visual, "browser-password-new-toggle");
    assert!(!shown(visual));

    // Saved for the first user instead, with Enter in the password field.
    click(visual, "settings-select-browser-password-new-user");
    click(visual, "settings-option-browser-password-new-user-0");
    window
        .update(visual, |_, window, cx| {
            password.update(cx, |i, cx| i.set_text("s3cret".into(), cx));
            window.focus(&password.focus_handle(cx), cx);
        })
        .unwrap();
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert!(!drawn(visual, "browser-password-new"), "saved and closed");
    assert_eq!(
        logins("default", visual),
        [(
            "https://shop.test".to_owned(),
            "me".to_owned(),
            "s3cret".to_owned()
        )]
    );
    assert!(logins("user-profile-2", visual).is_empty());
    assert!(drawn(visual, "browser-password-login-default-shop.test"));

    // The same site and user name again: edit it instead.
    click(visual, "browser-password-add");
    window
        .update(visual, |view, _, cx| {
            let form = view.passwords.adding.as_ref().unwrap();
            let (site, username, password) = (
                form.site.clone(),
                form.username.clone(),
                form.password.clone(),
            );
            site.update(cx, |i, cx| i.set_text("https://shop.test".into(), cx));
            username.update(cx, |i, cx| i.set_text("me".into(), cx));
            password.update(cx, |i, cx| i.set_text("other".into(), cx));
            view.passwords.adding.as_mut().unwrap().store = "default".into();
            view.save_new_login(cx);
        })
        .unwrap();
    assert!(error(visual).unwrap().contains("saved already"));
    assert_eq!(logins("default", visual)[0].2, "s3cret");

    // Escape cancels the form.
    window
        .update(visual, |view, window, cx| {
            assert!(view.dismiss_transient(window, cx));
        })
        .unwrap();
    visual.run_until_parked();
    assert!(!drawn(visual, "browser-password-new"));
}

#[gpui::test]
fn adding_a_password_unlocks_the_vaults_first(cx: &mut TestAppContext) {
    let window = window(users(), 0, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    assert_eq!(visual.update(|_, cx| vaults::state(cx)), VaultState::Locked);
    click(visual, "browser-password-add");
    window
        .update(visual, |view, _, cx| {
            let form = view.passwords.adding.as_ref().unwrap();
            let (site, password) = (form.site.clone(), form.password.clone());
            site.update(cx, |i, cx| i.set_text("a.test".into(), cx));
            password.update(cx, |i, cx| i.set_text("pw".into(), cx));
            view.save_new_login(cx);
        })
        .unwrap();
    visual.run_until_parked();
    assert_eq!(visual.update(|_, cx| vaults::state(cx)), VaultState::Open);
    assert!(!drawn(visual, "browser-password-new"));
    assert_eq!(logins("default", visual)[0].0, "https://a.test");
}

#[gpui::test]
fn editing_a_login_saves_with_enter_and_cancels_with_escape(cx: &mut TestAppContext) {
    cx.update(vaults::open_for_test);
    save("default", "https://a.test/login", "alice", "pw-a", cx);
    let window = window(users(), 0, cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    click(visual, "browser-password-edit-0");
    assert!(drawn(visual, "browser-password-edit-password"));
    window
        .update(visual, |view, window, cx| {
            let editing = view.passwords.editing.as_ref().unwrap();
            assert_eq!(editing.password.read(cx).content.to_string(), "pw-a");
            let password = editing.password.clone();
            password.update(cx, |i, cx| i.set_text("pw-new".into(), cx));
            window.focus(&password.focus_handle(cx), cx);
        })
        .unwrap();
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert!(!drawn(visual, "browser-password-edit-password"));
    assert_eq!(logins("default", visual)[0].2, "pw-new");

    click(visual, "browser-password-edit-0");
    assert!(drawn(visual, "browser-password-edit-password"));
    window
        .update(visual, |view, window, cx| {
            assert!(view.dismiss_transient(window, cx));
        })
        .unwrap();
    visual.run_until_parked();
    assert!(!drawn(visual, "browser-password-edit-password"));
}
