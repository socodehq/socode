//! The tabs a Chromium profile had open: its last session, from the
//! `Sessions/Session_<time>` files (Chromium's `components/sessions`).
//!
//! A session file is a log: `SNSS`, a version, then commands of a 16-bit
//! size, an 8-bit id and a payload. The browser first writes the state it
//! started with and a marker, then appends what changes, so the newest file
//! that has its marker says what is open now, the browser running or not.
//! Only what a tab list needs is read: which window a tab is in, its place,
//! its pages and the one shown, whether it is pinned, and what was closed.

use super::ImportError;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A tab the source browser had open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
}

/// What the last session gave.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabRead {
    /// The web pages open, window by window, in each window's order.
    pub tabs: Vec<ImportedTab>,
    /// Tabs that were not web pages (the new tab page, settings, files).
    pub skipped_unsupported: usize,
    /// The session is encrypted (file version 5), which is not read.
    pub encrypted: bool,
}

const SIGNATURE: &[u8; 4] = b"SNSS";
/// Clear text with a marker after the initial state; the only one read.
const VERSION_WITH_MARKER: i32 = 3;
/// Encrypted with the browser's OSCrypt key.
const VERSION_ENCRYPTED: i32 = 5;

const SET_TAB_WINDOW: u8 = 0;
const SET_TAB_INDEX_IN_WINDOW: u8 = 2;
const PRUNED_FROM_BACK: u8 = 5;
const UPDATE_TAB_NAVIGATION: u8 = 6;
const SET_SELECTED_NAVIGATION_INDEX: u8 = 7;
const SET_WINDOW_TYPE: u8 = 9;
const PRUNED_FROM_FRONT: u8 = 11;
const SET_PINNED_STATE: u8 = 12;
const TAB_CLOSED: u8 = 16;
const WINDOW_CLOSED: u8 = 17;
const PRUNED: u8 = 24;
const INITIAL_STATE_MARKER: u8 = 255;

/// Chromium's `SessionWindow::TYPE_NORMAL`: a browser window, not an app's
/// or a popup's.
const WINDOW_TYPE_NORMAL: i32 = 0;

/// Where Chromium 148 and later keep a second, encrypted copy of the
/// session (file version 5). By default both are written; a browser set to
/// write only the encrypted one leaves `Sessions` empty or out of date.
const ENCRYPTED_DIR: &str = "Sessions_Encrypted";

/// How much newer the encrypted session may be than the clear one before
/// the clear one counts as left over from before encryption (microseconds).
/// Written together, their names are moments apart.
const STALE_AFTER: i64 = 3_600_000_000;

/// The session files of `dir` with their times (microseconds since 1601,
/// from their names), the newest first.
fn files_in(dir: &Path) -> Vec<(i64, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(i64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let time = name.to_str()?.strip_prefix("Session_")?.parse().ok()?;
            Some((time, entry.path()))
        })
        .collect();
    files.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
    files
}

/// Whether the profile has a last session, clear or encrypted.
pub fn has_session(profile_dir: &Path) -> bool {
    !files_in(&profile_dir.join("Sessions")).is_empty()
        || !files_in(&profile_dir.join(ENCRYPTED_DIR)).is_empty()
}

/// The tabs of the profile's last session: the newest session file that is
/// whole (Chromium's own rule for the session it restores). When the only
/// current session is the encrypted one, no tabs and `encrypted`.
pub fn read_tabs(profile_dir: &Path) -> Result<TabRead, ImportError> {
    let newest_encrypted =
        (files_in(&profile_dir.join(ENCRYPTED_DIR)).first()).map(|(time, _)| *time);
    let mut encrypted = false;
    for (time, path) in files_in(&profile_dir.join("Sessions")) {
        let bytes = std::fs::read(&path)
            .map_err(|e| ImportError::Unreadable(format!("{}: {e}", path.display())))?;
        match parse_session(&bytes) {
            Session::Tabs(_)
                if newest_encrypted.is_some_and(|newer| newer - time > STALE_AFTER) =>
            {
                // Left over from before the browser encrypted its sessions:
                // these are not the tabs open now.
                break;
            }
            Session::Tabs(read) => return Ok(read),
            Session::Encrypted => encrypted = true,
            Session::Invalid => {}
        }
    }
    Ok(TabRead {
        encrypted: encrypted || newest_encrypted.is_some(),
        ..Default::default()
    })
}

/// What a session file turned out to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Session {
    Tabs(TabRead),
    Encrypted,
    /// Not a session file, a version not known here, or one without its
    /// marker (the browser stopped while writing the initial state).
    Invalid,
}

#[derive(Default)]
struct Tab {
    window: i32,
    /// The tab's place in its window.
    place: i32,
    /// The tab's pages by their index in its history.
    pages: BTreeMap<i32, (String, String)>,
    current: i32,
    pinned: bool,
}

