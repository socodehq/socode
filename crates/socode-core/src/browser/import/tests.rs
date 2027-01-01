use super::bookmarks::read_bookmarks;
use super::cookies::{is_non_transplantable, read_cookies};
use super::crypto::{decrypt, strip_host_hash, Decrypted};
use super::fixtures::*;
use super::logins::read_logins;
use super::tabs::build::SessionFile;
use super::tabs::{parse_session, read_tabs, Session};
use super::*;

fn login(origin: &str, user: &str, password: &str, created: i64, modified: i64) -> ImportedLogin {
    ImportedLogin {
        origin: origin.into(),
        signon_realm: format!("{origin}/"),
        username: user.into(),
        password: password.into(),
        created_ms: created,
        last_used_ms: 0,
        password_modified_ms: modified,
        times_used: 1,
    }
}

fn cookie(name: &str, host: &str, path: &str, value: &str) -> ImportedCookie {
    ImportedCookie {
        name: name.into(),
        value: value.into(),
        host_key: host.into(),
        path: path.into(),
        secure: true,
        http_only: false,
        same_site: SameSite::Lax,
        expires: None,
        creation: 0,
        last_access: 0,
    }
}

// ---- discovery ------------------------------------------------------

#[test]
fn discovery_lists_each_browsers_profiles_from_local_state() {
    let home = tempfile::tempdir().unwrap();
    let chrome = SourceBrowser::Chrome.user_data_dir(home.path());
    write_local_state(
        &chrome,
        &[
            ("Default", "Person 1"),
            ("Profile 2", "Work"),
            ("Gone", "Deleted"),
            ("../x", "Evil"),
        ],
    );
    std::fs::create_dir_all(chrome.join("Default/Network")).unwrap();
    std::fs::write(chrome.join("Default/Network/Cookies"), b"").unwrap();
    std::fs::create_dir_all(chrome.join("Profile 2")).unwrap();
    std::fs::write(chrome.join("Profile 2/Login Data"), b"").unwrap();
    // Arc keeps Chromium's layout under "User Data"; no Local State here.
    let arc = home
        .path()
        .join("Library/Application Support/Arc/User Data");
    std::fs::create_dir_all(arc.join("Default")).unwrap();
    std::fs::write(arc.join("Default/Cookies"), b"").unwrap();

    // Dia does too, and its profiles may have no Default.
    let dia = home
        .path()
        .join("Library/Application Support/Dia/User Data");
    write_local_state(&dia, &[("Profile 4", "Personal")]);
    std::fs::create_dir_all(dia.join("Profile 4")).unwrap();
    std::fs::write(dia.join("Profile 4/Bookmarks"), b"{}").unwrap();

    let found = discover(home.path());
    assert_eq!(
        found.iter().map(|b| b.browser).collect::<Vec<_>>(),
        [
            SourceBrowser::Chrome,
            SourceBrowser::Arc,
            SourceBrowser::Dia
        ],
        "Brave is not installed"
    );
    assert_eq!(found[2].profiles[0].folder, "Profile 4");
    assert!(found[2].profiles[0].has_bookmarks);
    let chrome = &found[0];
    let names: Vec<_> = chrome
        .profiles
        .iter()
        .map(|p| (p.folder.as_str(), p.name.as_str()))
        .collect();
    assert_eq!(names, [("Default", "Person 1"), ("Profile 2", "Work")]);
    assert!(chrome.profiles[0].has_cookies && !chrome.profiles[0].has_logins);
    assert!(!chrome.profiles[1].has_cookies && chrome.profiles[1].has_logins);
    assert_eq!(found[1].profiles[0].name, "Default");
    assert!(
        found[1].profiles[0].has_cookies,
        "the legacy Cookies path counts"
    );
}

#[test]
fn every_browser_has_its_keychain_item_and_folder() {
    let home = std::path::Path::new("/Users/me");
    assert_eq!(
        SourceBrowser::Chrome.keychain_item(),
        ("Chrome Safe Storage", "Chrome")
    );
    assert_eq!(
        SourceBrowser::Arc.keychain_item(),
        ("Arc Safe Storage", "Arc")
    );
    assert_eq!(
        SourceBrowser::Brave.keychain_item(),
        ("Brave Safe Storage", "Brave")
    );
    assert!(SourceBrowser::Brave
        .user_data_dir(home)
        .ends_with("Library/Application Support/BraveSoftware/Brave-Browser"));
    assert!(SourceBrowser::Chrome
        .user_data_dir(home)
        .ends_with("Library/Application Support/Google/Chrome"));
}

// ---- crypto ---------------------------------------------------------

