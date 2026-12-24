//! `socode://plugins/<publisher>/<id>[@version]` and `…/<id>/rate`
//! (marketplace.md §9.5): the website's "Install in SOCode" and "Rate in
//! SOCode". A link only ever opens a plugin's page; installing and rating
//! take the user's click there. `socode://prompt` is
//! `shell::prompt_links`'s; every other `socode://` address is the in-app
//! browser's own and is refused here.

use gpui::{App, Global};
use socode_core::plugins::socode_plugins::identity;
use socode_core::plugins::socode_plugins::version::Version;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Link {
    pub key: String,
    pub version: Option<String>,
    /// To its ratings.
    pub rate: bool,
}

/// Links that came before a window could show them.
#[derive(Default)]
pub(crate) struct Waiting(Vec<Link>);
impl Global for Waiting {}

const PREFIX: &str = "socode://plugins/";
const MAX_LENGTH: usize = 300;

/// The plugin `url` names. `None` for anything else.
pub(crate) fn parse(url: &str) -> Option<Link> {
    let url = url.trim();
    if url.len() > MAX_LENGTH || !url.is_ascii() {
        return None;
    }
    let head = url.get(..PREFIX.len())?;
    if !head.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    // What a browser or a campaign link may add.
    let path = url[PREFIX.len()..].split(['?', '#']).next()?;
    let (publisher, rest) = path.trim_end_matches('/').split_once('/')?;
    let (rest, rate) = match rest.strip_suffix("/rate") {
        Some(rest) => (rest, true),
        None => (rest, false),
    };
    let (id, version) = match rest.split_once('@') {
        Some((id, version)) => (id, Some(version)),
        None => (rest, None),
    };
    if publisher.contains('.') || id.contains(['/', '.']) {
        return None;
    }
    let key = format!("{publisher}.{id}").to_ascii_lowercase();
    identity::split_key(&key)?;
    if version.is_some_and(|v| Version::parse(v).is_err()) {
        return None;
    }
    Some(Link {
        key,
        version: version.map(str::to_owned),
        rate,
    })
}

/// Keeps `link` for the window's next frame.
pub(crate) fn queue(link: Link, cx: &mut App) {
    cx.default_global::<Waiting>().0.push(link);
    cx.refresh_windows();
}

/// The link to show: the last one, when several came.
pub(crate) fn take(cx: &mut App) -> Option<Link> {
    if cx.try_global::<Waiting>()?.0.is_empty() {
        return None;
    }
    std::mem::take(&mut cx.global_mut::<Waiting>().0).pop()
}

/// The page of `key` on the website.
pub(crate) fn web_url(key: &str) -> String {
    format!("https://socode.dev/plugins/{}", key.replacen('.', "/", 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plugin_links_are_taken() {
        let key = |url: &str| parse(url).map(|l| (l.key, l.version));
        let some =
            |key: &str, version: Option<&str>| Some((key.to_owned(), version.map(str::to_owned)));
        assert_eq!(
            key("socode://plugins/socode/excalidraw"),
            some("socode.excalidraw", None)
        );
        assert_eq!(
            key("SOCODE://plugins/Acme/linear-issues@1.2.0?from=web"),
            some("acme.linear-issues", Some("1.2.0"))
        );
        assert_eq!(
            key("socode://plugins/socode/excalidraw/"),
            some("socode.excalidraw", None)
        );
        let rate = |url: &str| parse(url).map(|l| (l.key, l.rate));
        assert_eq!(
            rate("socode://plugins/socode/excalidraw/rate"),
            Some(("socode.excalidraw".into(), true))
        );
        assert_eq!(
            rate("socode://plugins/socode/rate"),
            Some(("socode.rate".into(), false))
        );
        for url in [
            "socode://settings",
            "socode://plugins/",
            "socode://plugins/socode",
            "socode://plugins/socode/excalidraw/install",
            "socode://plugins/socode/excalidraw/rate/5",
            "socode://plugins/../settings",
            "socode://plugins/socode/..",
            "socode://plugins/a.b/c",
            "socode://plugins/socode/excalidraw@latest",
            "socode://plugins.example.com/socode/excalidraw",
            "https://socode.dev/plugins/socode/excalidraw",
            "socode://plugins/socode/<script>",
        ] {
            assert_eq!(key(url), None, "{url}");
        }
    }

    #[test]
    fn the_websites_address_has_the_same_parts() {
        assert_eq!(
            web_url("socode.excalidraw"),
            "https://socode.dev/plugins/socode/excalidraw"
        );
    }
}