impl Tab {
    /// Removes `count` pages from `index` on and moves the later ones down,
    /// as Chromium does when history entries go.
    fn prune(&mut self, index: i32, count: i32) {
        if self.current >= index && self.current < index + count {
            self.current = index - 1;
        } else if self.current >= index + count {
            self.current -= count;
        }
        let pages = std::mem::take(&mut self.pages);
        for (at, page) in pages {
            if at < index {
                self.pages.insert(at, page);
            } else if at >= index + count {
                self.pages.insert(at - count, page);
            }
        }
    }

    /// The page shown: the first at or after the selected index, else the
    /// last one.
    fn shown(&self) -> Option<&(String, String)> {
        (self.pages.range(self.current..).next())
            .or_else(|| self.pages.iter().next_back())
            .map(|(_, page)| page)
    }
}

/// Reads a session file's bytes. A cut-off last command (the browser is
/// writing) ends the read without failing it.
pub fn parse_session(bytes: &[u8]) -> Session {
    if bytes.get(..4) != Some(SIGNATURE) {
        return Session::Invalid;
    }
    match int(bytes, 4) {
        Some(VERSION_WITH_MARKER) => {}
        Some(VERSION_ENCRYPTED) => return Session::Encrypted,
        _ => return Session::Invalid,
    }
    let mut tabs: BTreeMap<i32, Tab> = BTreeMap::new();
    // A window's type, for the windows that said theirs.
    let mut window_types: BTreeMap<i32, i32> = BTreeMap::new();
    let mut marked = false;
    let mut at = 8;
    while let Some(size) = bytes.get(at..at + 2) {
        let size = u16::from_le_bytes([size[0], size[1]]) as usize;
        let Some(command) = bytes.get(at + 2..at + 2 + size) else {
            break;
        };
        at += 2 + size;
        let Some((&id, payload)) = command.split_first() else {
            break;
        };
        // Every payload read here starts with an id and a 32-bit value.
        let pair = int(payload, 0).zip(int(payload, 4));
        match (id, pair) {
            (INITIAL_STATE_MARKER, _) => marked = true,
            (SET_TAB_WINDOW, Some((window, tab))) => tabs.entry(tab).or_default().window = window,
            (SET_TAB_INDEX_IN_WINDOW, Some((tab, place))) => {
                tabs.entry(tab).or_default().place = place
            }
            (SET_SELECTED_NAVIGATION_INDEX, Some((tab, index))) => {
                tabs.entry(tab).or_default().current = index
            }
            (SET_PINNED_STATE, Some((tab, pinned))) => {
                // A bool, padded: only its first byte counts.
                tabs.entry(tab).or_default().pinned = pinned & 0xff != 0
            }
            (SET_WINDOW_TYPE, Some((window, kind))) => {
                window_types.insert(window, kind);
            }
            (TAB_CLOSED, Some((tab, _))) => {
                tabs.remove(&tab);
            }
            (WINDOW_CLOSED, Some((window, _))) => {
                tabs.retain(|_, tab| tab.window != window);
                window_types.remove(&window);
            }
            (PRUNED_FROM_BACK, Some((tab, index))) => tabs
                .entry(tab)
                .or_default()
                .pages
                .retain(|at, _| *at < index),
            (PRUNED_FROM_FRONT, Some((tab, count))) if count > 0 => {
                tabs.entry(tab).or_default().prune(0, count)
            }
            (PRUNED, Some((tab, index))) => {
                if let Some(count) = int(payload, 8).filter(|count| *count > 0 && index >= 0) {
                    tabs.entry(tab).or_default().prune(index, count);
                }
            }
            (UPDATE_TAB_NAVIGATION, _) => {
                if let Some((tab, index, url, title)) = navigation(payload) {
                    tabs.entry(tab)
                        .or_default()
                        .pages
                        .insert(index, (url, title));
                }
            }
            _ => {}
        }
    }
    if !marked {
        return Session::Invalid;
    }
    let mut open: Vec<&Tab> = tabs
        .values()
        .filter(|tab| {
            tab.window != 0
                && window_types
                    .get(&tab.window)
                    .copied()
                    .unwrap_or(WINDOW_TYPE_NORMAL)
                    == WINDOW_TYPE_NORMAL
        })
        .collect();
    open.sort_by_key(|tab| (tab.window, tab.place));
    let mut read = TabRead::default();
    for tab in open {
        let Some((url, title)) = tab.shown() else {
            continue;
        };
        if is_web(url) {
            read.tabs.push(ImportedTab {
                url: url.clone(),
                title: title.clone(),
                pinned: tab.pinned,
            });
        } else {
            read.skipped_unsupported += 1;
        }
    }
    Session::Tabs(read)
}