#[test]
fn the_key_is_chromiums_pbkdf2_of_the_password() {
    // Known answer, computed with Python's hashlib and OpenSSL:
    // PBKDF2-HMAC-SHA1("peanuts", "saltysalt", 1003, 16) is
    // d9a09d499b4e1b7461f28e67972c6dbd, and AES-128-CBC of "hello" under it
    // with an IV of 16 spaces is 8690a7cb3c7871d1a16024469ce35b43.
    let key = SafeStorageKey::derive(b"peanuts");
    let mut encrypted = b"v10".to_vec();
    encrypted.extend([
        0x86, 0x90, 0xa7, 0xcb, 0x3c, 0x78, 0x71, 0xd1, 0xa1, 0x60, 0x24, 0x46, 0x9c, 0xe3, 0x5b,
        0x43,
    ]);
    assert_eq!(key.encrypt_v10(b"hello"), encrypted);
    assert_eq!(
        decrypt(&encrypted, &key),
        Decrypted::Plain(b"hello".to_vec())
    );
    assert_ne!(
        decrypt(&encrypted, &SafeStorageKey::derive(b"other")),
        Decrypted::Plain(b"hello".to_vec())
    );
}

#[test]
fn v20_is_app_bound_and_unknown_prefixes_fail() {
    let key = key();
    assert_eq!(decrypt(b"v20whatever-bytes", &key), Decrypted::AppBound);
    assert_eq!(decrypt(b"v11abc", &key), Decrypted::Failed);
    assert_eq!(decrypt(b"v10short", &key), Decrypted::Failed);
    assert_eq!(decrypt(b"", &key), Decrypted::Failed);
}

#[test]
fn the_host_hash_prefix_must_match_the_host() {
    use sha2::Digest;
    let mut plain = sha2::Sha256::digest(b".example.com").to_vec();
    plain.extend(b"value");
    assert_eq!(
        strip_host_hash(plain.clone(), ".example.com"),
        Some(b"value".to_vec())
    );
    assert_eq!(strip_host_hash(plain, ".other.com"), None);
    // An empty value is the hash alone.
    let only = sha2::Sha256::digest(b"a.com").to_vec();
    assert_eq!(strip_host_hash(only, "a.com"), Some(Vec::new()));
}

// ---- time -----------------------------------------------------------

#[test]
fn chromium_time_converts_both_ways() {
    // 1970-01-01 is 11644473600 s after 1601-01-01.
    assert_eq!(chrome_time_to_unix_ms(11_644_473_600_000_000), 0);
    assert_eq!(
        chrome_time_to_unix_ms(13_000_000_000_000_000),
        1_355_526_400_000
    );
    assert_eq!(chrome_time_to_unix_ms(0), 0, "never stays never");
    assert_eq!(chrome_time_to_unix_ms(5), 0, "before 1970 clamps");
    assert_eq!(
        unix_ms_to_chrome_time(1_355_526_400_000),
        13_000_000_000_000_000
    );
    let now = chrome_now();
    assert!(now > 13_400_000_000_000_000, "{now}");
}

// ---- cookies --------------------------------------------------------

#[test]
fn cookies_map_with_their_attributes_at_both_database_versions() {
    for version in [23, 24] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("Cookies");
        write_cookies(
            &db,
            version,
            &[
                CookieRow::default(),
                CookieRow {
                    host_key: "app.example.org",
                    name: "token",
                    value: "t=1;x",
                    path: "/api",
                    expires: 0,
                    secure: false,
                    http_only: false,
                    same_site: -1,
                    ..Default::default()
                },
                CookieRow {
                    host_key: "strict.example",
                    same_site: 2,
                    value: "",
                    ..Default::default()
                },
            ],
        );
        let read = read_cookies(&db, &key(), now()).unwrap();
        assert_eq!(read.failed, 0, "version {version}");
        assert_eq!(read.cookies.len(), 3);
        let sid = &read.cookies[0];
        assert_eq!((sid.name.as_str(), sid.value.as_str()), ("sid", "abc"));
        assert!(!sid.host_only() && sid.secure && sid.http_only);
        assert_eq!(sid.same_site, SameSite::Lax);
        assert_eq!(sid.expires, Some(now() + 30 * DAY));
        assert_eq!(sid.url(), "https://example.com/");
        let token = &read.cookies[1];
        assert_eq!(token.value, "t=1;x");
        assert!(token.host_only());
        assert_eq!(token.expires, None, "a session cookie");
        assert_eq!(token.same_site, SameSite::Unspecified);
        assert_eq!(token.url(), "http://app.example.org/api");
        assert_eq!(read.cookies[2].same_site, SameSite::Strict);
        assert_eq!(read.cookies[2].value, "");
    }
}

#[test]
fn a_version_24_value_without_its_host_hash_fails() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("Cookies");
    write_cookies(
        &db,
        24,
        &[CookieRow {
            // Encrypted the pre-24 way: no hash prefix.
            encrypted: Some(key().encrypt_v10(b"abcdefghijklmnopqrstuvwxyz0123456789")),
            ..Default::default()
        }],
    );
    let read = read_cookies(&db, &key(), now()).unwrap();
    assert!(read.cookies.is_empty());
    assert_eq!(read.failed, 1);
}

