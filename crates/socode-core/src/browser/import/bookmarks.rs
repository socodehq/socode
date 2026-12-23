//! A Chromium profile's bookmarks: the `Bookmarks` file, JSON and not
//! encrypted. Its roots are the bookmarks bar, "Other bookmarks" and the
//! ones synced from a phone; a node is a `url` or a `folder` of nodes.

use super::{ImportError, SourceBrowser};
use std::path::{Path, PathBuf};

/// A bookmark or a folder of them, as the source browser kept it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportedBookmark {
    Folder {
        title: String,
        children: Vec<ImportedBookmark>,
    },
    Page {
        title: String,
        url: String,
    },
}

/// What the `Bookmarks` file gave.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BookmarkRead {
    /// The bookmarks bar's own nodes, then a folder for each other root
    /// that holds anything, under the name the browser gives it.
    pub bookmarks: Vec<ImportedBookmark>,
    /// The source's Favorites (Arc's top row), pages only: kept as the
    /// user's Favorites.
    pub favorites: Vec<ImportedBookmark>,
    /// The bookmarks are a sidebar's pinned tabs and folders: kept directly
    /// among the user's pinned tabs, not in a folder named after the
    /// browser.
    pub sidebar: bool,
    /// How many pages `bookmarks` and `favorites` hold, at any depth.
    pub pages: usize,
    /// Bookmarks that are not web pages (`javascript:`, `chrome:`, files).
    pub skipped_unsupported: usize,
}

/// Folders nested deeper than this are left out: no browser makes them,
/// and a file that does must not exhaust the stack.
const MAX_DEPTH: usize = 64;

/// Where a profile's bookmarks are read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BookmarkSource {
    /// Chromium's `Bookmarks` file.
    File(PathBuf),
    /// Arc's sidebar ([`super::arc`]), for the profile in this folder.
    ArcSidebar {
        path: PathBuf,
        profile_folder: String,
    },
}

/// Where `browser` keeps the bookmarks of the profile in `profile_dir`,
/// when it has any. Arc's are its sidebar: its `Bookmarks` file only holds
/// what it once imported from another browser.
pub fn source(browser: SourceBrowser, profile_dir: &Path) -> Option<BookmarkSource> {
    if browser == SourceBrowser::Arc {
        if let Some(path) = super::arc::sidebar_path(profile_dir) {
            let profile_folder = profile_dir.file_name()?.to_str()?.to_owned();
            return Some(BookmarkSource::ArcSidebar {
                path,
                profile_folder,
            });
        }
    }
    bookmarks_path(profile_dir).map(BookmarkSource::File)
}

/// Reads the bookmarks at `source`.
pub fn read(source: &BookmarkSource) -> Result<BookmarkRead, ImportError> {
    match source {
        BookmarkSource::File(path) => read_bookmarks(path),
        BookmarkSource::ArcSidebar {
            path,
            profile_folder,
        } => super::arc::read_sidebar(path, profile_folder),
    }
}

/// The profile's bookmarks file, when it has one.
pub fn bookmarks_path(profile_dir: &Path) -> Option<PathBuf> {
    Some(profile_dir.join("Bookmarks")).filter(|path| path.is_file())
}

/// Reads the bookmarks file at `path`.
pub fn read_bookmarks(path: &Path) -> Result<BookmarkRead, ImportError> {
    let unreadable = |why: String| ImportError::Unreadable(format!("{}: {why}", path.display()));
    let bytes = std::fs::read(path).map_err(|e| unreadable(e.to_string()))?;
    let file: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| unreadable(e.to_string()))?;
    let roots = (file.get("roots").and_then(|roots| roots.as_object()))
        .ok_or_else(|| unreadable("it has no bookmark roots".into()))?;
    let mut read = BookmarkRead::default();
    if let Some(bar) = roots.get("bookmark_bar") {
        read.bookmarks = children(bar, 0, &mut read);
    }
    // The bar first, then the others in the order the browser shows them;
    // a root this code does not know comes last.
    let mut others: Vec<&String> = roots.keys().filter(|key| *key != "bookmark_bar").collect();
    others.sort_by_key(|key| match key.as_str() {
        "other" => 0,
        "synced" => 1,
        _ => 2,
    });
    for key in others {
        let root = &roots[key];
        let nodes = children(root, 1, &mut read);
        if !nodes.is_empty() {
            let title = (root.get("name").and_then(|name| name.as_str()))
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(key);
            read.bookmarks.push(ImportedBookmark::Folder {
                title: title.to_owned(),
                children: nodes,
            });
        }
    }
    Ok(read)
}

fn children(
    folder: &serde_json::Value,
    depth: usize,
    read: &mut BookmarkRead,
) -> Vec<ImportedBookmark> {
    let Some(nodes) = folder.get("children").and_then(|nodes| nodes.as_array()) else {
        return Vec::new();
    };
    let text = |node: &serde_json::Value, key: &str| -> String {
        (node.get(key).and_then(|value| value.as_str()))
            .unwrap_or_default()
            .to_owned()
    };
    let mut out = Vec::new();
    for node in nodes {
        match node.get("type").and_then(|kind| kind.as_str()) {
            Some("folder") if depth < MAX_DEPTH => out.push(ImportedBookmark::Folder {
                title: text(node, "name"),
                children: children(node, depth + 1, read),
            }),
            Some("url") => {
                let url = text(node, "url");
                if is_web(&url) {
                    read.pages += 1;
                    out.push(ImportedBookmark::Page {
                        title: text(node, "name"),
                        url,
                    });
                } else {
                    read.skipped_unsupported += 1;
                }
            }
            _ => {}
        }
    }
    out
}

pub(super) fn is_web(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}
