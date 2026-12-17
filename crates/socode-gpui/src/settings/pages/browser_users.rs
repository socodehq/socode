//! Settings → Browser → Users (docs/native/modes.md §Browser users): Browser
//! mode's users, as Chrome's profiles, in their order. Each row names a
//! user and its email (edited in place), picks its colour, moves it, shows
//! it in Browser mode and removes it; the row at the end makes one. Settings only asks:
//! the shell makes each change (`SettingsEvent::BrowserUser`), asks before
//! a removal, and hands the users back through the context.
use crate::{
    input::{self, Input},
    modes::{BrowseTint, BrowseUser},
    settings::{
        SettingsContext, SettingsEvent, SettingsView, model,
        widgets::{icon_action, secondary_button},
    },
    theme::*,
};
use gpui::{AnyElement, Context, Entity, Focusable, SharedString, Window, div, prelude::*, px};
use socode_browser::profiles::UserProfileId;
use std::{cell::RefCell, collections::HashMap};

#[cfg(test)]
#[path = "browser_users_tests.rs"]
mod tests;

/// The new user's name and email fields.
pub(in crate::settings) const NEW_NAME: &str = "browser-user-new-name";
pub(in crate::settings) const NEW_EMAIL: &str = "browser-user-new-email";

/// A change Settings asks of Browser mode's users. A user is named by its
/// profile, which never changes, so an answer that comes late (a removal
/// waits for the confirmation) still finds it wherever it moved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BrowserUserAction {
    Add {
        name: String,
        tint: BrowseTint,
        /// The account it signs in with, if one was typed.
        email: Option<String>,
    },
    Rename(UserProfileId, String),
    /// The user signs in with this email; an empty one forgets it.
    Email(UserProfileId, String),
    Tint(UserProfileId, BrowseTint),
    /// The user moves to this place in the order.
    Move(UserProfileId, usize),
    /// Browser mode comes on screen with this user.
    Show(UserProfileId),
    /// Deletes the user and its data, once the person confirms.
    Remove(UserProfileId),
}

/// The user being made.
#[derive(Clone, Debug, Default)]
pub(in crate::settings) struct UsersState {
    /// The new user's colour; `None`: the first colour no user has.
    pub(in crate::settings) tint: Option<BrowseTint>,
}

/// What names a user's controls: its storage key, or "default".
fn user_key(profile: UserProfileId) -> String {
    profile.storage_key().unwrap_or_else(|| "default".into())
}