#[test]
fn a_value_stored_as_text_fails_alone_and_the_rest_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("Cookies");
    write_cookies(
        &db,
        24,
        &[
            CookieRow::default(),
            CookieRow {
                name: "odd",
                ..Default::default()
            },
            CookieRow {
                name: "plain",
                value: "kept",
                ..Default::default()
            },
        ],
    );
    // Arc's database holds rows whose encrypted value has the storage
    // class TEXT (SQLite columns take any), and ones kept in `value`.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE cookies SET encrypted_value = 'v10 not sixteen bytes' WHERE name = 'odd'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE cookies SET encrypted_value = '', value = 'kept' WHERE name = 'plain'",
        [],
    )
    .unwrap();
    drop(conn);
    let read = read_cookies(&db, &key(), now()).unwrap();
    let names: Vec<&str> = read.cookies.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["sid", "plain"]);
    assert_eq!(read.cookies[1].value, "kept");
    assert_eq!(read.failed, 1);
}

#[test]
fn expired_app_bound_google_and_partitioned_cookies_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("Cookies");
    write_cookies(
        &db,
        24,
        &[
            CookieRow::default(),
            CookieRow {
                expires: now() - 1,
                ..Default::default()
            },
            CookieRow {
                encrypted: Some(b"v20sealed-to-the-browser".to_vec()),
                ..Default::default()
            },
            CookieRow {
                host_key: ".google.com",
                ..Default::default()
            },
            CookieRow {
                host_key: "accounts.google.co.uk",
                ..Default::default()
            },
            CookieRow {
                host_key: ".youtube.com",
                ..Default::default()
            },
            CookieRow {
                partition: "https://top.example",
                ..Default::default()
            },
            CookieRow {
                encrypted: Some(SafeStorageKey::derive(b"wrong").encrypt_v10(b"x")),
                ..Default::default()
            },
        ],
    );
    let read = read_cookies(&db, &key(), now()).unwrap();
    assert_eq!(read.cookies.len(), 1);
    assert_eq!(read.skipped_expired, 1);
    assert_eq!(read.skipped_app_bound, 1);
    assert_eq!(read.skipped_google, 3);
    assert_eq!(read.skipped_unsupported, 1);
    assert_eq!(read.failed, 1);
}

#[test]
fn google_domains_and_their_country_domains_are_skipped() {
    for host in [
        ".google.com",
        "mail.google.com",
        "google.com",
        ".youtube.com",
        "accounts.google.de",
        "google.de",
        "www.google.com.tr",
        ".youtube.co.uk",
    ] {
        assert!(is_non_transplantable(host), "{host}");
    }
    for host in [
        "notgoogle.com",
        ".example.com",
        "google.com.evil.example",
        "youtube.co",
        "google.example.com",
        "mygoogle.de",
    ] {
        assert!(!is_non_transplantable(host), "{host}");
    }
}

// ---- logins ---------------------------------------------------------

#[test]
fn logins_decrypt_and_never_save_sites_come_apart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("Login Data");
    write_logins(
        &db,
        &[
            LoginRow::default(),
            LoginRow {
                origin: "https://blocked.example/",
                never_save: true,
                ..Default::default()
            },
            LoginRow {
                origin: "https://bound.example/",
                encrypted: Some(b"v20sealed".to_vec()),
                ..Default::default()
            },
            LoginRow {
                origin: "https://basic.example/",
                scheme: 1,
                ..Default::default()
            },
        ],
    );
    let read = read_logins(&db, &key()).unwrap();
    assert_eq!(read.logins.len(), 1);
    let l = &read.logins[0];
    assert_eq!(l.origin, "https://example.com");
    assert_eq!(l.signon_realm, "https://example.com/");
    assert_eq!(
        (l.username.as_str(), l.password.as_str()),
        ("me@example.com", "hunter2")
    );
    assert_eq!(l.created_ms, 1_700_000_000_000);
    assert_eq!(l.last_used_ms, 1_700_000_001_000);
    assert_eq!(l.password_modified_ms, 1_700_000_000_000);
    assert_eq!(l.times_used, 3);
    assert_eq!(read.never_save, ["https://blocked.example"]);
    assert_eq!(read.skipped_app_bound, 1);
    assert_eq!(read.skipped_unsupported, 1);
    assert!(
        !format!("{l:?}").contains("hunter2"),
        "Debug hides the password"
    );
}

