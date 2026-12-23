//! A local import is published atomically into newly allocated Spaces.
use crate::{folders::FolderId, history::HistoryEntry, Browser, SpaceId, UserProfileId};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedPage {
    pub title: String,
    pub url: String,
}
/// A tab another browser had open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedTab {
    pub title: String,
    pub url: String,
    pub pinned: bool,
}
#[derive(Clone, Debug)]
pub enum Bookmark {
    Folder {
        title: String,
        children: Vec<Bookmark>,
    },
    Page(ImportedPage),
}
#[derive(Clone, Debug, Default)]
pub struct ImportedData {
    pub bookmarks: Vec<Bookmark>,
    pub history: Vec<HistoryEntry>,
    pub tabs: Vec<ImportedPage>,
    /// Whole profiles from a browser with Spaces (Arc), recreated as they were.
    pub profiles: Vec<ImportedProfile>,
}
/// A source profile with its own Spaces and Favorites.
#[derive(Clone, Debug, Default)]
pub struct ImportedProfile {
    /// `None` imports into the chosen destination profile; a name imports
    /// into the local profile of that name, created if needed.
    pub name: Option<String>,
    pub spaces: Vec<ImportedSpace>,
    pub favorites: Vec<ImportedPage>,
    pub history: Vec<HistoryEntry>,
}
#[derive(Clone, Debug, Default)]
pub struct ImportedSpace {
    pub title: String,
    pub hue: Option<f32>,
    pub pinned: Vec<Bookmark>,
    pub tabs: Vec<ImportedPage>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportCounts {
    pub bookmarks: usize,
    pub folders: usize,
    pub history: usize,
    pub tabs: usize,
}

fn web(url: &str) -> bool {
    url::Url::parse(url)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
}
fn bookmarks(
    browser: &mut Browser,
    space: SpaceId,
    parent: Option<FolderId>,
    nodes: &[Bookmark],
    now: SystemTime,
    counts: &mut ImportCounts,
) -> Result<(), &'static str> {
    for node in nodes {
        match node {
            Bookmark::Folder { title, children } => {
                let folder = browser
                    .create_folder(
                        space,
                        parent,
                        if title.trim().is_empty() {
                            "Untitled"
                        } else {
                            title
                        },
                    )
                    .ok_or("A bookmark folder exceeds the supported nesting depth.")?;
                counts.folders += 1;
                bookmarks(browser, space, Some(folder), children, now, counts)?;
            }
            Bookmark::Page(page) if web(&page.url) => {
                let id = browser.new_tab(page.url.clone(), now);
                browser.set_title(id, page.title.clone());
                if !page.title.trim().is_empty() {
                    browser.rename_tab(id, &page.title);
                }
                browser.toggle_pin(id);
                if let Some(parent) = parent {
                    if !browser.move_item_to_folder(id, parent) {
                        return Err("Cannot place an imported bookmark.");
                    }
                }
                counts.bookmarks += 1;
            }
            _ => {}
        }
    }
    Ok(())
}
/// The folder named `name` directly in `parent` (`None`: the Space's
/// pinned root), when there is one that is the user's own.
fn child_folder(
    browser: &Browser,
    space: SpaceId,
    parent: Option<FolderId>,
    name: &str,
) -> Option<FolderId> {
    let space = browser.spaces.iter().find(|entry| entry.id == space)?;
    let items = match parent {
        Some(parent) => &space.folders.iter().find(|f| f.id == parent)?.items,
        None => &space.pinned_items,
    };
    items.iter().find_map(|item| match item {
        crate::folders::PinnedItem::Folder(id) => (space.folders.iter())
            .find(|f| f.id == *id && f.live.is_none() && f.name == name.trim())
            .map(|f| f.id),
        _ => None,
    })
}
/// Adds `nodes` to the folder `parent` of the active Space (`None`: its
/// pinned root), using the folders and leaving out the pages it has
/// already.
fn merge_bookmarks(
    browser: &mut Browser,
    space: SpaceId,
    parent: Option<FolderId>,
    nodes: &[Bookmark],
    now: SystemTime,
    counts: &mut ImportCounts,
) -> Result<(), &'static str> {
    let items = match parent {
        Some(parent) => browser.folder(parent).map(|folder| folder.items.clone()),
        None => (browser.spaces.iter())
            .find(|entry| entry.id == space)
            .map(|entry| entry.pinned_items.clone()),
    };
    let mut held: std::collections::HashSet<String> = items
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| browser.pinned_item_tab(space, item))
        .filter_map(|tab| browser.all_tabs().find(|entry| entry.id == tab))
        .map(|tab| tab.pinned_url.clone().unwrap_or_else(|| tab.url.clone()))
        .collect();
    for node in nodes {
        match node {
            Bookmark::Folder { title, children } => {
                let title = if title.trim().is_empty() {
                    "Untitled"
                } else {
                    title.trim()
                };
                let folder = match child_folder(browser, space, parent, title) {
                    Some(folder) => folder,
                    None => {
                        counts.folders += 1;
                        (browser.create_folder(space, parent, title))
                            .ok_or("A bookmark folder exceeds the supported nesting depth.")?
                    }
                };
                merge_bookmarks(browser, space, Some(folder), children, now, counts)?;
            }
            Bookmark::Page(page) if web(&page.url) && held.insert(page.url.clone()) => {
                let id = browser.new_tab(page.url.clone(), now);
                browser.set_title(id, page.title.clone());
                if !page.title.trim().is_empty() {
                    browser.rename_tab(id, &page.title);
                }
                // Not one Undo step per bookmark.
                browser.toggle_pin_unrecorded(id);
                if let Some(parent) = parent {
                    if !browser.move_item_to_folder(id, parent) {
                        return Err("Cannot place an imported bookmark.");
                    }
                }
                counts.bookmarks += 1;
            }
            _ => {}
        }
    }
    Ok(())
}
impl Browser {
    /// Adds a Space owned by `profile` and makes it current.
    fn import_space(
        &mut self,
        profile: UserProfileId,
        name: &str,
        hue: f32,
    ) -> Result<SpaceId, &'static str> {
        let space = self.add_space(name, hue);
        self.assign_space_user_profile(space, profile)
            .map_err(|_| "Cannot assign the imported Space.")?;
        let index = self
            .spaces
            .iter()
            .position(|candidate| candidate.id == space)
            .unwrap();
        self.switch_space(index);
        Ok(space)
    }
    /// Tabs open in the current Space, in source order.
    fn import_tabs(&mut self, tabs: &[ImportedPage], now: SystemTime, counts: &mut ImportCounts) {
        // new_tab inserts at the front; preserve source window/tab ordering.
        for page in tabs.iter().rev().filter(|page| web(&page.url)) {
            let id = self.new_tab(page.url.clone(), now);
            self.set_title(id, page.title.clone());
            counts.tabs += 1;
        }
    }
    /// Opens another browser's open tabs in the Space at `space` (a browser
    /// user's), above its own in Today and in the source's order; pinned
    /// ones are pinned. A page the Space has open already is left alone, so
    /// importing again adds only what is new. The tab and the Space on
    /// screen stay. Returns how many were opened.
    pub fn import_open_tabs(
        &mut self,
        space: usize,
        tabs: &[ImportedTab],
        now: SystemTime,
    ) -> usize {
        if space >= self.spaces.len() || self.is_private() || self.is_blank() {
            return 0;
        }
        let shown = self.active_space;
        self.switch_space(space);
        let active = self.space().active_tab;
        let mut open: std::collections::HashSet<String> =
            self.space().tabs().map(|tab| tab.url.clone()).collect();
        // The first of a page opened twice is the one kept.
        let new: Vec<&ImportedTab> = tabs
            .iter()
            .filter(|tab| web(&tab.url) && open.insert(tab.url.clone()))
            .collect();
        // new_tab inserts at the front: the last first keeps the order.
        for tab in new.iter().rev() {
            let id = self.new_tab(tab.url.clone(), now);
            if !tab.title.trim().is_empty() {
                self.set_title(id, tab.title.clone());
            }
            if tab.pinned {
                self.toggle_pin(id);
            }
        }
        let opened = new.len();
        if active.is_some() {
            self.space_mut().active_tab = active;
        }
        self.switch_space(shown);
        opened
    }
    /// Keeps another browser's bookmarks in the Space at `space` (a browser
    /// user's) as pinned tabs with the source's own folders and order: in a
    /// pinned folder named `folder`, or directly among the pinned tabs
    /// without one (a sidebar's own pinned tabs). `favorites` become the
    /// user's Favorites, and pinned tabs once those are full. Importing
    /// again merges: the folders are used again, and a page a folder (or
    /// the Favorites) holds already is not added twice. All or nothing: a
    /// tree that cannot be placed leaves the browser as it was. The tab and
    /// the Space on screen stay. Returns what was added.
    pub fn import_bookmarks(
        &mut self,
        space: usize,
        folder: Option<&str>,
        nodes: &[Bookmark],
        favorites: &[ImportedPage],
        now: SystemTime,
    ) -> Result<ImportCounts, &'static str> {
        if space >= self.spaces.len() || self.is_private() || self.is_blank() {
            return Err("Choose an existing browser user.");
        }
        let mut next = self.clone();
        next.switch_space(space);
        let active = next.space().active_tab;
        let id = next.space().id;
        let top = match folder {
            None => None,
            Some(folder) => Some(match child_folder(&next, id, None, folder) {
                Some(top) => top,
                None => {
                    let top = (next.create_folder(id, None, folder))
                        .ok_or("The bookmarks folder could not be created.")?;
                    // A long list: closed until the user opens it.
                    next.set_folder_collapsed(top, true);
                    top
                }
            }),
        };
        let mut counts = ImportCounts::default();
        let mut favorite: std::collections::HashSet<String> = (next.active_user_profile())
            .favorites
            .iter()
            .map(|tab| tab.pinned_url.clone().unwrap_or_else(|| tab.url.clone()))
            .collect();
        let mut overflow = Vec::new();
        for page in favorites {
            if !web(&page.url) || !favorite.insert(page.url.clone()) {
                continue;
            }
            if next.favorite_count() >= crate::favorites::MAX_FAVORITES {
                // No room left: a pinned tab, after the Favorites.
                overflow.push(Bookmark::Page(page.clone()));
                continue;
            }
            let tab = next.new_tab(page.url.clone(), now);
            next.set_title(tab, page.title.clone());
            if !page.title.trim().is_empty() {
                next.rename_tab(tab, &page.title);
            }
            if !next.favorite_tab(tab) {
                return Err("Cannot place an imported favorite.");
            }
            counts.bookmarks += 1;
        }
        merge_bookmarks(&mut next, id, top, &overflow, now, &mut counts)?;
        merge_bookmarks(&mut next, id, top, nodes, now, &mut counts)?;
        if active.is_some() {
            next.space_mut().active_tab = active;
        }
        next.switch_space(self.active_space);
        *self = next;
        Ok(counts)
    }
    fn import_history(
        &mut self,
        profile: UserProfileId,
        history: &[HistoryEntry],
        counts: &mut ImportCounts,
    ) {
        let target = self.user_profile_mut(profile).unwrap();
        let mut history_index = target
            .history
            .iter()
            .enumerate()
            .map(|(i, entry)| (entry.url.clone(), i))
            .collect::<std::collections::HashMap<_, _>>();
        for entry in history {
            if !web(&entry.url) {
                continue;
            }
            if let Some(index) = history_index.get(&entry.url) {
                let previous = &mut target.history[*index];
                let visits = previous.visit_count.max(entry.visit_count);
                if previous.visited_at < entry.visited_at {
                    *previous = entry.clone();
                }
                previous.visit_count = visits.max(1);
            } else {
                history_index.insert(entry.url.clone(), target.history.len());
                let mut entry = entry.clone();
                entry.visit_count = entry.visit_count.max(1);
                target.history.push(entry);
            }
            counts.history += 1;
        }
        target
            .history
            .sort_by_key(|entry| std::cmp::Reverse(entry.visited_at));
    }
    pub fn import_local(
        &mut self,
        profile: UserProfileId,
        name: &str,
        data: &ImportedData,
        now: SystemTime,
    ) -> Result<(SpaceId, ImportCounts), &'static str> {
        if self.is_private() || self.is_blank() || self.user_profile(profile).is_none() {
            return Err("Choose an existing local profile.");
        }
        if name.trim().is_empty() {
            return Err("The imported Space needs a name.");
        }
        let mut next = self.clone();
        let mut counts = ImportCounts::default();
        let mut first = None;
        // Plain bookmarks and tabs go to one Space named after the source.
        if data.profiles.is_empty() || !data.bookmarks.is_empty() || !data.tabs.is_empty() {
            let space = next.import_space(profile, name, self.space().hue)?;
            bookmarks(&mut next, space, None, &data.bookmarks, now, &mut counts)?;
            next.import_tabs(&data.tabs, now, &mut counts);
            first = Some(space);
        }
        next.import_history(profile, &data.history, &mut counts);
        for imported in &data.profiles {
            let owner = match imported.name.as_deref().map(str::trim) {
                None | Some("") => profile,
                Some(name) => {
                    let existing = next
                        .user_profiles()
                        .find(|p| p.name() == name)
                        .map(|p| p.id());
                    match existing {
                        Some(existing) => existing,
                        None => next
                            .create_user_profile(name)
                            .map_err(|_| "The import profile could not be created.")?,
                    }
                }
            };
            let mut spaces = imported.spaces.clone();
            if spaces.is_empty() && !imported.favorites.is_empty() {
                // Favorites live in a profile's Spaces; give them one.
                spaces.push(ImportedSpace {
                    title: imported.name.clone().unwrap_or_else(|| name.to_owned()),
                    ..Default::default()
                });
            }
            let mut home = None;
            for imported_space in &spaces {
                let title = imported_space.title.trim();
                let space = next.import_space(
                    owner,
                    if title.is_empty() { "Space" } else { title },
                    imported_space.hue.unwrap_or(self.space().hue),
                )?;
                bookmarks(
                    &mut next,
                    space,
                    None,
                    &imported_space.pinned,
                    now,
                    &mut counts,
                )?;
                next.import_tabs(&imported_space.tabs, now, &mut counts);
                home.get_or_insert(space);
                first.get_or_insert(space);
            }
            if let Some(home) = home {
                let index = next.spaces.iter().position(|s| s.id == home).unwrap();
                next.switch_space(index);
                for page in imported.favorites.iter().filter(|page| web(&page.url)) {
                    let id = next.new_tab(page.url.clone(), now);
                    next.set_title(id, page.title.clone());
                    if !page.title.trim().is_empty() {
                        next.rename_tab(id, &page.title);
                    }
                    if next.favorite_tab(id) {
                        counts.bookmarks += 1;
                    } else {
                        // Over the Favorites limit: keep it as a pinned tab.
                        next.toggle_pin(id);
                    }
                }
            }
            next.import_history(owner, &imported.history, &mut counts);
        }
        if counts == ImportCounts::default() && first.is_none() {
            return Err("There was nothing to import.");
        }
        let first = first.unwrap_or(next.space().id);
        let index = next.spaces.iter().position(|s| s.id == first).unwrap();
        next.switch_space(index);
        *self = next;
        Ok((first, counts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_preserves_order_folders_and_existing_profile_data_and_skips_unsafe_urls() {
        let mut b = Browser::new();
        let original = b.spaces[0].id;
        let other = b.create_user_profile("Imported").unwrap();
        let time = SystemTime::UNIX_EPOCH;
        b.record_visit(
            other,
            "https://old.example",
            time + std::time::Duration::from_secs(50),
        );
        let page = |title: &str, url: &str| ImportedPage {
            title: title.into(),
            url: url.into(),
        };
        let data = ImportedData {
            bookmarks: vec![
                Bookmark::Folder {
                    title: "Work".into(),
                    children: vec![
                        Bookmark::Page(page("A", "https://a.example")),
                        Bookmark::Folder {
                            title: "Empty".into(),
                            children: vec![],
                        },
                    ],
                },
                Bookmark::Page(page("Bad", "javascript:alert(1)")),
            ],
            tabs: vec![
                page("First", "https://first.example"),
                page("Second", "https://second.example"),
            ],
            history: vec![HistoryEntry {
                url: "https://old.example".into(),
                title: "Older".into(),
                visited_at: time,
                visit_count: 6,
            }],
            profiles: vec![],
        };
        let (space, counts) = b.import_local(other, "From Chrome", &data, time).unwrap();
        assert_ne!(space, original);
        assert_eq!(
            counts,
            ImportCounts {
                bookmarks: 1,
                folders: 2,
                tabs: 2,
                history: 1
            }
        );
        assert_eq!(b.space().user_profile_id, other);
        assert_eq!(
            b.space()
                .today
                .iter()
                .map(|t| t.title.as_str())
                .collect::<Vec<_>>(),
            ["First", "Second"]
        );
        let pin = b.space().pinned[0].id;
        b.set_title(pin, "Live title".to_owned());
        assert_eq!(b.space().pinned[0].title, "A");
        assert_eq!(b.space().folders.len(), 2);
        assert_eq!(b.folder_path(b.space().folders[1].id), "Work / Empty");
        assert_eq!(
            b.user_profile(other).unwrap().history[0].visited_at,
            time + std::time::Duration::from_secs(50)
        );
        assert!(b.spaces[0].pinned.is_empty());
        let saved = crate::session::from_json(&crate::session::to_json(&b)).unwrap();
        assert_eq!(saved.space().pinned[0].title, "A");
        assert_eq!(saved.user_profile(other).unwrap().history[0].visit_count, 6);
        b.import_local(other, "Repeated import", &data, time)
            .unwrap();
        assert_eq!(b.user_profile(other).unwrap().history.len(), 1);
        assert_eq!(b.user_profile(other).unwrap().history[0].visit_count, 6);
    }
    #[test]
    fn overdeep_or_private_import_cannot_publish_half_a_space() {
        let mut b = Browser::new();
        let before = crate::session::to_json(&b);
        let mut node = Bookmark::Folder {
            title: "Bottom".into(),
            children: vec![],
        };
        for _ in 0..40 {
            node = Bookmark::Folder {
                title: "Nested".into(),
                children: vec![node],
            };
        }
        assert!(b
            .import_local(
                b.active_user_profile_id(),
                "Import",
                &ImportedData {
                    bookmarks: vec![node],
                    ..Default::default()
                },
                SystemTime::UNIX_EPOCH
            )
            .is_err());
        assert_eq!(crate::session::to_json(&b), before);
        let mut private = Browser::new_private();
        assert!(private
            .import_local(
                private.active_user_profile_id(),
                "Import",
                &ImportedData::default(),
                SystemTime::UNIX_EPOCH
            )
            .is_err());
    }
    #[test]
    fn whole_browser_import_recreates_spaces_favorites_and_profiles() {
        let mut b = Browser::new();
        let main = b.space().user_profile_id;
        let time = SystemTime::UNIX_EPOCH;
        let page = |url: &str| ImportedPage {
            title: "T".into(),
            url: url.into(),
        };
        let visit = |url: &str| HistoryEntry {
            url: url.into(),
            title: String::new(),
            visited_at: time,
            visit_count: 1,
        };
        let data = ImportedData {
            profiles: vec![
                ImportedProfile {
                    name: None,
                    spaces: vec![
                        ImportedSpace {
                            title: "Home".into(),
                            hue: Some(200.),
                            pinned: vec![Bookmark::Folder {
                                title: "Docs".into(),
                                children: vec![Bookmark::Page(page("https://docs.example"))],
                            }],
                            tabs: vec![page("https://open.example")],
                        },
                        ImportedSpace {
                            title: "Side".into(),
                            ..Default::default()
                        },
                    ],
                    favorites: vec![page("https://mail.example")],
                    history: vec![visit("https://seen.example")],
                },
                ImportedProfile {
                    name: Some("Job".into()),
                    spaces: vec![],
                    favorites: vec![],
                    history: vec![visit("https://job.example")],
                },
            ],
            ..Default::default()
        };
        let before = b.spaces.len();
        let (space, counts) = b.import_local(main, "From Arc", &data, time).unwrap();
        // No extra "From Arc" Space: the source's own Spaces arrive instead.
        assert_eq!(b.spaces.len(), before + 2);
        let home = b.spaces.iter().find(|s| s.id == space).unwrap();
        assert_eq!(
            (home.name.as_str(), home.hue, home.user_profile_id),
            ("Home", 200., main)
        );
        assert_eq!(home.folders.len(), 1);
        assert_eq!(home.today.len(), 1);
        assert!(b.spaces.iter().any(|s| s.name == "Side"));
        assert_eq!(b.user_profile(main).unwrap().favorites.len(), 1);
        let job = b.user_profiles().find(|p| p.name() == "Job").unwrap();
        assert_eq!(job.history.len(), 1);
        assert_eq!(counts.history, 2);
        assert_eq!(counts.tabs, 1);
    }
    #[test]
    fn open_tabs_join_a_users_space_in_order_once_and_leave_the_screen_alone() {
        let mut b = Browser::new();
        let time = SystemTime::UNIX_EPOCH;
        let other = b.create_user_profile("Work").unwrap();
        b.add_space("Work", 10.);
        b.spaces[1].user_profile_id = other;
        let mine = b.new_tab("https://mine.example/", time);
        let tab = |url: &str, title: &str, pinned: bool| ImportedTab {
            title: title.into(),
            url: url.into(),
            pinned,
        };
        let tabs = [
            tab("https://a.example/", "A", false),
            tab("https://pinned.example/", "Pinned", true),
            tab("chrome://settings/", "Settings", false),
            tab("https://b.example/", "", false),
            tab("https://a.example/", "A again", false),
        ];
        assert_eq!(b.import_open_tabs(1, &tabs, time), 3);
        // The user on screen and its tab stay.
        assert_eq!(b.active_space, 0);
        assert_eq!(b.space().active_tab, Some(mine));
        assert_eq!(b.spaces[0].today.len(), 1);
        let work = &b.spaces[1];
        let today: Vec<(&str, &str)> = (work.today.iter())
            .map(|t| (t.url.as_str(), t.title.as_str()))
            .collect();
        assert_eq!(
            today,
            [
                ("https://a.example/", "A"),
                ("https://b.example/", "https://b.example/")
            ]
        );
        assert_eq!(work.pinned.len(), 1);
        assert_eq!(work.pinned[0].url, "https://pinned.example/");
        // Importing again opens only what is new.
        let more = [
            tab("https://a.example/", "A", false),
            tab("https://c.example/", "C", false),
        ];
        assert_eq!(b.import_open_tabs(1, &more, time), 1);
        assert_eq!(b.spaces[1].today[0].url, "https://c.example/");
        assert_eq!(b.import_open_tabs(9, &more, time), 0);
        assert_eq!(Browser::new_private().import_open_tabs(0, &more, time), 0);
    }
    #[test]
    fn bookmarks_join_a_users_space_in_a_folder_and_a_second_import_merges() {
        let mut b = Browser::new();
        let time = SystemTime::UNIX_EPOCH;
        let other = b.create_user_profile("Work").unwrap();
        b.add_space("Work", 10.);
        b.spaces[1].user_profile_id = other;
        let mine = b.new_tab("https://mine.example/", time);
        let page = |title: &str, url: &str| {
            Bookmark::Page(ImportedPage {
                title: title.into(),
                url: url.into(),
            })
        };
        let nodes = vec![
            page("Mail", "https://mail.example/"),
            Bookmark::Folder {
                title: "Work".into(),
                children: vec![
                    page("Docs", "https://docs.example/"),
                    page("Bad", "javascript:alert(1)"),
                    page("Wiki", "https://wiki.example/"),
                ],
            },
            page("Mail again", "https://mail.example/"),
        ];
        let counts = b
            .import_bookmarks(1, Some("Chrome Bookmarks"), &nodes, &[], time)
            .unwrap();
        assert_eq!((counts.bookmarks, counts.folders), (3, 1));
        // The user on screen, its tab and its Space are as they were.
        assert_eq!(b.active_space, 0);
        assert_eq!(b.space().active_tab, Some(mine));
        assert!(b.spaces[0].pinned.is_empty() && b.spaces[0].folders.is_empty());
        let work = &b.spaces[1];
        assert!(work.today.is_empty());
        let paths: Vec<String> = (work.folders.iter())
            .map(|folder| b.folder_path(folder.id))
            .collect();
        assert_eq!(paths, ["Chrome Bookmarks", "Chrome Bookmarks / Work"]);
        assert!(work.folders[0].collapsed);
        let titles = |folder: usize| -> Vec<String> {
            (b.spaces[1].folders[folder].items.iter())
                .filter_map(|item| b.pinned_item_tab(b.spaces[1].id, *item))
                .filter_map(|tab| b.all_tabs().find(|entry| entry.id == tab))
                .map(|tab| tab.custom_title.clone().unwrap_or_default())
                .collect()
        };
        // The source's order, the folder in its place.
        assert_eq!(titles(0), ["Mail"]);
        assert_eq!(b.spaces[1].folders[0].items.len(), 2);
        assert_eq!(titles(1), ["Docs", "Wiki"]);
        // Again, with one more page and one more folder: only they are new.
        let mut more = nodes.clone();
        more.push(page("New", "https://new.example/"));
        more.push(Bookmark::Folder {
            title: "Later".into(),
            children: vec![],
        });
        let counts = b
            .import_bookmarks(1, Some("Chrome Bookmarks"), &more, &[], time)
            .unwrap();
        assert_eq!((counts.bookmarks, counts.folders), (1, 1));
        assert_eq!(b.spaces[1].pinned.len(), 4);
        assert_eq!(b.spaces[1].folders.len(), 3);
        let saved = crate::session::from_json(&crate::session::to_json(&b)).unwrap();
        assert_eq!(saved.spaces[1].pinned.len(), 4);
        // Too deep a tree leaves everything as it was.
        let mut node = page("Bottom", "https://bottom.example/");
        for _ in 0..40 {
            node = Bookmark::Folder {
                title: "Nested".into(),
                children: vec![node],
            };
        }
        let before = crate::session::to_json(&b);
        assert!(b
            .import_bookmarks(1, Some("Deep"), &[node], &[], time)
            .is_err());
        assert_eq!(crate::session::to_json(&b), before);
        assert!(b.import_bookmarks(9, None, &more, &[], time).is_err());
    }
    #[test]
    fn a_sidebar_lands_as_favorites_and_pinned_tabs_with_its_folders() {
        let mut b = Browser::new();
        let time = SystemTime::UNIX_EPOCH;
        let mine = b.new_tab("https://mine.example/", time);
        let page = |title: &str, url: &str| ImportedPage {
            title: title.into(),
            url: url.into(),
        };
        let favorites = [
            page("Mail", "https://mail.example/"),
            page("Chat", "https://chat.example/"),
        ];
        let pinned = vec![
            Bookmark::Page(page("gmail", "https://gmail.example/")),
            Bookmark::Folder {
                title: "Dev".into(),
                children: vec![Bookmark::Page(page("CI", "https://ci.example/"))],
            },
            Bookmark::Page(page("Dashboard", "https://dash.example/")),
        ];
        let counts = b
            .import_bookmarks(0, None, &pinned, &favorites, time)
            .unwrap();
        assert_eq!((counts.bookmarks, counts.folders), (5, 1));
        assert_eq!(b.space().active_tab, Some(mine));
        let favorite: Vec<&str> = (b.active_user_profile().favorites.iter())
            .map(|tab| tab.url.as_str())
            .collect();
        assert_eq!(favorite, ["https://mail.example/", "https://chat.example/"]);
        // Directly under Pinned, in the sidebar's order, no folder around.
        let space = b.space().id;
        let rows: Vec<String> = (b.pinned_rows(space, true).iter())
            .map(|row| match row.item {
                crate::folders::PinnedItem::Folder(id) => {
                    format!("{}[{}]", row.depth, b.folder(id).unwrap().name)
                }
                item => {
                    let tab = b.pinned_item_tab(space, item).unwrap();
                    let tab = b.all_tabs().find(|entry| entry.id == tab).unwrap();
                    format!("{}{}", row.depth, tab.custom_title.clone().unwrap())
                }
            })
            .collect();
        assert_eq!(rows, ["0gmail", "0[Dev]", "1CI", "0Dashboard"]);
        assert!(!b.space().folders[0].collapsed);
        // Again: nothing twice, and a new pin joins the end.
        let mut more = pinned.clone();
        more.push(Bookmark::Page(page("New", "https://new.example/")));
        let counts = b
            .import_bookmarks(0, None, &more, &favorites, time)
            .unwrap();
        assert_eq!((counts.bookmarks, counts.folders), (1, 0));
        assert_eq!(b.active_user_profile().favorites.len(), 2);
        assert_eq!(b.space().folders.len(), 1);
        // Favorites beyond the limit become pinned tabs.
        let many: Vec<ImportedPage> = (0..crate::favorites::MAX_FAVORITES + 1)
            .map(|n| page("F", &format!("https://f{n}.example/")))
            .collect();
        let counts = b.import_bookmarks(0, None, &[], &many, time).unwrap();
        assert_eq!(counts.bookmarks, many.len());
        assert_eq!(b.favorite_count(), crate::favorites::MAX_FAVORITES);
    }
}