/// A `&'static str` id for a user's control: the settings widgets key their
/// state by static ids. Each user's ids are made once.
fn user_id(what: &'static str, profile: UserProfileId) -> &'static str {
    thread_local! {
        static IDS: RefCell<HashMap<(&'static str, String), &'static str>> = RefCell::default();
    }
    let key = user_key(profile);
    IDS.with(|ids| {
        *(ids.borrow_mut().entry((what, key.clone())))
            .or_insert_with(|| Box::leak(format!("{what}-{key}").into_boxed_str()))
    })
}

/// A user's colour, as the swatch beside its name in a select.
fn swatch(tint: BrowseTint) -> AnyElement {
    div()
        .size(px(10.))
        .rounded_full()
        .border_1()
        .border_color(content(0.15))
        .bg(tint.swatch())
        .into_any_element()
}

fn tint_options() -> Vec<(String, SharedString, Option<AnyElement>)> {
    (BrowseTint::ALL.into_iter())
        .map(|tint| {
            (
                tint.id().to_owned(),
                SharedString::from(tint.label()),
                Some(swatch(tint)),
            )
        })
        .collect()
}

/// The colour a new user takes unless one is chosen: the first no user has.
pub(in crate::settings) fn free_tint(users: &[BrowseUser]) -> BrowseTint {
    (BrowseTint::ALL.into_iter())
        .find(|tint| users.iter().all(|user| user.tint != *tint))
        .unwrap_or_default()
}

/// What a user's row says under its name.
fn user_note(shown: bool, default: bool) -> Option<SharedString> {
    let note = match (shown, default) {
        (true, true) => "On screen in Browser mode. Project pages share its sign-ins, so it stays.",
        (true, false) => "On screen in Browser mode.",
        (false, true) => "Project pages share its sign-ins, so it stays.",
        (false, false) => return None,
    };
    Some(note.into())
}

/// A name field as Settings draws one.
fn field_frame(selector: String, width: f32, input: Entity<Input>) -> AnyElement {
    div()
        .debug_selector(move || selector.clone())
        .h(px(28.))
        .w(px(width))
        .rounded_md()
        .border_1()
        .border_color(content(0.12))
        .bg(content(0.03))
        .px_2()
        .flex()
        .items_center()
        .child(input)
        .into_any_element()
}

impl SettingsView {
    /// The Users group of the Browser page; none without users to show.
    pub(in crate::settings) fn browser_users_group(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let users = self.ctx.browser_users.clone();
        if users.is_empty() {
            return None;
        }
        let mut rows: Vec<AnyElement> = (users.iter())
            .map(|user| self.browser_user_row(user, users.len(), cx))
            .collect();
        rows.push(self.browser_user_draft_row(cx));
        Some(self.group(
            Some("browser-users"),
            false,
            "Users",
            Some(
                "Like Chrome's profiles: each user has its own tabs, sign-ins, passwords, history and extension data, kept on this Mac and never synced. Show opens Browser mode on a user."
                    .into(),
            ),
            None,
            rows,
        ))
    }

    /// Opens Settings → Browser at the users (the Command Bar's "Browser
    /// Users…"), or at the new user's row with its name field focused
    /// ("New Browser User…").
    pub(crate) fn open_browser_users(
        &mut self,
        new: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go(
            model::SearchResult {
                section: crate::settings::Section::Browser,
                setting: Some(if new {
                    "browser-users-new"
                } else {
                    "browser-users"
                }),
                label: "Users",
            },
            cx,
        );
        if new {
            let input = self.browser_user_new_field(cx);
            let focus = input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    fn browser_user_row(
        &mut self,
        user: &BrowseUser,
        count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (profile, ix) = (user.profile, user.index);
        let key = user_key(profile);
        // The default profile's user: Chromium's default data, which
        // project pages share.
        let default = user.storage_key.is_none();
        let shown = ix == self.ctx.browser_active_user;
        let input = self.browser_user_name_field(user, cx);
        let edited = {
            let text = input.read(cx).content.trim().to_owned();
            !text.is_empty() && text != user.name
        };
        let email = self.browser_user_email_field(user, cx);
        let email_edited =
            email.read(cx).content.trim() != user.email.as_deref().unwrap_or_default();
        let email =
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(field_frame(
                    format!("browser-user-email-{key}"),
                    220.,
                    email,
                ))
                .when(email_edited, |d| {
                    d.child(
                        icon_action(
                            SharedString::from(user_id("browser-user-save-email", profile)),
                            "Save email",
                            "check",
                            24.,
                            13.,
                            0.5,
                            false,
                        )
                        .debug_selector({
                            let key = key.clone();
                            move || format!("browser-user-save-email-{key}")
                        })
                        .tooltip(tip("Save email"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.save_browser_user_email(profile, cx)
                        })),
                    )
                });
        let name = div()
            .flex()
            .items_center()
            .gap_2()
            .child(field_frame(
                format!("browser-user-name-{key}"),
                220.,
                input.clone(),
            ))
            .when(edited, |d| {
                d.child(
                    icon_action(
                        SharedString::from(user_id("browser-user-save", profile)),
                        "Save name",
                        "check",
                        24.,
                        13.,
                        0.5,
                        false,
                    )
                    .debug_selector({
                        let key = key.clone();
                        move || format!("browser-user-save-{key}")
                    })
                    .tooltip(tip("Save name"))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.rename_browser_user(profile, cx)),
                    ),
                )
            });
        let name = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(name)
            .child(email)
            .into_any_element();
        let tint = self.select(
            user_id("browser-user-tint", profile),
            "Color",
            user.tint.id(),
            tint_options(),
            Some(116.),
            cx,
            move |_, value, cx| {
                if let Some(tint) = BrowseTint::from_id(&value) {
                    cx.emit(SettingsEvent::BrowserUser(BrowserUserAction::Tint(
                        profile, tint,
                    )));
                }
            },
        );
        let show = secondary_button(
            SharedString::from(user_id("browser-user-show", profile)),
            "Show in Browser mode",
            false,
            false,
        )
        .debug_selector({
            let key = key.clone();
            move || format!("browser-user-show-{key}")
        })
        .child("Show")
        .on_click(cx.listener(move |_, _, _, cx| {
            cx.emit(SettingsEvent::BrowserUser(BrowserUserAction::Show(profile)))
        }))
        .into_any_element();
        let mover = |what: &'static str, label: &'static str, path, to: Option<usize>| {
            let key = key.clone();
            icon_action(
                SharedString::from(user_id(what, profile)),
                label,
                path,
                24.,
                13.,
                0.5,
                to.is_none(),
            )
            .debug_selector(move || format!("{what}-{key}"))
            .tooltip(tip(label))
            .when_some(to, |d, to| {
                d.on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(SettingsEvent::BrowserUser(BrowserUserAction::Move(
                        profile, to,
                    )))
                }))
            })
            .into_any_element()
        };
        let up = mover("browser-user-up", "Move up", "arrow-up", ix.checked_sub(1));
        let down = mover(
            "browser-user-down",
            "Move down",
            "arrow-down",
            (ix + 1 < count).then_some(ix + 1),
        );
        let removable = !default && count > 1;
        let remove = icon_action(
            SharedString::from(user_id("browser-user-remove", profile)),
            "Remove user",
            "trash",
            24.,
            13.,
            0.5,
            !removable,
        )
        .debug_selector(move || format!("browser-user-remove-{key}"))
        .tooltip(tip(if removable {
            "Remove user"
        } else if default {
            "The first user stays: project pages share its sign-ins"
        } else {
            "The last user stays"
        }))
        .when(removable, |d| {
            d.on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(SettingsEvent::BrowserUser(BrowserUserAction::Remove(
                    profile,
                )))
            }))
        })
        .into_any_element();
        self.row(
            None,
            ix == 0,
            name,
            user_note(shown, default),
            vec![tint, show, up, down, remove],
        )
    }

    /// The name field of `user`, filled with its name once.
    fn browser_user_name_field(
        &mut self,
        user: &BrowseUser,
        cx: &mut Context<Self>,
    ) -> Entity<Input> {
        let id = user_id("browser-user-name", user.profile);
        if let Some(input) = self.fields.get(id) {
            return input.clone();
        }
        let input = cx.new(|cx| {
            let mut input = Input::field("User name", "Name", content(0.35), cx);
            input.set_font_size(12.);
            input
        });
        input.update(cx, |input, cx| input.set_text(user.name.clone(), cx));
        let profile = user.profile;
        self._subscriptions
            .push(cx.subscribe(&input, |_, _, _: &input::Changed, cx| cx.notify()));
        self._subscriptions.push(
            cx.subscribe(&input, move |this, _, _: &input::Submitted, cx| {
                this.rename_browser_user(profile, cx)
            }),
        );
        self.fields.insert(id, input.clone());
        input
    }

    /// The email field of `user`, filled with its email once.
    fn browser_user_email_field(
        &mut self,
        user: &BrowseUser,
        cx: &mut Context<Self>,
    ) -> Entity<Input> {
        let id = user_id("browser-user-email", user.profile);
        if let Some(input) = self.fields.get(id) {
            return input.clone();
        }
        let input = cx.new(|cx| {
            let mut input = Input::field("User email", "Email to sign in with", content(0.35), cx);
            input.set_font_size(12.);
            input
        });
        if let Some(email) = user.email.clone() {
            input.update(cx, |input, cx| input.set_text(email, cx));
        }
        let profile = user.profile;
        self._subscriptions
            .push(cx.subscribe(&input, |_, _, _: &input::Changed, cx| cx.notify()));
        self._subscriptions.push(
            cx.subscribe(&input, move |this, _, _: &input::Submitted, cx| {
                this.save_browser_user_email(profile, cx)
            }),
        );
        self.fields.insert(id, input.clone());
        input
    }

    /// The user takes the email its field holds; an emptied field forgets
    /// the email.
    pub(in crate::settings) fn save_browser_user_email(
        &mut self,
        profile: UserProfileId,
        cx: &mut Context<Self>,
    ) {
        let Some(user) = (self.ctx.browser_users.iter()).find(|u| u.profile == profile) else {
            return;
        };
        let Some(input) = self.fields.get(user_id("browser-user-email", profile)) else {
            return;
        };
        let email = input.read(cx).content.trim().to_owned();
        if email != user.email.as_deref().unwrap_or_default() {
            cx.emit(SettingsEvent::BrowserUser(BrowserUserAction::Email(
                profile, email,
            )));
        }
        cx.notify();
    }

    /// The user takes the name its field holds; an empty field gets the
    /// name back.
    pub(in crate::settings) fn rename_browser_user(
        &mut self,
        profile: UserProfileId,
        cx: &mut Context<Self>,
    ) {
        let Some(user) = (self.ctx.browser_users.iter()).find(|u| u.profile == profile) else {
            return;
        };
        let Some(input) = self
            .fields
            .get(user_id("browser-user-name", profile))
            .cloned()
        else {
            return;
        };
        let name = input.read(cx).content.trim().to_owned();
        if name.is_empty() {
            let saved = user.name.clone();
            input.update(cx, |input, cx| input.set_text(saved, cx));
        } else if name != user.name {
            cx.emit(SettingsEvent::BrowserUser(BrowserUserAction::Rename(
                profile, name,
            )));
        }
        cx.notify();
    }

    /// The users changed: a name or email field nobody is editing takes
    /// its user's new name or email.
    pub(in crate::settings) fn follow_browser_users(
        &mut self,
        next: &SettingsContext,
        cx: &mut Context<Self>,
    ) {
        for user in &next.browser_users {
            let Some(was) = (self.ctx.browser_users.iter()).find(|u| u.profile == user.profile)
            else {
                continue;
            };
            if let Some(input) = self.fields.get(user_id("browser-user-name", user.profile)) {
                let text = input.read(cx).content.trim().to_owned();
                if was.name != user.name && (text == was.name || text == user.name) {
                    let name = user.name.clone();
                    input.update(cx, |input, cx| input.set_text(name, cx));
                }
            }
            if let Some(input) = self.fields.get(user_id("browser-user-email", user.profile)) {
                let text = input.read(cx).content.trim().to_owned();
                let (old, new) = (
                    was.email.as_deref().unwrap_or_default(),
                    user.email.as_deref().unwrap_or_default(),
                );
                if old != new && (text == old || text == new) {
                    let email = new.to_owned();
                    input.update(cx, |input, cx| input.set_text(email, cx));
                }
            }
        }
    }

    fn browser_user_new_field(&mut self, cx: &mut Context<Self>) -> Entity<Input> {
        if let Some(input) = self.fields.get(NEW_NAME) {
            return input.clone();
        }
        let input = cx.new(|cx| {
            let mut input = Input::field("New user's name", "Work", content(0.35), cx);
            input.set_font_size(12.);
            input
        });
        self._subscriptions
            .push(cx.subscribe(&input, |_, _, _: &input::Changed, cx| cx.notify()));
        self._subscriptions
            .push(cx.subscribe(&input, |this, _, _: &input::Submitted, cx| {
                this.add_browser_user(cx)
            }));
        self.fields.insert(NEW_NAME, input.clone());
        input
    }

    fn browser_user_new_email_field(&mut self, cx: &mut Context<Self>) -> Entity<Input> {
        if let Some(input) = self.fields.get(NEW_EMAIL) {
            return input.clone();
        }
        let input = cx.new(|cx| {
            let mut input = Input::field(
                "New user's email",
                "Email to sign in with (optional)",
                content(0.35),
                cx,
            );
            input.set_font_size(12.);
            input
        });
        self._subscriptions
            .push(cx.subscribe(&input, |this, _, _: &input::Submitted, cx| {
                this.add_browser_user(cx)
            }));
        self.fields.insert(NEW_EMAIL, input.clone());
        input
    }

    /// The new user's colour: the one chosen, else the first no user has.
    fn browser_user_draft_tint(&self) -> BrowseTint {
        (self.browser_users.tint).unwrap_or_else(|| free_tint(&self.ctx.browser_users))
    }

    /// Asks for a user with the draft's name, colour and email (if one is
    /// typed), at the end of the order.
    pub(in crate::settings) fn add_browser_user(&mut self, cx: &mut Context<Self>) {
        let input = self.browser_user_new_field(cx);
        let name = input.read(cx).content.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let email_input = self.browser_user_new_email_field(cx);
        let email = email_input.read(cx).content.trim().to_owned();
        let tint = self.browser_user_draft_tint();
        cx.emit(SettingsEvent::BrowserUser(BrowserUserAction::Add {
            name,
            tint,
            email: (!email.is_empty()).then_some(email),
        }));
        self.browser_users.tint = None;
        input.update(cx, |input, cx| input.set_text(String::new(), cx));
        email_input.update(cx, |input, cx| input.set_text(String::new(), cx));
        cx.notify();
    }

    fn browser_user_draft_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let input = self.browser_user_new_field(cx);
        let email = self.browser_user_new_email_field(cx);
        let empty = input.read(cx).content.trim().is_empty();
        let draft = self.browser_user_draft_tint();
        let tint = self.select(
            "browser-user-new-tint",
            "New user's color",
            draft.id(),
            tint_options(),
            Some(116.),
            cx,
            |this, value, cx| {
                this.browser_users.tint = BrowseTint::from_id(&value);
                cx.notify();
            },
        );
        let add = secondary_button("browser-user-add", "Add User", false, empty)
            .debug_selector(|| "browser-user-add".into())
            .child(icon("plus", 12.))
            .child("Add User")
            .when(!empty, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.add_browser_user(cx)))
            })
            .into_any_element();
        self.row(
            Some("browser-users-new"),
            false,
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(field_frame("browser-user-new-field".into(), 220., input))
                .child(field_frame("browser-user-new-email".into(), 220., email)),
            Some(
                "A new user starts with no tabs, sign-ins or passwords. Import from another browser below can bring them in."
                    .into(),
            ),
            vec![tint, add],
        )
    }
}