#[test]
fn read_profile_copies_reads_both_and_asks_the_keychain_once() {
    let home = tempfile::tempdir().unwrap();
    let root = SourceBrowser::Brave.user_data_dir(home.path());
    write_local_state(&root, &[("Default", "Me")]);
    write_cookies(
        &root.join("Default/Network/Cookies"),
        24,
        &[CookieRow::default()],
    );
    write_logins(&root.join("Default/Login Data"), &[LoginRow::default()]);
    write_logins(
        &root.join("Default/Login Data For Account"),
        &[LoginRow {
            password: "newer",
            modified_ms: 1_800_000_000_000,
            ..Default::default()
        }],
    );
    let profile = discover(home.path()).remove(0).profiles.remove(0);
    let storage = FakeStorage::ok();
    let request = ImportRequest {
        profile,
        cookies: true,
        passwords: true,
        bookmarks: false,
        tabs: false,
    };
    let data = read_profile_at(&request, &storage, now()).unwrap();
    assert_eq!(storage.times_asked(), 1);
    assert_eq!(data.cookies.as_ref().unwrap().cookies.len(), 1);
    let logins = data.logins.as_ref().unwrap();
    assert_eq!(logins.logins.len(), 1, "the account copy merges in");
    assert_eq!(logins.logins[0].password, "newer");
    let summary = ImportSummary::of_read(&data);
    assert_eq!(summary.logins_read, 1);
    assert!(summary.lines()[1].starts_with("Passwords: 1 read"));

    let only_cookies = ImportRequest {
        passwords: false,
        ..request.clone()
    };
    let data = read_profile_at(&only_cookies, &storage, now()).unwrap();
    assert!(data.logins.is_none());
}

#[test]
fn read_profile_reports_keychain_and_missing_data_plainly() {
    let home = tempfile::tempdir().unwrap();
    let root = SourceBrowser::Chrome.user_data_dir(home.path());
    write_cookies(&root.join("Default/Network/Cookies"), 24, &[]);
    let profile = discover(home.path()).remove(0).profiles.remove(0);
    let request = ImportRequest {
        profile: profile.clone(),
        cookies: true,
        passwords: false,
        bookmarks: false,
        tabs: false,
    };
    let denied = FakeStorage::failing(KeychainError::Denied);
    let error = read_profile_at(&request, &denied, now()).unwrap_err();
    assert_eq!(error, ImportError::KeychainDenied(SourceBrowser::Chrome));
    assert!(error.to_string().contains("\"Chrome Safe Storage\""));
    let missing = FakeStorage::failing(KeychainError::NotFound);
    assert_eq!(
        read_profile_at(&request, &missing, now()).unwrap_err(),
        ImportError::KeychainMissing(SourceBrowser::Chrome)
    );
    // Passwords only, and the profile has none: nothing to ask the Keychain for.
    let storage = FakeStorage::ok();
    let passwords = ImportRequest {
        cookies: false,
        passwords: true,
        ..request.clone()
    };
    assert!(matches!(
        read_profile_at(&passwords, &storage, now()),
        Err(ImportError::ProfileMissing(_))
    ));
    assert_eq!(storage.times_asked(), 0);
    // A database that is not one.
    std::fs::write(root.join("Default/Network/Cookies"), b"not sqlite at all").unwrap();
    assert!(matches!(
        read_profile_at(&request, &storage, now()),
        Err(ImportError::Unreadable(_))
    ));
}

// ---- merge ----------------------------------------------------------

#[test]
fn a_reimport_overwrites_cookies_of_the_same_name_domain_and_path() {
    let existing = vec![
        cookie("a", ".x.com", "/", "old"),
        cookie("a", ".x.com", "/sub", "other path"),
    ];
    let merged = merge_cookies(
        existing,
        [
            cookie("a", ".X.com", "/", "new"),
            cookie("b", ".x.com", "/", "added"),
        ],
    );
    let values: Vec<_> = merged.iter().map(|c| c.value.as_str()).collect();
    assert_eq!(values, ["new", "other path", "added"]);
}

#[test]
fn logins_merge_by_origin_and_username_and_the_newer_password_wins() {
    let existing = vec![
        login("https://a.com", "me", "old", 100, 100),
        login("https://b.com", "me", "same", 100, 0),
        login("https://c.com", "me", "kept", 500, 500),
    ];
    let merge = merge_logins(
        existing,
        [
            // Newer: replaces.
            login("https://A.com/login", "me", "new", 100, 200),
            // The same password: unchanged, but its use counts.
            ImportedLogin {
                times_used: 9,
                last_used_ms: 999,
                ..login("https://b.com", "me", "same", 300, 300)
            },
            // Older: the one there stays.
            login("https://c.com", "me", "older", 100, 100),
            // Another user: added.
            login("https://a.com", "you", "x", 1, 0),
        ],
    );
    assert_eq!((merge.added, merge.updated, merge.unchanged), (1, 1, 2));
    let by = |origin: &str, user: &str| {
        merge
            .logins
            .iter()
            .find(|l| merge::login_key(l) == (origin.to_owned(), user.to_owned()))
            .unwrap()
            .clone()
    };
    assert_eq!(by("https://a.com", "me").password, "new");
    assert_eq!(by("https://b.com", "me").times_used, 9);
    assert_eq!(by("https://b.com", "me").last_used_ms, 999);
    assert_eq!(by("https://c.com", "me").password, "kept");
    assert_eq!(merge.logins.len(), 4);
}

#[test]
fn a_tie_keeps_what_is_there_and_created_stands_in_for_modified() {
    let merge = merge_logins(
        vec![login("https://a.com", "me", "first", 100, 0)],
        [login("https://a.com", "me", "second", 100, 0)],
    );
    assert_eq!(merge.logins[0].password, "first");
    let merge = merge_logins(
        vec![login("https://a.com", "me", "first", 100, 0)],
        [login("https://a.com", "me", "second", 150, 0)],
    );
    assert_eq!(merge.logins[0].password, "second");
}