fn is_web(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

fn int(bytes: &[u8], at: usize) -> Option<i32> {
    let four = bytes.get(at..at + 4)?;
    Some(i32::from_le_bytes([four[0], four[1], four[2], four[3]]))
}

/// A navigation's tab, index, address and title. The payload is a Chromium
/// pickle: a 32-bit payload size, then 32-bit values, and strings as a
/// length and their characters padded to four bytes (UTF-8 for the address,
/// UTF-16 for the title); what follows the title is not needed.
fn navigation(payload: &[u8]) -> Option<(i32, i32, String, String)> {
    let tab = int(payload, 4)?;
    let index = int(payload, 8)?;
    let mut at = 12;
    let url_len = usize::try_from(int(payload, at)?).ok()?;
    at += 4;
    let url = std::str::from_utf8(payload.get(at..at + url_len)?).ok()?;
    at += url_len.div_ceil(4) * 4;
    // A title that is cut off or missing leaves the address usable.
    let title = (|| {
        let units = usize::try_from(int(payload, at)?).ok()?;
        let bytes = payload.get(at + 4..at + 4 + units.checked_mul(2)?)?;
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        Some(String::from_utf16_lossy(&units))
    })()
    .unwrap_or_default();
    Some((tab, index, url.to_owned(), title))
}

/// Builds session files for the tests, command by command.
#[cfg(test)]
pub(crate) mod build {
    use super::*;

    pub struct SessionFile(pub Vec<u8>);

    impl SessionFile {
        pub fn new(version: i32) -> Self {
            let mut bytes = SIGNATURE.to_vec();
            bytes.extend(version.to_le_bytes());
            SessionFile(bytes)
        }

        fn command(mut self, id: u8, payload: &[u8]) -> Self {
            self.0.extend(((payload.len() + 1) as u16).to_le_bytes());
            self.0.push(id);
            self.0.extend(payload);
            self
        }

        fn pair(self, id: u8, a: i32, b: i32) -> Self {
            let payload = [a.to_le_bytes(), b.to_le_bytes()].concat();
            self.command(id, &payload)
        }

        pub fn marker(self) -> Self {
            self.command(INITIAL_STATE_MARKER, &[])
        }

        /// A tab at `place` of `window`.
        pub fn tab(self, window: i32, tab: i32, place: i32) -> Self {
            self.pair(SET_TAB_WINDOW, window, tab)
                .pair(SET_TAB_INDEX_IN_WINDOW, tab, place)
        }

        pub fn page(self, tab: i32, index: i32, url: &str, title: &str) -> Self {
            let mut body = Vec::new();
            body.extend(tab.to_le_bytes());
            body.extend(index.to_le_bytes());
            body.extend((url.len() as i32).to_le_bytes());
            body.extend(url.as_bytes());
            body.resize(body.len().div_ceil(4) * 4, 0);
            let units: Vec<u16> = title.encode_utf16().collect();
            body.extend((units.len() as i32).to_le_bytes());
            body.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
            body.resize(body.len().div_ceil(4) * 4, 0);
            // The page state follows in a real file: an empty string here.
            body.extend(0i32.to_le_bytes());
            let mut payload = (body.len() as u32).to_le_bytes().to_vec();
            payload.extend(body);
            self.command(UPDATE_TAB_NAVIGATION, &payload)
        }

        pub fn shown(self, tab: i32, index: i32) -> Self {
            self.pair(SET_SELECTED_NAVIGATION_INDEX, tab, index)
        }

        pub fn pinned(self, tab: i32) -> Self {
            self.pair(SET_PINNED_STATE, tab, 1)
        }

        pub fn window_type(self, window: i32, kind: i32) -> Self {
            self.pair(SET_WINDOW_TYPE, window, kind)
        }

        fn closed(self, id: u8, what: i32) -> Self {
            // An id, padding, and a 64-bit time.
            let mut payload = what.to_le_bytes().to_vec();
            payload.extend([0u8; 12]);
            self.command(id, &payload)
        }

        pub fn tab_closed(self, tab: i32) -> Self {
            self.closed(TAB_CLOSED, tab)
        }

        pub fn window_closed(self, window: i32) -> Self {
            self.closed(WINDOW_CLOSED, window)
        }

        /// `count` pages gone from `index` on.
        pub fn pruned(self, tab: i32, index: i32, count: i32) -> Self {
            let payload = [tab.to_le_bytes(), index.to_le_bytes(), count.to_le_bytes()].concat();
            self.command(PRUNED, &payload)
        }

        pub fn write(&self, profile_dir: &Path, time: i64) {
            let dir = profile_dir.join("Sessions");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("Session_{time}")), &self.0).unwrap();
        }
    }
}
