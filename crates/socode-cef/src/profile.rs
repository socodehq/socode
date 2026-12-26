//! Browser profiles.
//!
//! Every page shares the default profile, CEF's global request context at
//! `cache_root/Profiles/default`, unless its project asks for an isolated
//! one: then the page gets a request context of its own at
//! `cache_root/Profiles/<id>`, with its own cookies, storage and cache.
//! Contexts are created once and reused; Chromium must never see two
//! contexts on the same folder.
//!
//! A plugin's pages have an isolated profile too, and theirs is sealed: it
//! reaches the plugin's own files and no network, whichever page, worker or
//! part of Chromium asks (docs/native/plugins/security.md §9).
//!
//! An agent may also open a page in a throwaway profile: a request
//! context with no folder, kept in memory until [`forget_profile`].

use std::{cell::RefCell, collections::HashMap, path::PathBuf};

use cef::*;

/// Which profile a page browses with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Profile {
    #[default]
    Default,
    /// A profile of its own, named by [`profile_id`].
    Isolated(String),
    /// A throwaway profile in memory, by a name unique for the app's run.
    /// Nothing of it reaches the disk.
    Ephemeral(String),
}

impl Profile {
    /// The isolated profile of the project at `path`.
    pub fn for_project(path: &str) -> Self {
        Profile::Isolated(profile_id(path))
    }

    /// The sealed profile of the pages of the plugin `key`
    /// (`publisher.name`).
    pub fn for_plugin(key: &str) -> Self {
        Profile::Isolated(format!("{PLUGIN_PREFIX}{key}"))
    }

    /// The plugin whose sealed profile this is. A plugin's key always has a
    /// dot and [`profile_id`] never does, so a project in a folder named
    /// `plugin-x` is not taken for one.
    fn plugin(&self) -> Option<&str> {
        let Profile::Isolated(id) = self else {
            return None;
        };
        id.strip_prefix(PLUGIN_PREFIX).filter(|k| k.contains('.'))
    }
}

const PLUGIN_PREFIX: &str = "plugin-";

/// A profile that must not be replaced by the global context could not be
/// made.
#[derive(Debug)]
pub(crate) struct NotSealed;

/// A stable folder name for a project's profile: the folder's name, for
/// people looking in the cache, and a hash of the whole path, so that two
/// projects of the same name never share one.
pub fn profile_id(path: &str) -> String {
    let path = path.trim_end_matches(['/', '\\']);
    let name: String = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(32)
        .collect();
    let name = name.trim_matches('-');
    // FNV-1a: std's hasher may change between Rust releases, and the id
    // names a folder that must outlive them.
    let hash = path.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    if name.is_empty() {
        format!("project-{hash:016x}")
    } else {
        format!("{name}-{hash:016x}")
    }
}

thread_local! {
    /// `cache_root/Profiles`, set when CEF starts.
    static PROFILES: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static CONTEXTS: RefCell<HashMap<String, cef::RequestContext>> = RefCell::new(HashMap::new());
}

pub(crate) fn set_root(profiles: PathBuf) {
    PROFILES.with(|p| *p.borrow_mut() = Some(profiles));
}

/// Before CEF shuts down: lets go of the request contexts.
pub(crate) fn forget_all() {
    CONTEXTS.with(|c| c.borrow_mut().clear());
}

// Filters the requests no page's own handler sees: a shared or service
// worker's, and those of a page made without its seal.
wrap_request_context_handler! {
    struct SealedContext {
        origin: String,
    }

    impl RequestContextHandler {
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: ::std::os::raw::c_int,
            _is_download: ::std::os::raw::c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
        ) -> Option<ResourceRequestHandler> {
            Some(crate::dialogs::sealed_requests(self.origin.clone()))
        }
    }
}

/// Closes the ways out that are not requests, so no handler is asked: WebRTC,
/// WebTransport, preconnects and DNS lookups. Everything goes to a proxy that
/// does not exist (SOCKS 5, which also leaves names to the proxy), WebRTC may
/// use nothing else, and Chromium predicts nothing.
fn cut_network(context: &RequestContext) -> Result<(), String> {
    let set = |name: &str, fill: &dyn Fn(&mut Value) -> i32| {
        let mut value = value_create().ok_or("no value")?;
        if fill(&mut value) == 0 {
            return Err(format!("{name}: no value"));
        }
        // With storage: CEF fails the call when it has nowhere to write a
        // reason.
        let mut error = CefString::from("unknown error");
        let done = context.set_preference(Some(&name.into()), Some(&mut value), Some(&mut error));
        if done == 0 {
            return Err(format!("{name}: {error}"));
        }
        Ok(())
    };
    set("proxy", &|value| {
        let Some(mut proxy) = dictionary_value_create() else {
            return 0;
        };
        for (key, text) in [
            ("mode", "fixed_servers"),
            ("server", "socks5://127.0.0.1:1"),
            // Without this, addresses on this computer skip the proxy.
            ("bypass_list", "<-loopback>"),
        ] {
            if proxy.set_string(Some(&key.into()), Some(&text.into())) == 0 {
                return 0;
            }
        }
        value.set_dictionary(Some(&mut proxy))
    })?;
    set("webrtc.ip_handling_policy", &|value| {
        value.set_string(Some(&"disable_non_proxied_udp".into()))
    })?;
    // NetworkPredictionOptions::kDisabled
    set("net.network_prediction_options", &|value| value.set_int(2))
}