#[test]
fn the_summary_says_what_was_skipped_and_why() {
    let summary = ImportSummary {
        cookies_asked: true,
        cookies_imported: 10,
        cookies_google: 3,
        cookies_expired: 2,
        cookies_failed: 1,
        ..Default::default()
    };
    assert_eq!(
        summary.lines(),
        ["Cookies: 10 imported, 5 skipped (3 Google, 2 expired), 1 failed"]
    );
}

// ---- tabs -----------------------------------------------------------

fn tab(url: &str, title: &str, pinned: bool) -> ImportedTab {
    ImportedTab {
        url: url.into(),
        title: title.into(),
        pinned,
    }
}

fn tabs_of(file: &SessionFile) -> TabRead {
    match parse_session(&file.0) {
        Session::Tabs(read) => read,
        other => panic!("not a session: {other:?}"),
    }
}

#[test]
fn the_last_session_gives_each_open_tab_its_shown_page_in_window_order() {
    let file = SessionFile::new(3)
        .window_type(1, 0)
        // The second tab of the window first: the place decides, not the id.
        .tab(1, 11, 1)
        .page(11, 0, "https://b.example/", "B")
        .tab(1, 10, 0)
        .page(10, 0, "https://a.example/first", "First")
        .page(10, 1, "https://a.example/second", "Second \u{15f}")
        .page(10, 2, "https://a.example/third", "Third")
        .shown(10, 1)
        .pinned(10)
        // Not web pages.
        .tab(1, 12, 2)
        .page(12, 0, "chrome://newtab/", "New Tab")
        // A tab with no page yet.
        .tab(1, 13, 3)
        // An app's window (not a normal one) and a closed window.
        .window_type(2, 1)
        .tab(2, 20, 0)
        .page(20, 0, "https://app.example/", "App")
        .tab(3, 30, 0)
        .page(30, 0, "https://closed-window.example/", "Gone")
        .marker()
        // After the initial state: a navigation, a new tab and two closes.
        .page(11, 1, "https://b.example/next", "B next")
        .shown(11, 1)
        .tab(1, 14, 4)
        .page(14, 0, "http://new.example/", "")
        .tab(1, 15, 5)
        .page(15, 0, "https://closed-tab.example/", "Gone")
        .tab_closed(15)
        .window_closed(3);
    let read = tabs_of(&file);
    assert_eq!(
        read.tabs,
        [
            tab("https://a.example/second", "Second \u{15f}", true),
            tab("https://b.example/next", "B next", false),
            tab("http://new.example/", "", false),
        ]
    );
    assert_eq!(read.skipped_unsupported, 1);
}

#[test]
fn pruned_history_moves_the_shown_page_as_chromium_does() {
    let pages = |file: SessionFile| {
        file.tab(1, 10, 0)
            .page(10, 0, "https://a.example/0", "0")
            .page(10, 1, "https://a.example/1", "1")
            .page(10, 2, "https://a.example/2", "2")
            .page(10, 3, "https://a.example/3", "3")
    };
    // The two oldest pages go: the shown one keeps its page, two lower.
    let file = pages(SessionFile::new(3))
        .shown(10, 3)
        .marker()
        .pruned(10, 0, 2);
    assert_eq!(tabs_of(&file).tabs[0].url, "https://a.example/3");
    // The shown page goes: the one before the gap is shown.
    let file = pages(SessionFile::new(3))
        .shown(10, 2)
        .marker()
        .pruned(10, 1, 2);
    assert_eq!(tabs_of(&file).tabs[0].url, "https://a.example/0");
    // A page written again at an index replaces the one there.
    let file = pages(SessionFile::new(3)).shown(10, 3).marker().page(
        10,
        3,
        "https://a.example/redirected",
        "R",
    );
    assert_eq!(tabs_of(&file).tabs[0].url, "https://a.example/redirected");
}

