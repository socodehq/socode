//! Arc's sidebar: `StorableSidebar.json` beside its `User Data` folder.
//!
//! Arc does not keep what the user pinned in Chromium's `Bookmarks` file
//! (that one only holds what Arc itself once imported from another
//! browser). Its sidebar is a list of Spaces, each with a pinned and an
//! unpinned container, and a flat list of items that name their children:
//! a tab, a folder (`list`) or a container. Favorites are the `topApps`
//! container of a profile. Read here as bookmarks: the Favorites, and what
//! is pinned in the profile's Space (a folder for each Space when more
//! than one has pinned tabs). What is open and not pinned is not read.

use super::bookmarks::{is_web, BookmarkRead, ImportedBookmark};
use super::ImportError;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Folders nested deeper than this are left out, as in `bookmarks`.
const MAX_DEPTH: usize = 64;

/// The sidebar file of the Arc whose profile folder is `profile_dir`
/// (`Arc/User Data/<profile>`), when it has one.
pub fn sidebar_path(profile_dir: &Path) -> Option<PathBuf> {
    let path = profile_dir.parent()?.parent()?.join("StorableSidebar.json");
    path.is_file().then_some(path)
}

/// Reads the pinned tabs, folders and Favorites of the Spaces that browse
/// with the Chromium profile in `profile_folder` ("Default", "Profile 1").
pub fn read_sidebar(path: &Path, profile_folder: &str) -> Result<BookmarkRead, ImportError> {
    let unreadable = |why: String| ImportError::Unreadable(format!("{}: {why}", path.display()));
    let bytes = std::fs::read(path).map_err(|e| unreadable(e.to_string()))?;
    let file: Value = serde_json::from_slice(&bytes).map_err(|e| unreadable(e.to_string()))?;
    // The container that holds the Spaces; the others are app-wide state.
    let container = (file.get("sidebar"))
        .and_then(|sidebar| sidebar.get("containers")?.as_array())
        .and_then(|containers| containers.iter().find(|c| c.get("spaces").is_some()))
        .ok_or_else(|| unreadable("it has no Spaces".into()))?;
    // Ids and objects alternate in these lists: only the objects count.
    let objects = |key: &str| -> Vec<&Value> {
        (container.get(key).and_then(|list| list.as_array()))
            .map(|list| list.iter().filter(|entry| entry.is_object()).collect())
            .unwrap_or_default()
    };
    let items: HashMap<&str, &Value> = objects("items")
        .into_iter()
        .filter_map(|item| Some((item.get("id")?.as_str()?, item)))
        .collect();
    let mut read = BookmarkRead {
        sidebar: true,
        ..Default::default()
    };
    // Favorites: `topAppsContainerIDs` pairs a profile with its container.
    for (profile, id) in pairs(container.get("topAppsContainerIDs")) {
        if is_profile(profile, profile_folder) {
            if let Some(id) = id.as_str() {
                let favorites = children(id, &items, 0, &mut read);
                read.favorites.extend(pages_of(favorites));
            }
        }
    }
    let mut spaces = Vec::new();
    for space in objects("spaces") {
        if !(space.get("profile")).is_some_and(|p| is_profile(p, profile_folder)) {
            continue;
        }
        // `newContainerIDs` pairs `{"pinned": {}}` with a container;
        // older files pair the word "pinned" with it in `containerIDs`.
        let pinned = (pairs(space.get("newContainerIDs")).into_iter())
            .find(|(kind, _)| kind.get("pinned").is_some())
            .or_else(|| {
                (pairs(space.get("containerIDs")).into_iter())
                    .find(|(kind, _)| kind.as_str() == Some("pinned"))
            })
            .and_then(|(_, id)| id.as_str());
        let Some(pinned) = pinned else {
            continue;
        };
        let nodes = children(pinned, &items, 0, &mut read);
        if !nodes.is_empty() {
            let title = (space.get("title").and_then(|title| title.as_str()))
                .filter(|title| !title.trim().is_empty())
                .unwrap_or("Space");
            spaces.push((title.to_owned(), nodes));
        }
    }
    // One Space with pinned tabs: they are the sidebar. More: a folder for
    // each, since SOCode's user has one list of pinned tabs.
    if spaces.len() == 1 {
        read.bookmarks = spaces.remove(0).1;
    } else {
        read.bookmarks = (spaces.into_iter())
            .map(|(title, children)| ImportedBookmark::Folder { title, children })
            .collect();
    }
    Ok(read)
}

/// The pages of `nodes`, those inside folders too, in order.
fn pages_of(nodes: Vec<ImportedBookmark>) -> Vec<ImportedBookmark> {
    let mut pages = Vec::new();
    for node in nodes {
        match node {
            ImportedBookmark::Folder { children, .. } => pages.extend(pages_of(children)),
            page => pages.push(page),
        }
    }
    pages
}

/// A list of alternating keys and values, as pairs.
fn pairs(list: Option<&Value>) -> Vec<(&Value, &Value)> {
    (list.and_then(|list| list.as_array()))
        .map(|list| {
            (list.as_chunks::<2>().0.iter())
                .map(|[key, value]| (key, value))
                .collect()
        })
        .unwrap_or_default()
}

/// Whether an Arc profile (`{"default": true}`, or a custom one that names
/// its folder) is the Chromium profile in `folder`.
fn is_profile(profile: &Value, folder: &str) -> bool {
    if profile.get("default").is_some() {
        return folder == "Default";
    }
    (profile.get("custom"))
        .and_then(|custom| custom.get("_0")?.get("directoryBasename")?.as_str())
        .is_some_and(|name| name == folder)
}

/// What the item `id` holds, in its order.
fn children(
    id: &str,
    items: &HashMap<&str, &Value>,
    depth: usize,
    read: &mut BookmarkRead,
) -> Vec<ImportedBookmark> {
    let ids = (items.get(id))
        .and_then(|item| item.get("childrenIds")?.as_array())
        .map(|ids| ids.iter().filter_map(|id| id.as_str()).collect::<Vec<_>>())
        .unwrap_or_default();
    let mut out = Vec::new();
    for child in ids {
        let Some(item) = items.get(child) else {
            continue;
        };
        let text = |value: Option<&Value>| -> Option<String> {
            (value.and_then(|value| value.as_str()))
                .filter(|text| !text.trim().is_empty())
                .map(str::to_owned)
        };
        // The name the user gave it, when there is one.
        let title = text(item.get("title"));
        let data = item.get("data");
        if let Some(tab) = data.and_then(|data| data.get("tab")) {
            let url = text(tab.get("savedURL")).unwrap_or_default();
            if is_web(&url) {
                read.pages += 1;
                out.push(ImportedBookmark::Page {
                    title: title
                        .or_else(|| text(tab.get("savedTitle")))
                        .unwrap_or_default(),
                    url,
                });
            } else {
                read.skipped_unsupported += 1;
            }
        } else if depth >= MAX_DEPTH {
            // Too deep, or items that name each other: left out.
        } else if data.is_some_and(|data| data.get("list").is_some()) {
            out.push(ImportedBookmark::Folder {
                title: title.unwrap_or_else(|| "Folder".into()),
                children: children(child, items, depth + 1, read),
            });
        } else {
            // A split view or another group: its pages, in place.
            out.extend(children(child, items, depth + 1, read));
        }
    }
    out
}
