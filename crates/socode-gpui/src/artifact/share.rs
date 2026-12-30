//! Handing an artifact on: its link, claude.ai where its owner can open it
//! to others, or a file. SOCode uploads nothing and changes nothing there.
use super::{Read, library::Source, library::library};
use crate::popover::MenuAction;
use gpui::{Bounds, ClipboardItem, Context, Pixels, Window};
use socode_core::artifacts::{is_address, title};
use std::path::PathBuf;

pub(super) const COPIED: &str = "Link copied";
pub(super) const COPIED_PRIVATE: &str =
    "Link copied. Others can open it only after it is shared on claude.ai.";

pub(super) struct Shared {
    pub url: String,
    pub title: String,
    /// Nobody else could open it when it was published last.
    pub private: bool,
    pub source: Source,
}

/// `saved`: there is content to make a file of.
pub(super) fn items(url: &str, saved: bool) -> Vec<MenuAction> {
    let mut items = Vec::new();
    if is_address(url) {
        items.push(MenuAction::new("share-copy-link", "Copy Link").icon("copy"));
        items.push(MenuAction::new("share-open", "Share on claude.ai").icon("external-link"));
    }
    if saved {
        items.push(MenuAction::new("share-save", "Save As…").icon("download"));
        if cfg!(target_os = "macos") {
            items.push(MenuAction::new("share-file", "Share File…").icon("share"));
        }
    }
    items
}

/// Runs a pick of [`items`] and says what came of it. The system's share menu
/// opens beside `at`.
pub(super) fn run<V: 'static>(
    id: &str,
    shared: Shared,
    at: Bounds<Pixels>,
    say: fn(&mut V, String, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) {
    match id {
        "share-copy-link" => {
            cx.write_to_clipboard(ClipboardItem::new_string(shared.url));
            let text = if shared.private {
                COPIED_PRIVATE
            } else {
                COPIED
            };
            cx.spawn(async move |this, cx| this.update(cx, |this, cx| say(this, text.into(), cx)))
                .detach();
        }
        "share-open" => cx.open_url(&shared.url),
        "share-save" | "share-file" => {
            let save = id == "share-save";
            let read = library(cx).read(cx).read(shared.source, cx);
            cx.spawn_in(window, async move |this, cx| {
                let file = (cx.background_executor())
                    .spawn(async move { file(read.await, &shared.title) })
                    .await;
                let done = match file {
                    None => Err(super::MISSING.to_owned()),
                    Some((name, content)) if save => {
                        let Ok(picker) = cx.update(|_, cx| {
                            let folder = std::env::var_os("HOME")
                                .map(|home| PathBuf::from(home).join("Downloads"))
                                .filter(|folder| folder.is_dir())
                                .unwrap_or_else(std::env::temp_dir);
                            cx.prompt_for_new_path(&folder, Some(&name))
                        }) else {
                            return;
                        };
                        let Ok(Ok(Some(path))) = picker.await else {
                            return;
                        };
                        cx.background_executor()
                            .spawn(async move {
                                let name = path.file_name().unwrap_or_default().to_string_lossy();
                                match std::fs::write(&path, content) {
                                    Ok(()) => Ok(format!("Saved to {name}")),
                                    Err(error) => Err(format!("Could not save it: {error}")),
                                }
                            })
                            .await
                    }
                    Some((name, content)) => {
                        let Ok(copy) =
                            cx.update(|_, cx| library(cx).read(cx).share_file(name, content, cx))
                        else {
                            return;
                        };
                        match copy.await {
                            Ok(path) => {
                                let _ = cx.update(|window, _| {
                                    crate::browser::show_share_menu(&path, at, window)
                                });
                                return;
                            }
                            Err(error) => Err(error),
                        }
                    }
                };
                let text = done.unwrap_or_else(|error| error);
                let _ = this.update(cx, |this, cx| say(this, text, cx));
            })
            .detach();
        }
        _ => {}
    }
}

/// The name and content of the file made of an artifact.
pub(super) fn file(read: Read, title: &str) -> Option<(String, Vec<u8>)> {
    let (kind, content) = match read {
        Read::Html(page) => ("html".to_owned(), complete(&page, title).into_bytes()),
        Read::Markdown(text) => ("md".to_owned(), text.into_bytes()),
        Read::Other(path) => (
            path.extension()?.to_string_lossy().into_owned(),
            std::fs::read(&path).ok()?,
        ),
        Read::Missing => return None,
    };
    Some((format!("{}.{kind}", safe_name(title)), content))
}

fn safe_name(title: &str) -> String {
    let clean: String = (title.chars())
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean: String = clean.trim_matches(['.', ' ']).chars().take(80).collect();
    if clean.is_empty() {
        "Artifact".into()
    } else {
        clean
    }
}

/// A page that opens anywhere: a fragment gets the skeleton the publisher
/// gives it.
fn complete(page: &str, name: &str) -> String {
    let start = page.trim_start().get(..9).unwrap_or_default();
    if start.eq_ignore_ascii_case("<!doctype") || start.to_ascii_lowercase().starts_with("<html") {
        return page.to_owned();
    }
    let title = if title("", Some(page)).is_empty() {
        let name = (name.replace('&', "&amp;")).replace('<', "&lt;");
        format!("<title>{name}</title>")
    } else {
        String::new()
    };
    format!(
        "<!doctype html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n{title}\
         <style>:root{{color-scheme:light dark}}</style>\n</head>\n<body>\n{page}\n</body>\n</html>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_has_what_the_artifact_allows() {
        let ids = |url: &str, saved| -> Vec<String> {
            (items(url, saved).iter())
                .map(|item| item.id.to_string())
                .collect()
        };
        let page = "https://claude.ai/artifact/plan-1";
        let link = ["share-copy-link", "share-open"];
        let file: &[&str] = if cfg!(target_os = "macos") {
            &["share-save", "share-file"]
        } else {
            &["share-save"]
        };
        assert_eq!(ids(page, true), [&link[..], file].concat());
        assert_eq!(ids(page, false), link);
        assert_eq!(ids("mono:note", true), file);
    }

    #[test]
    fn a_file_is_named_after_the_title() {
        let name = |title: &str| file(Read::Markdown("# Hi".into()), title).unwrap().0;
        assert_eq!(name("A week / two: \"why?\""), "A week two why.md");
        assert_eq!(name("../..\n"), "Artifact.md");
        assert_eq!(name(&"x".repeat(300)).len(), 83);
        assert!(file(Read::Missing, "Gone").is_none());
    }

    #[test]
    fn a_page_is_saved_complete_and_markdown_as_it_is() {
        let text = |read, title| String::from_utf8(file(read, title).unwrap().1).unwrap();
        assert_eq!(text(Read::Markdown("# Hi & bye".into()), "x"), "# Hi & bye");
        let whole = "\n<!DOCTYPE html><html><body>Hi</body></html>";
        assert_eq!(text(Read::Html(whole.into()), "x"), whole);

        let page = text(Read::Html("<p>Caf\u{e9}</p>".into()), "Q&A <1>");
        assert!(page.starts_with("<!doctype html>\n<html>"));
        assert!(page.contains("charset=\"utf-8\"") && page.contains("width=device-width"));
        assert!(page.contains("<title>Q&amp;A &lt;1></title>"));
        assert!(page.contains("<body>\n<p>Caf\u{e9}</p>\n</body>"));
        // The viewer's own frame and rules stay out of it.
        assert!(!page.contains("iframe") && !page.contains("Content-Security-Policy"));
        let titled = text(Read::Html("<title>Own</title><p>".into()), "Other");
        assert_eq!(titled.matches("<title>").count(), 1);
    }
}