#[test]
fn a_session_needs_its_marker_and_survives_a_cut_off_tail() {
    let whole = SessionFile::new(3)
        .tab(1, 10, 0)
        .page(10, 0, "https://a.example/", "A")
        .marker();
    // The browser is appending a command: the tail is cut off.
    let mut cut = SessionFile::new(3)
        .tab(1, 10, 0)
        .page(10, 0, "https://a.example/", "A")
        .marker()
        .tab(1, 11, 1)
        .page(11, 0, "https://b.example/", "B");
    cut.0.truncate(cut.0.len() - 9);
    assert_eq!(tabs_of(&cut).tabs, tabs_of(&whole).tabs);
    let unmarked = SessionFile::new(3)
        .tab(1, 10, 0)
        .page(10, 0, "https://a.example/", "A");
    assert_eq!(parse_session(&unmarked.0), Session::Invalid);
    assert_eq!(
        parse_session(&SessionFile::new(5).marker().0),
        Session::Encrypted
    );
    assert_eq!(
        parse_session(&SessionFile::new(1).marker().0),
        Session::Invalid
    );
    assert_eq!(parse_session(b"not a session"), Session::Invalid);
    assert_eq!(parse_session(b""), Session::Invalid);

    // The newest file with a marker is the last session.
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(read_tabs(dir.path()).unwrap(), TabRead::default());
    whole.write(dir.path(), 100);
    SessionFile::new(3)
        .tab(1, 10, 0)
        .page(10, 0, "https://newer.example/", "Newer")
        .marker()
        .write(dir.path(), 200);
    unmarked.write(dir.path(), 300);
    std::fs::write(dir.path().join("Sessions/Tabs_400"), b"SNSS").unwrap();
    let read = read_tabs(dir.path()).unwrap();
    assert_eq!(read.tabs, [tab("https://newer.example/", "Newer", false)]);
    // Only an encrypted session: said, not failed.
    let dir = tempfile::tempdir().unwrap();
    SessionFile::new(5).marker().write(dir.path(), 100);
    let read = read_tabs(dir.path()).unwrap();
    assert!(read.encrypted && read.tabs.is_empty());
}

#[test]
fn an_encrypted_copy_beside_the_session_is_fine_but_a_newer_one_alone_is_said() {
    const HOUR: i64 = 3_600_000_000;
    let session = |url: &str| {
        SessionFile::new(3)
            .tab(1, 10, 0)
            .page(10, 0, url, "A")
            .marker()
    };
    let encrypted = |dir: &std::path::Path, time: i64| {
        std::fs::create_dir_all(dir.join("Sessions_Encrypted")).unwrap();
        std::fs::write(
            dir.join(format!("Sessions_Encrypted/Session_{time}")),
            SessionFile::new(5).0,
        )
        .unwrap();
    };
    // Chromium writes both copies of a session moments apart: the clear
    // one is current.
    let dir = tempfile::tempdir().unwrap();
    session("https://now.example/").write(dir.path(), 10 * HOUR);
    encrypted(dir.path(), 10 * HOUR + 5);
    let read = read_tabs(dir.path()).unwrap();
    assert_eq!(read.tabs.len(), 1);
    assert!(!read.encrypted);
    // Only the encrypted copy went on: the clear one is from an old
    // session, and its tabs are not opened.
    encrypted(dir.path(), 40 * HOUR);
    let read = read_tabs(dir.path()).unwrap();
    assert!(read.tabs.is_empty() && read.encrypted);
    // No clear session at all.
    let dir = tempfile::tempdir().unwrap();
    encrypted(dir.path(), 10 * HOUR);
    let read = read_tabs(dir.path()).unwrap();
    assert!(read.tabs.is_empty() && read.encrypted);
}

#[test]
fn tabs_alone_need_no_keychain_and_come_with_the_rest() {
    let home = tempfile::tempdir().unwrap();
    let root = SourceBrowser::Chrome.user_data_dir(home.path());
    write_local_state(&root, &[("Default", "Me")]);
    SessionFile::new(3)
        .tab(1, 10, 0)
        .page(10, 0, "https://a.example/", "A")
        .marker()
        .write(&root.join("Default"), 100);
    let profile = discover(home.path()).remove(0).profiles.remove(0);
    assert!(profile.has_tabs && !profile.has_cookies);
    let storage = FakeStorage::failing(KeychainError::Denied);
    let request = ImportRequest {
        profile,
        cookies: true,
        passwords: true,
        bookmarks: false,
        tabs: true,
    };
    let data = read_profile_at(&request, &storage, now()).unwrap();
    assert_eq!(storage.times_asked(), 0);
    assert_eq!(data.tabs.as_ref().unwrap().tabs.len(), 1);
    assert_eq!(data.cookies, Some(CookieRead::default()));
    let mut summary = ImportSummary::of_read(&data);
    summary.tabs_opened = 1;
    assert_eq!(summary.lines()[2], "Tabs: 1 opened");
    // With cookies there too, one read brings both.
    write_cookies(
        &root.join("Default/Network/Cookies"),
        24,
        &[CookieRow::default()],
    );
    let storage = FakeStorage::ok();
    let data = read_profile_at(&request, &storage, now()).unwrap();
    assert_eq!(storage.times_asked(), 1);
    assert_eq!(data.cookies.as_ref().unwrap().cookies.len(), 1);
    assert_eq!(data.tabs.as_ref().unwrap().tabs.len(), 1);
    // Not asked for: not read.
    let no_tabs = ImportRequest {
        tabs: false,
        ..request.clone()
    };
    assert!(read_profile_at(&no_tabs, &storage, now())
        .unwrap()
        .tabs
        .is_none());
}

// ---- bookmarks ------------------------------------------------------

fn page(title: &str, url: &str) -> ImportedBookmark {
    ImportedBookmark::Page {
        title: title.into(),
        url: url.into(),
    }
}

fn folder(title: &str, children: Vec<ImportedBookmark>) -> ImportedBookmark {
    ImportedBookmark::Folder {
        title: title.into(),
        children,
    }
}