/// [`request_context`] for something that sends requests: a plugin's profile
/// that could not be made is an error, never the global context.
pub(crate) fn context_or_refuse(
    profile: &Profile,
) -> Result<Option<cef::RequestContext>, NotSealed> {
    let context = request_context(profile);
    if context.is_none() && profile.plugin().is_some() {
        return Err(NotSealed);
    }
    Ok(context)
}

/// The request context a page of `profile` is created with. `None` is the
/// global context, which is the default profile.
pub(crate) fn request_context(profile: &Profile) -> Option<cef::RequestContext> {
    let key = context_key(profile)?;
    if let Some(context) = CONTEXTS.with(|c| c.borrow().get(&key).cloned()) {
        return Some(context);
    }
    let id = match profile {
        Profile::Isolated(id) => id,
        _ => {
            // An empty cache path keeps everything in memory.
            let settings = cef::RequestContextSettings::default();
            let context = cef::request_context_create_context(Some(&settings), None)?;
            crate::extensions::register_on(&context, profile);
            CONTEXTS.with(|c| c.borrow_mut().insert(key, context.clone()));
            return Some(context);
        }
    };
    let dir = PROFILES.with(|p| p.borrow().clone())?.join(id);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::warn!(
            "browser: could not create the profile {}: {e}",
            dir.display()
        );
        return None;
    }
    let settings = cef::RequestContextSettings {
        cache_path: dir.to_string_lossy().as_ref().into(),
        persist_session_cookies: 1,
        ..Default::default()
    };
    let mut handler = profile
        .plugin()
        .map(|key| SealedContext::new(format!("{}://{key}/", crate::extensions::PLUGIN_SCHEME)));
    let context = cef::request_context_create_context(Some(&settings), handler.as_mut())?;
    if handler.is_some()
        && let Err(e) = cut_network(&context)
    {
        log::error!("browser: could not seal the profile {id}: {e}");
        return None;
    }
    crate::extensions::register_on(&context, profile);
    CONTEXTS.with(|c| c.borrow_mut().insert(key, context.clone()));
    Some(context)
}

/// Where `CONTEXTS` keeps a profile's context; a throwaway name never meets
/// a folder's. `None` for the default profile, which is CEF's global one.
fn context_key(profile: &Profile) -> Option<String> {
    match profile {
        Profile::Default => None,
        Profile::Isolated(id) => Some(id.clone()),
        Profile::Ephemeral(id) => Some(format!("ephemeral:{id}")),
    }
}

/// Lets go of a throwaway profile once its page closed; its context ends
/// with the last page holding it. Other profiles stay.
pub fn forget_profile(profile: &Profile) {
    if let (Profile::Ephemeral(_), Some(key)) = (profile, context_key(profile)) {
        CONTEXTS.with(|c| c.borrow_mut().remove(&key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_projects_profile_id_is_stable_readable_and_unique() {
        let id = profile_id("/Users/me/Dev/Mono Code");
        assert_eq!(id, profile_id("/Users/me/Dev/Mono Code/"));
        assert!(id.starts_with("mono-code-"), "{id}");
        assert_eq!(id.len(), "mono-code-".len() + 16);
        assert_ne!(id, profile_id("/Users/other/Mono Code"));
        // Pinned: the id names a folder on disk.
        assert_eq!(profile_id("/p"), "p-07d65607b49cbc4a");
        assert!(profile_id("/").starts_with("project-"));
        assert!(
            profile_id("/x/../é")
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        );
    }

    #[test]
    fn only_plugin_profiles_are_sealed() {
        let plugin = Profile::for_plugin("socode.spreadsheet");
        // Pinned: the id names a folder on disk.
        assert_eq!(
            plugin,
            Profile::Isolated("plugin-socode.spreadsheet".into())
        );
        assert_eq!(plugin.plugin(), Some("socode.spreadsheet"));
        assert_eq!(Profile::for_project("/Dev/plugin-a.b").plugin(), None);
        assert_eq!(Profile::Isolated("user-profile-2".into()).plugin(), None);
        assert_eq!(Profile::Default.plugin(), None);
    }

    #[test]
    fn a_throwaway_profile_never_shares_a_folders_context() {
        let id = profile_id("/p");
        assert_eq!(
            context_key(&Profile::Isolated(id.clone())),
            Some(id.clone())
        );
        assert_ne!(
            context_key(&Profile::Ephemeral(id.clone())),
            Some(id.clone())
        );
        assert_eq!(context_key(&Profile::Default), None);
    }
}
