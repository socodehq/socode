//! Windows and Linux get the browser later; the
//! extension layer with it. Until then nothing is installed or runs.
#![allow(dead_code)]

use std::path::PathBuf;

pub(crate) type ProfileKey = Option<String>;

pub(crate) fn app_loads(_: &str) {}

pub(crate) fn profile_key(_: &super::socode_cef::Profile) -> Option<ProfileKey> {
    None
}

#[derive(Clone, Debug)]
pub(crate) struct Listing {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub enabled: bool,
    pub warnings: Vec<String>,
    pub unsupported: Vec<String>,
    pub held: Option<socode_core::browser::extensions::registry::Held>,
    pub icon: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Work {
    #[default]
    Idle,
    Busy(String),
    Done(String),
    Failed(String),
}

pub(crate) fn init(_: Option<PathBuf>, _: &mut gpui::App) {}
pub(crate) fn password_manager_enabled() -> bool {
    false
}
pub(crate) fn listings() -> Vec<Listing> {
    Vec::new()
}
pub(crate) fn work() -> Work {
    Work::Idle
}
pub(crate) fn install(_: &str) -> Result<(), String> {
    Err("Extensions are not available on this platform yet".into())
}
pub(crate) fn set_enabled(_: &str, _: bool) {}
pub(crate) fn set_pinned(_: &str, _: bool) {}
pub(crate) fn uninstall(_: &str) {}
pub(crate) fn approve_update(_: &str) {}
pub(crate) fn check_updates(_: bool) {}

pub(crate) mod toolbar {
    use super::super::socode_cef::Profile;

    pub(crate) struct MenuRow {
        pub id: String,
        pub name: String,
        pub icon: gpui::AnyElement,
        pub action: bool,
        pub pinned: bool,
    }

    pub(crate) fn buttons(_: &Profile, _: i64) -> Vec<gpui::AnyElement> {
        Vec::new()
    }
    pub(crate) fn pinned_buttons(
        _: &Profile,
        _: i64,
        _: Option<gpui::Hsla>,
    ) -> Vec<gpui::AnyElement> {
        Vec::new()
    }
    pub(crate) fn menu_rows(_: &Profile, _: i64) -> Vec<MenuRow> {
        Vec::new()
    }
    pub(crate) fn open_under(
        _: &Profile,
        _: &str,
        _: i64,
        _: Option<gpui::Bounds<gpui::Pixels>>,
        _: &gpui::Window,
    ) {
    }
}