fn write_bookmarks(profile_dir: &std::path::Path, roots: serde_json::Value) {
    std::fs::create_dir_all(profile_dir).unwrap();
    let file = serde_json::json!({ "checksum": "x", "roots": roots, "version": 1 });
    std::fs::write(profile_dir.join("Bookmarks"), file.to_string()).unwrap();
}

fn chrome_bookmarks() -> serde_json::Value {
    let url =
        |name: &str, url: &str| serde_json::json!({ "type": "url", "name": name, "url": url });
    serde_json::json!({
        "bookmark_bar": { "type": "folder", "name": "Bookmarks bar", "children": [
            url("Mail", "https://mail.example/"),
            { "type": "folder", "name": "Work", "children": [
                url("Docs \u{15f}", "https://docs.example/a?b=1"),
                url("Bookmarklet", "javascript:alert(1)"),
                { "type": "folder", "name": "Empty", "children": [] },
            ]},
            url("Settings", "chrome://settings/"),
        ]},
        "other": { "type": "folder", "name": "Other bookmarks", "children": [
            url("Later", "http://later.example/"),
        ]},
        "synced": { "type": "folder", "name": "Mobile bookmarks", "children": [] },
    })
}

#[test]
fn bookmarks_keep_their_folders_and_order_and_leave_out_what_is_not_a_web_page() {
    let dir = tempfile::tempdir().unwrap();
    write_bookmarks(dir.path(), chrome_bookmarks());
    let read = read_bookmarks(&dir.path().join("Bookmarks")).unwrap();
    assert_eq!(
        read.bookmarks,
        [
            page("Mail", "https://mail.example/"),
            folder(
                "Work",
                vec![
                    page("Docs \u{15f}", "https://docs.example/a?b=1"),
                    folder("Empty", vec![]),
                ]
            ),
            // The other roots that hold something, as folders of their name.
            folder(
                "Other bookmarks",
                vec![page("Later", "http://later.example/")]
            ),
        ]
    );
    assert_eq!((read.pages, read.skipped_unsupported), (3, 2));
    // Not a bookmarks file.
    std::fs::write(dir.path().join("Bookmarks"), b"{ not json").unwrap();
    assert!(matches!(
        read_bookmarks(&dir.path().join("Bookmarks")),
        Err(ImportError::Unreadable(_))
    ));
    std::fs::write(dir.path().join("Bookmarks"), b"{}").unwrap();
    assert!(matches!(
        read_bookmarks(&dir.path().join("Bookmarks")),
        Err(ImportError::Unreadable(_))
    ));
}

#[test]
fn bookmarks_alone_need_no_keychain() {
    let home = tempfile::tempdir().unwrap();
    let root = SourceBrowser::Chrome.user_data_dir(home.path());
    write_local_state(&root, &[("Default", "Me")]);
    write_bookmarks(&root.join("Default"), chrome_bookmarks());
    let profile = discover(home.path()).remove(0).profiles.remove(0);
    assert!(profile.has_bookmarks && !profile.has_tabs && !profile.has_cookies);
    let storage = FakeStorage::failing(KeychainError::Denied);
    let request = ImportRequest {
        profile,
        cookies: true,
        passwords: true,
        bookmarks: true,
        tabs: true,
    };
    let data = read_profile_at(&request, &storage, now()).unwrap();
    assert_eq!(storage.times_asked(), 0);
    assert_eq!(data.bookmarks.as_ref().unwrap().pages, 3);
    let mut summary = ImportSummary::of_read(&data);
    summary.bookmarks_added = 2;
    assert!(summary
        .lines()
        .contains(&"Bookmarks: 2 added, 1 already there, 2 skipped (not web pages)".to_owned()));
    // Not asked for: not read; and asked of a profile without any: none.
    let without = ImportRequest {
        bookmarks: false,
        ..request.clone()
    };
    assert!(matches!(
        read_profile_at(&without, &storage, now()),
        Err(ImportError::ProfileMissing(_))
    ));
}

#[test]
fn arcs_bookmarks_are_its_sidebar_favorites_and_each_spaces_pinned_tabs() {
    let home = tempfile::tempdir().unwrap();
    let root = SourceBrowser::Arc.user_data_dir(home.path());
    write_local_state(&root, &[("Default", "Me"), ("Profile 1", "Work")]);
    std::fs::create_dir_all(root.join("Profile 1")).unwrap();
    // What Arc once imported from another browser: not the sidebar.
    write_bookmarks(&root.join("Default"), chrome_bookmarks());
    let tab = |id: &str, title: Option<&str>, saved: &str, url: &str| {
        serde_json::json!({ "id": id, "title": title, "childrenIds": [],
            "data": { "tab": { "savedTitle": saved, "savedURL": url } } })
    };
    let group = |id: &str, kind: &str, title: Option<&str>, children: &[&str]| {
        serde_json::json!({ "id": id, "title": title, "childrenIds": children,
            "data": { kind: {} } })
    };
    let mut items = Vec::new();
    for item in [
        group("fav", "itemContainer", None, &["f1"]),
        tab("f1", None, "Mail", "https://mail.example/"),
        group(
            "pin-a",
            "itemContainer",
            None,
            &["a1", "folder", "a2", "gone"],
        ),
        tab("a1", Some("Renamed"), "Docs", "https://docs.example/"),
        group(
            "folder",
            "list",
            Some("Work \u{15f}"),
            &["w1", "split", "w3"],
        ),
        tab("w1", None, "Wiki", "https://wiki.example/"),
        group("split", "splitView", None, &["s1", "s2"]),
        tab("s1", None, "Left", "https://left.example/"),
        tab("s2", None, "Right", "https://right.example/"),
        tab("w3", None, "Settings", "arc://settings"),
        tab("a2", None, "", "https://untitled.example/"),
        group("open-a", "itemContainer", None, &["o1"]),
        tab("o1", None, "Open", "https://open.example/"),
        group("pin-b", "itemContainer", None, &[]),
        group("pin-work", "itemContainer", None, &["k1"]),
        tab("k1", None, "Job", "https://job.example/"),
        // Items that name each other end, and do not hang the read.
        group("pin-loop", "itemContainer", None, &["loop"]),
        group("loop", "list", Some("Loop"), &["loop"]),
    ] {
        items.push(item["id"].clone());
        items.push(item);
    }
    let default = serde_json::json!({ "default": true });
    let work = serde_json::json!({ "custom": { "_0": { "directoryBasename": "Profile 1" } } });
    let sidebar = serde_json::json!({ "sidebar": { "containers": [
        { "global": {} },
        {
            "topAppsContainerIDs": [default, "fav"],
            "spaces": [
                "space-a",
                { "id": "space-a", "title": "Home", "profile": default,
                  "newContainerIDs": [{ "pinned": {} }, "pin-a",
                      { "unpinned": { "_0": { "shared": {} } } }, "open-a"] },
                "space-b",
                { "id": "space-b", "title": "Empty", "profile": default,
                  "newContainerIDs": [{ "pinned": {} }, "pin-b"] },
                "space-work",
                // An older file: the word, then the container.
                { "id": "space-work", "title": "", "profile": work,
                  "containerIDs": ["unpinned", "open-a", "pinned", "pin-work"] },
                "space-loop",
                { "id": "space-loop", "title": "Loop", "profile": work,
                  "newContainerIDs": [{ "pinned": {} }, "pin-loop"] },
            ],
            "items": items,
        },
    ] } });
    std::fs::write(
        root.parent().unwrap().join("StorableSidebar.json"),
        sidebar.to_string(),
    )
    .unwrap();

    let profiles = discover(home.path()).remove(0).profiles;
    assert!(profiles.iter().all(|profile| profile.has_bookmarks));
    let request = |profile: &SourceProfile| ImportRequest {
        profile: profile.clone(),
        cookies: false,
        passwords: false,
        bookmarks: true,
        tabs: false,
    };
    let storage = FakeStorage::ok();
    let read = read_profile_at(&request(&profiles[0]), &storage, now())
        .unwrap()
        .bookmarks
        .unwrap();
    // As the sidebar is: the Favorites, and the one Space's pinned tabs
    // and folders with no folder around them.
    assert!(read.sidebar);
    assert_eq!(read.favorites, [page("Mail", "https://mail.example/")]);
    assert_eq!(
        read.bookmarks,
        [
            // The user's name for a tab wins over the page's.
            page("Renamed", "https://docs.example/"),
            folder(
                "Work \u{15f}",
                vec![
                    page("Wiki", "https://wiki.example/"),
                    page("Left", "https://left.example/"),
                    page("Right", "https://right.example/"),
                ]
            ),
            page("", "https://untitled.example/"),
        ]
    );
    assert_eq!((read.pages, read.skipped_unsupported), (6, 1));
    // The other profile gets its own Spaces, a folder each since two have
    // pinned tabs, and no Favorites of the first.
    let read = read_profile_at(&request(&profiles[1]), &storage, now())
        .unwrap()
        .bookmarks
        .unwrap();
    assert_eq!(read.pages, 1);
    assert!(read.favorites.is_empty());
    assert!(matches!(
        &read.bookmarks[0],
        ImportedBookmark::Folder { title, children }
            if title == "Space" && children == &[page("Job", "https://job.example/")]
    ));
    assert!(
        matches!(&read.bookmarks[1], ImportedBookmark::Folder { title, .. } if title == "Loop")
    );
    assert_eq!(storage.times_asked(), 0);
    // Another browser with a file of that name beside it reads its own
    // Bookmarks file, and an Arc without a sidebar falls back to it.
    std::fs::remove_file(root.parent().unwrap().join("StorableSidebar.json")).unwrap();
    let read = read_profile_at(&request(&profiles[0]), &storage, now())
        .unwrap()
        .bookmarks
        .unwrap();
    assert_eq!(read.pages, 3);
    assert!(!read.sidebar);
}
