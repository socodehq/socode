//! Browser users on the rail (docs/native/modes.md §Switching, "Browser
//! users"): the users' panel that pulling the tabs down opens, the New
//! Browser User form, the user card at the sidebar's foot (the user on
//! screen, its email and a menu of users) and the form that edits the
//! email. The users themselves are `BrowseState`'s; the changes go through
//! the shell's `browse_*_user`.
use super::*;
use crate::modes::BrowseTint;
use gpui::{FocusHandle, ScrollDelta, ScrollWheelEvent, TouchPhase};
use socode_browser::profiles::UserProfileId;
use std::time::{Duration, Instant};

/// The form's width and its colour swatches.
const FORM_WIDTH: f32 = 328.;
/// The form's picture of the user: its initial on its colour.
const PREVIEW: f32 = 40.;
const SWATCH: f32 = 22.;
/// The user card's height and its avatar.
const CARD_HEIGHT: f32 = 40.;
const AVATAR: f32 = 24.;

/// The New Browser User form, while it is open: a name and a colour. Or,
/// for a user there is, its email alone (`edit`).
pub(super) struct UserForm {
    pub(super) input: Entity<input::Input>,
    /// The email account the user signs in with; optional.
    pub(super) email: Entity<input::Input>,
    tint: BrowseTint,
    /// Create was pressed without a name.
    unnamed: bool,
    /// The user whose email the form edits; `None`: a new user.
    edit: Option<UserProfileId>,
    /// What the form opens over: Browser's button on the mode bar, or the
    /// sidebar's user card.
    anchor: AnchorSlot,
    /// Opened from the users' panel: the middle of the page on screen,
    /// which the form is centred on instead, in the screen's points (not
    /// a window's pixels: the child window Browser mode draws it in has no
    /// interface scale, the main window has).
    center: Option<Point<Pixels>>,
    _events: Vec<Subscription>,
}

/// The letter a user's avatar shows: its name's first, in capitals.
pub(super) fn user_initial(name: &str) -> String {
    (name.trim().chars().next()).map_or_else(|| "?".into(), |c| c.to_uppercase().collect())
}

/// The mail an email's sign-in opens ([`crate::modes::sign_in_url`]):
/// Outlook's domains at Outlook, every other address at Google's.
pub(super) fn mail_name(email: &str) -> &'static str {
    if crate::modes::sign_in_url(email).starts_with("https://outlook.") {
        "Outlook"
    } else {
        "Gmail"
    }
}

impl Shell {
    // ---- The New Browser User form ----

    /// Opens the New Browser User form over Browser's button: a name, a
    /// colour (one no user has yet, when there is one), Create.
    pub(super) fn open_browse_user_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.browse_live.user_anchor.clone();
        self.open_user_form(None, anchor, window, cx);
    }

    /// Opens the New Browser User form in the middle of the page on screen
    /// (of the window without one): the users' panel's "New User".
    pub(super) fn open_browse_user_form_centered(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = (self.workspace.browse.active)
            .and_then(|pane| self.browse_live.pane_frames.borrow().get(&pane).copied());
        let center = page.map_or_else(
            || {
                let size = window.viewport_size();
                gpui::point(size.width / 2., size.height / 2.)
            },
            |page| page.center(),
        );
        let center = center * window.content_zoom();
        self.open_browse_user_form(window, cx);
        if let Some(form) = &mut self.browse_live.user_form {
            form.center = Some(center);
        }
    }

    /// Opens the form for the email of the user at `index`, over the
    /// sidebar's user card: the address it has, Save (an empty one
    /// forgets it).
    pub(super) fn open_browse_user_email_form(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(user) = self.workspace.browse.user(index) else {
            return;
        };
        let anchor = self.browse_live.user_card_anchor.clone();
        self.open_user_form(Some(user.profile), anchor, window, cx);
        if let Some(form) = &self.browse_live.user_form {
            let email = user.email.unwrap_or_default();
            form.email.update(cx, |input, cx| input.set_text(email, cx));
        }
    }

    fn open_user_form(
        &mut self,
        edit: Option<UserProfileId>,
        anchor: AnchorSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_menu(cx);
        let input = cx.new(|cx| {
            let mut input = input::Input::field("Name", "Name", content(0.35), cx);
            input.set_font_size(14.);
            input
        });
        let email = cx.new(|cx| {
            let placeholder = if edit.is_some() {
                "Email to sign in with"
            } else {
                "Email to sign in with (optional)"
            };
            let mut input = input::Input::field("Email", placeholder, content(0.35), cx);
            input.set_font_size(14.);
            input
        });
        let used: Vec<BrowseTint> = (self.workspace.browse.users().into_iter())
            .map(|user| user.tint)
            .collect();
        let tint = (BrowseTint::ALL.into_iter())
            .find(|tint| !used.contains(tint))
            .unwrap_or_default();
        let events = vec![
            cx.subscribe(&input, |this, _, _: &input::Submitted, cx| {
                // Drawn in Browser mode's child window, it acts in the main
                // one, where the pages and their focus are.
                this.in_main_window(cx, |this, window, cx| this.create_browse_user(window, cx));
            }),
            cx.subscribe(&email, |this, _, _: &input::Submitted, cx| {
                this.in_main_window(cx, |this, window, cx| this.create_browse_user(window, cx));
            }),
            // The picture follows the name as it is typed.
            cx.subscribe(&input, |this, _, _: &input::Changed, cx| {
                if let Some(form) = &mut this.browse_live.user_form {
                    form.unnamed = false;
                }
                cx.notify();
            }),
        ];
        let focus = match edit {
            Some(_) => email.read(cx).focus_handle(cx),
            None => input.read(cx).focus_handle(cx),
        };
        self.browse_live.user_form = Some(UserForm {
            input,
            email,
            tint,
            unnamed: false,
            edit,
            anchor,
            center: None,
            _events: events,
        });
        window.focus(&focus, cx);
        // An open child window (a menu picked it) takes it there too.
        self.focus_in_browse_overlay(focus, cx);
        self.invalidate_chrome(cx);
        cx.notify();
    }

    /// Tab in the form: from the name to the email and back (the email
    /// form has the one field).
    fn browse_user_form_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.browse_live.user_form else {
            return;
        };
        if form.edit.is_some() {
            return;
        }
        let name = form.input.read(cx).focus_handle(cx);
        let email = form.email.read(cx).focus_handle(cx);
        let next = if email.is_focused(window) {
            name
        } else {
            email
        };
        window.focus(&next, cx);
    }

    pub(super) fn browse_user_form_open(&self) -> bool {
        self.browse_live.user_form.is_some()
    }

    /// The form's first field, for the child window's keyboard.
    pub(super) fn browse_user_form_focus(&self, cx: &App) -> Option<FocusHandle> {
        let form = self.browse_live.user_form.as_ref()?;
        let field = if form.edit.is_some() {
            &form.email
        } else {
            &form.input
        };
        Some(field.read(cx).focus_handle(cx))
    }

    /// Closes the form without a new user; the keyboard goes back to the
    /// page, or to the workspace.
    pub(super) fn close_browse_user_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browse_live.user_form.take().is_none() {
            return;
        }
        if self.browser_mode() {
            self.focus_browse_page(window, cx);
        } else {
            self.focus_workspace(window, cx);
        }
        self.invalidate_chrome(cx);
        cx.notify();
    }

    /// Closes the form where no window is at hand (a press beside it in
    /// the child window, which gives the page the keyboard as it closes).
    pub(super) fn drop_browse_user_form(&mut self, cx: &mut Context<Self>) {
        if self.browse_live.user_form.take().is_some() {
            self.invalidate_chrome(cx);
            cx.notify();
        }
    }

    pub(super) fn set_browse_user_form_tint(&mut self, tint: BrowseTint, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.browse_live.user_form {
            form.tint = tint;
            cx.notify();
        }
    }

    /// Create: the user is made with the name and colour given, and comes
    /// on screen in Browser mode; with an email, on its mail's sign-in
    /// page with the address filled in, else on a new tab (the one ⌘T
    /// opens). Without a name the form stays and says so.
    pub(super) fn create_browse_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.browse_live.user_form else {
            return;
        };
        if let Some(profile) = form.edit {
            return self.save_browse_user_email(profile, window, cx);
        }
        let name = form.input.read(cx).content.trim().to_string();
        let email = form.email.read(cx).content.trim().to_string();
        let tint = form.tint;
        match self.browse_add_user(&name, tint, cx) {
            Ok(user) => {
                self.browse_live.user_form = None;
                // Its page, or the bar for its first tab, takes the keyboard.
                self.show_browse_user(user, window, cx);
                if !email.is_empty() && self.browse_set_user_email(user, &email, cx).is_ok() {
                    self.browse_open_sign_in(user, window, cx);
                } else {
                    self.browse_open_user_tab(user, String::new(), window, cx);
                }
                self.invalidate_chrome(cx);
                cx.notify();
            }
            Err(_) => {
                if let Some(form) = &mut self.browse_live.user_form {
                    form.unnamed = true;
                }
                cx.notify();
            }
        }
    }

    /// Save, in the email form: the user takes the address typed (an empty
    /// one forgets it) and the form closes. A user gone meanwhile only
    /// closes it.
    fn save_browse_user_email(
        &mut self,
        profile: UserProfileId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &self.browse_live.user_form else {
            return;
        };
        let email = form.email.read(cx).content.trim().to_string();
        let index = (self.workspace.browse.users().into_iter())
            .find(|user| user.profile == profile)
            .map(|user| user.index);
        if let Some(index) = index
            && let Err(error) = self.browse_set_user_email(index, &email, cx)
        {
            log::warn!("Could not change a browser user's email: {error:?}");
        }
        self.close_browse_user_form(window, cx);
    }

    /// The form, over Browser's button. In Browser mode it draws in the
    /// child window (§Overlays); elsewhere in the main one, where the
    /// popover covers any page under it.
    pub(super) fn browse_user_form_layer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let form = self.browse_live.user_form.as_ref()?;
        // The email form names its user; a user gone meanwhile, none.
        let editing = form.edit.map(|profile| {
            (self.workspace.browse.users().into_iter())
                .find(|user| user.profile == profile)
                .map(|user| user.name)
                .unwrap_or_default()
        });
        let (title, note, confirm) = match &editing {
            Some(name) => (
                SharedString::from(format!("Email for {name}")),
                "The account this user signs in with. Leave it empty to forget it.",
                "Save",
            ),
            None => (
                SharedString::from("New Browser User"),
                "Its own tabs, sign-ins, history and passwords.",
                "Create",
            ),
        };
        let swatches = BrowseTint::ALL.into_iter().enumerate().map(|(ix, tint)| {
            let chosen = tint == form.tint;
            div()
                .id(("browse-user-tint", ix))
                .debug_selector(move || format!("browse-user-tint-{}", tint.id()))
                .role(Role::Button)
                .aria_label(tint.label())
                .aria_selected(chosen)
                .cursor_pointer()
                .size(px(SWATCH))
                .rounded_full()
                .border_2()
                .border_color(if chosen { content(0.85) } else { content(0.) })
                .hover(|s| s.border_color(content(0.4)))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(crate::theme::tip(tint.label()))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.set_browse_user_form_tint(tint, cx)),
                )
                .child(div().size(px(14.)).rounded_full().bg(tint.swatch()))
        });
        let mut outline = crate::theme::accent_color();
        outline.a = 0.45;
        // A labelled field: its name over it, a hint beside the name.
        let field = |selector: &'static str,
                     label: &'static str,
                     hint: Option<&'static str>,
                     input: AnyElement,
                     invalid: bool| {
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(5.))
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.7))
                                .child(label),
                        )
                        .children(hint.map(|hint| div().text_color(content(0.4)).child(hint))),
                )
                .child(
                    div()
                        .debug_selector(move || selector.into())
                        .h(px(32.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .rounded(px(8.))
                        .bg(content(0.06))
                        .border_1()
                        .border_color(if invalid {
                            crate::modal::danger(0.8)
                        } else {
                            outline
                        })
                        .text_size(px(13.))
                        .text_color(content(1.))
                        .child(input),
                )
        };
        // The user as it will look: its initial on its colour.
        let typed = form.input.read(cx).content.trim().to_string();
        let preview_name = editing.clone().unwrap_or(typed);
        let preview = div()
            .debug_selector(|| "browse-user-form-avatar".into())
            .size(px(PREVIEW))
            .flex_shrink_0()
            .rounded_full()
            .bg(match form.edit {
                Some(profile) => (self.workspace.browse.users().into_iter())
                    .find(|user| user.profile == profile)
                    .map_or(form.tint, |user| user.tint),
                None => form.tint,
            }
            .swatch())
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(gpui::white())
            .child(
                div()
                    .size(px(PREVIEW))
                    .line_height(px(PREVIEW))
                    .text_center()
                    .child(if preview_name.is_empty() {
                        "?".to_string()
                    } else {
                        user_initial(&preview_name)
                    }),
            );
        let card = div()
            .id("browse-user-form")
            .debug_selector(|| "browse-user-form".into())
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_action(cx.listener(|this, _: &DismissMenu, _, cx| {
                cx.stop_propagation();
                this.in_main_window(cx, |this, window, cx| {
                    this.close_browse_user_form(window, cx)
                });
            }))
            // The child window has no Workspace keys: Esc and Tab are read
            // here.
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => {
                        cx.stop_propagation();
                        this.in_main_window(cx, |this, window, cx| {
                            this.close_browse_user_form(window, cx)
                        });
                    }
                    "tab" => {
                        cx.stop_propagation();
                        this.browse_user_form_tab(window, cx);
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(preview)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(content(1.))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(content(0.55))
                                    .child(note),
                            ),
                    ),
            )
            .when(editing.is_none(), |d| {
                d.child(field(
                    "browse-user-name",
                    "Name",
                    None,
                    form.input.clone().into_any_element(),
                    form.unnamed,
                ))
            })
            .when(form.unnamed, |d| {
                d.child(
                    div()
                        .mt(px(-8.))
                        .text_size(px(11.))
                        .text_color(crate::modal::danger(1.))
                        .child("A user needs a name."),
                )
            })
            .child(field(
                "browse-user-email",
                "Email",
                editing.is_none().then_some("optional, to sign in with"),
                form.email.clone().into_any_element(),
                false,
            ))
            .when(editing.is_none(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.7))
                                .child("Color"),
                        )
                        .child(div().flex().justify_between().children(swatches)),
                )
            })
            .child(
                div()
                    .pt(px(12.))
                    .border_t_1()
                    .border_color(content(0.08))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        crate::modal::ghost_button("browse-user-cancel", "Cancel")
                            .cursor_pointer()
                            .h(px(28.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.in_main_window(cx, |this, window, cx| {
                                    this.close_browse_user_form(window, cx)
                                });
                            })),
                    )
                    .child(
                        crate::modal::primary_button("browse-user-create", confirm)
                            .cursor_pointer()
                            .h(px(28.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.in_main_window(cx, |this, window, cx| {
                                    this.create_browse_user(window, cx)
                                });
                            })),
                    ),
            );
        let weak = cx.weak_entity();
        Some(
            popover(
                "browse-user-form-popover",
                match form.center {
                    Some(center) => Anchor::CenterOn(center / window.content_zoom()),
                    None => Anchor::Slot(form.anchor.clone()),
                },
            )
            .side(Side::Top)
            .align(Align::Start)
            .gap(6.)
            .width(FORM_WIDTH)
            .priority(50)
            .holds_text()
            .on_dismiss(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.in_main_window(cx, |this, window, cx| {
                        this.close_browse_user_form(window, cx)
                    });
                });
            })
            .child(card)
            .into_any_element(),
        )
    }

    // ---- The user card ----

    /// The card at the foot of Browser mode's sidebar, as Chrome's profile
    /// button: the user's initial on its colour, its name and its email
    /// ("Add email" without one). A click opens the users' menu over it.
    /// In a sidebar the rail slides in, the card is that user's.
    pub(super) fn browse_user_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let browse = &self.workspace.browse;
        let user = browse.user(browse.active_user())?;
        let open = self.menu_open(&MenuTarget::BrowseUser);
        let label = match &user.email {
            Some(email) => format!("Browser user {}, {email}", user.name),
            None => format!("Browser user {}", user.name),
        };
        let avatar = div()
            .debug_selector(|| "browse-user-avatar".into())
            .size(px(AVATAR))
            .flex_shrink_0()
            .rounded_full()
            .bg(user.tint.swatch())
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(gpui::white())
            // The letter's line is the circle: a line height of its own
            // (the sidebar's is taller) put it low and to one side.
            .child(
                div()
                    .size(px(AVATAR))
                    .line_height(px(AVATAR))
                    .text_center()
                    .child(user_initial(&user.name)),
            );
        let detail = match &user.email {
            Some(email) => div()
                .debug_selector(|| "browse-user-card-email".into())
                .text_color(content(0.5))
                .child(email.clone()),
            None => div()
                .debug_selector(|| "browse-user-card-add-email".into())
                .text_color(content(0.32))
                .child("Add email"),
        };
        Some(
            div()
                .id("browse-user-card")
                .debug_selector(|| "browse-user-card".into())
                .role(Role::Button)
                .aria_label(label)
                .aria_expanded(open)
                .relative()
                .cursor_pointer()
                .flex_shrink_0()
                .mt(px(4.))
                .mb(px(4.))
                .h(px(CARD_HEIGHT))
                .px(px(6.))
                .rounded(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .when(open, |d| d.bg(content(0.08)))
                .hover(|s| s.bg(content(0.06)))
                .child(self.browse_live.user_card_anchor.probe())
                .child(avatar)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .debug_selector(|| "browse-user-card-name".into())
                                .truncate()
                                .text_size(px(12.5))
                                .line_height(px(16.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.85))
                                .child(user.name.clone()),
                        )
                        .child(detail.truncate().text_size(px(11.)).line_height(px(14.))),
                )
                .child(icon("chevrons-up-down", 12.).text_color(content(0.35)))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_browse_user_menu(window, cx);
                }))
                .into_any_element(),
        )
    }

    /// Opens the users' menu over the card, or closes it.
    pub(super) fn toggle_browse_user_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open(&MenuTarget::BrowseUser) {
            return self.close_menu(cx);
        }
        let anchor = Anchor::Slot(self.browse_live.user_card_anchor.clone());
        self.open_menu(MenuTarget::BrowseUser, anchor, window, cx);
    }

    /// The card's menu: the users, the one on screen checked; its email's
    /// sign-in, the email itself and its saved passwords; a new user and
    /// Settings' users.
    pub(super) fn browse_user_menu(&self) -> (SharedString, Vec<MenuItem>, f32, MenuStyle) {
        let browse = &self.workspace.browse;
        let active = browse.active_user();
        let users = browse.users();
        let mut items: Vec<MenuItem> = (users.iter())
            .map(|user| {
                MenuAction::new(format!("user:{}", user.index), user.name.clone())
                    .icon("dot")
                    .icon_color(user.tint.swatch())
                    .checked(user.index == active)
                    .into()
            })
            .collect();
        items.push(MenuItem::Separator);
        let email = (users.get(active)).and_then(|user| user.email.clone());
        if let Some(email) = &email {
            items.push(
                MenuAction::new("sign-in", format!("Sign in to {}", mail_name(email))).into(),
            );
        }
        items.push(
            MenuAction::new(
                "email",
                if email.is_some() {
                    "Edit Email…"
                } else {
                    "Add Email…"
                },
            )
            .into(),
        );
        items.push(MenuAction::new("passwords", "Passwords…").into());
        items.push(MenuItem::Separator);
        items.push(MenuAction::new("new-user", "New Browser User…").into());
        items.push(MenuAction::new("manage", "Manage Users…").into());
        // As wide as the card, within reason.
        let width = (self.browse_rail_width() - 12.).clamp(220., 300.);
        ("Browser users".into(), items, width, MenuStyle::Native)
    }

    pub(super) fn run_browse_user_menu(
        &mut self,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.workspace.browse.active_user();
        match action {
            "sign-in" => self.browse_open_sign_in(active, window, cx),
            "email" => self.open_browse_user_email_form(active, window, cx),
            "new-user" => {
                let anchor = self.browse_live.user_card_anchor.clone();
                self.open_user_form(None, anchor, window, cx);
            }
            "passwords" => {
                let Some(user) = self.workspace.browse.user(active) else {
                    return;
                };
                self.open_settings(crate::settings::Section::Browser, window, cx);
                if let Some(settings) = self.settings.clone() {
                    settings.update(cx, |view, cx| {
                        view.open_browser_passwords_of(user.profile, cx)
                    });
                }
            }
            "manage" => {
                self.open_settings(crate::settings::Section::Browser, window, cx);
                if let Some(settings) = self.settings.clone() {
                    settings.update(cx, |view, cx| view.open_browser_users(false, window, cx));
                }
            }
            _ => {
                if let Some(user) = (action.strip_prefix("user:")).and_then(|ix| ix.parse().ok()) {
                    self.show_browse_user(user, window, cx);
                }
            }
        }
    }

    // ---- Pulling down: the users' panel ----

    /// A pull may start: Browser mode (one user is enough: the panel
    /// offers "New User"), the rail at rest.
    fn browse_can_pull(&self) -> bool {
        self.browser_mode() && self.workspace.browse.user_count() > 0 && !self.mode_moving()
    }

    /// Catches two-finger pulls over the user on screen's sidebar before
    /// its list sees them (the capture phase, ahead of the rail's swipe):
    /// one down from the list's top slides the tabs and opens the users'
    /// panel; any other scrolls, or swipes the rail, as before.
    pub(super) fn browse_user_pull_catcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let inside =
                        bounds.contains(&event.position) && hitbox.should_handle_scroll(window);
                    let took = shell
                        .update(cx, |shell, cx| {
                            shell.browse_pull_wheel(event, inside, window, cx)
                        })
                        .unwrap_or(false);
                    if took {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// A wheel event for the pull (`inside`: over the sidebar). Returns
    /// whether the pull took it. Mice and momentum after the lift never
    /// pull.
    fn browse_pull_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        inside: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ScrollDelta::Pixels(delta) = event.delta else {
            return false;
        };
        let (dx, dy) = (delta.x.as_f32(), delta.y.as_f32());
        let now = Instant::now();
        let (step, before) = match event.touch_phase {
            TouchPhase::Started => {
                // A pull still under way lost its lift: it lets go.
                self.finish_browse_pull(false, window, cx);
                if !inside || !self.browse_can_pull() {
                    return false;
                }
                let browse = &self.workspace.browse;
                let at_top = self.browse_live.tabs_scroll.offset().y >= px(-0.5);
                let mut pull =
                    crate::modes::UserPull::new(at_top, browse.user_count(), browse.active_user());
                let before = pull.picked();
                let step = pull.travel(dx, dy);
                self.browse_live.user_pull = Some(pull);
                self.browse_live.user_pull_opened_at = None;
                self.browse_live.user_pull_picked_at = None;
                (step, before)
            }
            TouchPhase::Moved => match self.browse_live.user_pull.as_mut() {
                Some(pull) => {
                    let before = pull.picked();
                    (pull.travel(dx, dy), before)
                }
                None => return false,
            },
            TouchPhase::Ended | TouchPhase::Cancelled => {
                return self.finish_browse_pull(true, window, cx);
            }
        };
        self.browse_live.user_pull_at = Some(now);
        if step.opened {
            self.browse_live.user_pull_opened_at = Some(now);
        }
        if step.moved {
            self.browse_live.user_pull_picked_at = Some((before, now));
        }
        let new_user = (self.browse_live.user_pull.as_ref()).is_some_and(|pull| pull.new_user());
        if step.moved && new_user {
            // Past the last user: "New User", felt as a stronger click.
            haptic_burst(cx);
        } else if step.opened || step.moved {
            haptic_click();
        }
        if step.taken {
            self.browse_live.user_pull_release = None;
            self.notify_mode_chrome(cx);
        }
        step.taken
    }

    /// The pull is over: lifted with the panel open, the user picked comes
    /// on screen; short of it, or lost (`lifted` false), nothing changes.
    /// The panel closes and the tabs slide back up. Returns whether the
    /// gesture was a pull.
    fn finish_browse_pull(
        &mut self,
        lifted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.browse_live.user_pull_at = None;
        let Some(pull) = self.browse_live.user_pull.take() else {
            return false;
        };
        if !pull.pulling() {
            return false;
        }
        let picked = pull.picked();
        if lifted && pull.open() && self.browser_mode() {
            if pull.new_user() {
                self.open_browse_user_form_centered(window, cx);
            } else if picked != self.workspace.browse.active_user() {
                self.show_browse_user(picked, window, cx);
            }
        }
        if !cx.reduce_motion() && pull.slide() > 0.5 {
            self.browse_live.user_pull_release =
                Some(crate::modes::PullRelease::new(pull.slide(), Instant::now()));
        }
        self.notify_mode_chrome(cx);
        true
    }

    /// For each frame: ends a pull whose lift never came and a slide back
    /// that is over. Returns whether the pull still needs frames.
    pub(super) fn settle_browse_pull(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = Instant::now();
        if (self.browse_live.user_pull_at)
            .is_some_and(|at| now.saturating_duration_since(at) > PULL_STALE)
        {
            self.finish_browse_pull(false, window, cx);
        }
        if (self.browse_live.user_pull_release).is_some_and(|release| release.at(now).1) {
            self.browse_live.user_pull_release = None;
        }
        self.browse_live.user_pull_release.is_some()
            || (self.browse_live.user_pull.as_ref()).is_some_and(|pull| pull.pulling())
    }

    /// The room the tabs slide down by over the user on screen's sidebar,
    /// as the fingers pull and as they go back up after the lift, with a
    /// hint that fades in toward the panel. Nothing at rest.
    pub(super) fn browse_user_pull_slide(&self, compact: bool) -> Option<AnyElement> {
        let (height, progress) = match &self.browse_live.user_pull {
            Some(pull) if pull.pulling() => (pull.slide(), pull.progress()),
            _ => (
                (self.browse_live.user_pull_release)
                    .map_or(0., |release| release.at(Instant::now()).0),
                0.,
            ),
        };
        if height < 0.5 {
            return None;
        }
        let hint = (!compact).then(|| {
            div()
                .text_size(px(11.))
                .text_color(content(0.25 + 0.4 * progress))
                .child("Pull to switch user")
        });
        Some(
            div()
                .debug_selector(|| "browse-user-pull-slide".into())
                .w_full()
                .h(px(height))
                .flex_shrink_0()
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .children(hint)
                .into_any_element(),
        )
    }

    /// The users' panel an open pull shows over the whole sidebar: a list
    /// of the users in its middle, each its initial on its colour, its
    /// name and email (the initial alone in the compact rail), the user on
    /// screen ticked and the one the fingers picked grown and lit.
    /// Nothing while it is closed.
    pub(super) fn browse_user_picker(&self, compact: bool) -> Option<AnyElement> {
        let pull = (self.browse_live.user_pull.as_ref()).filter(|pull| pull.open())?;
        let now = Instant::now();
        let shown = (self.browse_live.user_pull_opened_at)
            .map_or(1., |at| crate::modes::eased_since(at, now, PANEL_MOTION));
        let picked = pull.picked();
        // How grown each user is: the one picked growing, the one before
        // it shrinking.
        let (before, grow) = match self.browse_live.user_pull_picked_at {
            Some((before, at)) => (
                Some(before),
                crate::modes::eased_since(at, now, PICK_MOTION),
            ),
            None => (None, 1.),
        };
        let browse = &self.workspace.browse;
        let active = browse.active_user();
        let users = browse.users();
        let (small, big) = if compact {
            (PANEL_AVATAR_COMPACT, PANEL_AVATAR_COMPACT_PICKED)
        } else {
            (PANEL_AVATAR, PANEL_AVATAR_PICKED)
        };
        let rows = users.into_iter().map(|user| {
            let ix = user.index;
            let weight = if ix == picked {
                grow
            } else if Some(ix) == before {
                1. - grow
            } else {
                0.
            };
            let side = small + (big - small) * weight;
            let avatar = div()
                .size(px(side))
                .flex_shrink_0()
                .rounded_full()
                .bg(user.tint.swatch())
                .when(ix == picked, |d| d.border_2().border_color(content(0.9)))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(side * 0.42))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(gpui::white())
                .child(
                    div()
                        .line_height(px(side))
                        .text_center()
                        .child(user_initial(&user.name)),
                );
            let label = (!compact).then(|| {
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .when(ix == picked, |d| {
                                d.debug_selector(|| "browse-user-pick-name".into())
                            })
                            .truncate()
                            .text_size(px(13. + 2. * weight))
                            .font_weight(if ix == picked {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(content(0.7 + 0.25 * weight))
                            .child(user.name.clone()),
                    )
                    .children(user.email.clone().map(|email| {
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(content(0.45))
                            .child(email)
                    }))
            });
            div()
                .debug_selector(move || format!("browse-user-pick-{ix}"))
                .w_full()
                .h(px(side + if compact { 6. } else { 14. }))
                .flex_shrink_0()
                .px(px(if compact { 0. } else { 10. }))
                .rounded(px(10.))
                .flex()
                .items_center()
                .when(compact, |d| d.justify_center())
                .gap(px(10.))
                .opacity(0.6 + 0.4 * weight)
                .bg(content(0.1 * weight))
                .child(avatar)
                .children(label)
                .when(!compact && ix == active, |d| {
                    d.child(icon("check", 13.).text_color(content(0.55)))
                })
        });
        // After the users, a little farther down: "New User".
        let new_ix = browse.user_count();
        let weight = if pull.new_user() {
            grow
        } else if before == Some(new_ix) {
            1. - grow
        } else {
            0.
        };
        let side = small + (big - small) * weight;
        let new_row = div()
            .debug_selector(|| "browse-user-pick-new".into())
            .w_full()
            .h(px(side + if compact { 6. } else { 14. }))
            .mt(px(8.))
            .flex_shrink_0()
            .px(px(if compact { 0. } else { 10. }))
            .rounded(px(10.))
            .flex()
            .items_center()
            .when(compact, |d| d.justify_center())
            .gap(px(10.))
            .opacity(0.6 + 0.4 * weight)
            .bg(content(0.1 * weight))
            .child(
                div()
                    .size(px(side))
                    .flex_shrink_0()
                    .rounded_full()
                    .border_1()
                    .border_color(content(0.35 + 0.5 * weight))
                    .text_color(content(0.6 + 0.35 * weight))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("plus", side * 0.4)),
            )
            .when(!compact, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13. + 2. * weight))
                        .font_weight(if weight > 0.5 {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(content(0.7 + 0.25 * weight))
                        .child("New User…"),
                )
            });
        let row = div()
            .w_full()
            .max_w(px(PANEL_LIST_WIDTH))
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(rows)
            .child(new_row);
        let title = (!compact).then(|| {
            div()
                .text_size(px(11.))
                .text_color(content(0.45))
                .child("Switch user")
        });
        let hint = (!compact).then(|| {
            div()
                .text_size(px(10.5))
                .text_color(content(0.35))
                .child("Swipe to choose, lift to switch")
        });
        Some(
            div()
                .debug_selector(|| "browse-user-picker".into())
                .absolute()
                .top(px(PANEL_INSET))
                .bottom(px(PANEL_INSET))
                .left(px(PANEL_INSET))
                .right(px(PANEL_INSET))
                .opacity(shown)
                .rounded(px(PANEL_RADIUS))
                .shadow(crate::popover::shadow())
                .child(
                    canvas(
                        |_, _, _| {},
                        |bounds, _, window, _| {
                            crate::popover::paint_glass(
                                bounds,
                                gpui::Corners::all(px(PANEL_RADIUS)),
                                crate::popover::glass_tint(),
                                window,
                            )
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .child(
                    div()
                        .relative()
                        .size_full()
                        .px(px(if compact { 2. } else { 10. }))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(14.))
                        .children(title)
                        .child(row)
                        .children(hint),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(PANEL_RADIUS))
                        .border_1()
                        .border_color(content(0.1)),
                )
                .into_any_element(),
        )
    }
}

/// The users' panel: its avatars, at rest and picked (and in the compact
/// rail), how far it keeps from the sidebar's edges, its corners; how long
/// it takes to come in, and a user to grow.
const PANEL_AVATAR: f32 = 28.;
const PANEL_AVATAR_PICKED: f32 = 40.;
const PANEL_LIST_WIDTH: f32 = 240.;
const PANEL_AVATAR_COMPACT: f32 = 24.;
const PANEL_AVATAR_COMPACT_PICKED: f32 = 34.;
const PANEL_INSET: f32 = 4.;
const PANEL_RADIUS: f32 = 12.;
const PANEL_MOTION: Duration = Duration::from_millis(170);
const PICK_MOTION: Duration = Duration::from_millis(150);
/// After this long without an event a pull is over, its lift lost. Long,
/// as fingers held still on a user send nothing.
const PULL_STALE: Duration = Duration::from_secs(4);

/// Three firm clicks in a row: stronger than one, for "New User".
fn haptic_burst(cx: &mut Context<Shell>) {
    haptic_click();
    cx.spawn(async move |_, cx| {
        for _ in 0..2 {
            cx.background_executor().timer(HAPTIC_BURST_GAP).await;
            haptic_click();
        }
    })
    .detach();
}

/// The time between a burst's clicks.
const HAPTIC_BURST_GAP: Duration = Duration::from_millis(45);

/// A firm click under the fingers on a Force Touch trackpad (none
/// elsewhere, nor with "Force Click and haptic feedback" off): as the
/// users' panel opens and as the fingers pick another user.
fn haptic_click() {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{
            NSHapticFeedbackManager, NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime,
            NSHapticFeedbackPerformer,
        };
        NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
            NSHapticFeedbackPattern::LevelChange,
            NSHapticFeedbackPerformanceTime::Now,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::AppMode;
    use gpui::{TestAppContext, VisualTestContext};

    fn browse_window(cx: &mut TestAppContext) -> gpui::WindowHandle<Shell> {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (window, _, _) = super::super::tests::window(cx);
        window
            .update(cx, |shell, window, cx| {
                shell.workspace.classic_layout = true;
                shell.set_mode(AppMode::Browser, window, cx);
                shell.invalidate_chrome(cx);
            })
            .unwrap();
        cx.run_until_parked();
        window
    }

    /// The menu's rows as text: separators as "-", a check as "(on)".
    fn rows(shell: &Shell) -> Vec<String> {
        let (_, items, _, style) = shell.browse_user_menu();
        assert_eq!(style, MenuStyle::Native);
        (items.iter())
            .filter_map(|item| match item {
                MenuItem::Action(action) if action.checked => {
                    Some(format!("{} (on)", action.label))
                }
                MenuItem::Action(action) => Some(action.label.to_string()),
                MenuItem::Separator => Some("-".into()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_users_avatar_and_mail() {
        assert_eq!(user_initial("work"), "W");
        assert_eq!(user_initial("  ilo"), "I");
        assert_eq!(user_initial(""), "?");
        assert_eq!(mail_name("me@gmail.com"), "Gmail");
        assert_eq!(mail_name("me@company.test"), "Gmail");
        assert_eq!(mail_name("me@Outlook.com"), "Outlook");
    }

    #[gpui::test]
    fn a_new_user_starts_on_a_new_tab_or_its_sign_in(cx: &mut TestAppContext) {
        let window = browse_window(cx);
        window
            .update(cx, |shell, window, cx| {
                // The tabs of user `index`, by their addresses.
                let tabs = |shell: &Shell, index: usize| -> Vec<String> {
                    (shell.workspace.browse.model.all_tabs())
                        .filter(|tab| {
                            (shell.workspace.browse.pane_of(tab.id))
                                .and_then(|pane| shell.workspace.browse.user_of(pane))
                                == Some(index)
                        })
                        .map(|tab| tab.url.clone())
                        .collect()
                };
                fn create(
                    shell: &mut Shell,
                    name: &str,
                    email: &str,
                    window: &mut Window,
                    cx: &mut Context<Shell>,
                ) -> usize {
                    shell.open_browse_user_form(window, cx);
                    let form = shell.browse_live.user_form.as_ref().unwrap();
                    let (input, field) = (form.input.clone(), form.email.clone());
                    input.update(cx, |input, cx| input.set_text(name.into(), cx));
                    field.update(cx, |input, cx| input.set_text(email.into(), cx));
                    shell.create_browse_user(window, cx);
                    assert!(!shell.browse_user_form_open());
                    shell.workspace.browse.user_count() - 1
                }

                // Without an email: one new tab, the one on screen.
                let work = create(shell, "Work", "", window, cx);
                assert_eq!(shell.workspace.browse.active_user(), work);
                assert_eq!(tabs(shell, work), [String::new()]);
                let active = shell.workspace.browse.active.unwrap();
                assert_eq!(shell.workspace.browse.user_of(active), Some(work));
                assert_eq!(
                    shell
                        .workspace
                        .browse
                        .model
                        .active_tab()
                        .map(|t| t.url.as_str()),
                    Some("")
                );

                // With one: its mail's sign-in, and nothing else.
                let mail = create(shell, "Mail", " me@hotmail.com ", window, cx);
                assert_eq!(shell.workspace.browse.active_user(), mail);
                assert_eq!(
                    tabs(shell, mail),
                    [crate::modes::sign_in_url("me@hotmail.com")]
                );
                let active = shell.workspace.browse.active.unwrap();
                assert_eq!(shell.workspace.browse.user_of(active), Some(mail));
                // The first user's tabs stayed its own.
                assert_eq!(tabs(shell, work), [String::new()]);
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_sidebar_card_shows_the_user_and_its_menu_edits_the_email(cx: &mut TestAppContext) {
        let window = browse_window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        // One user without an email: its name and "Add email", under the tabs.
        let card = visual
            .debug_bounds("browse-user-card")
            .expect("the user card");
        let tabs = visual.debug_bounds("browse-tabs").expect("the tab list");
        assert!(card.top() >= tabs.bottom(), "{card:?} under {tabs:?}");
        assert!(visual.debug_bounds("browse-user-avatar").is_some());
        assert!(visual.debug_bounds("browse-user-card-add-email").is_some());
        assert!(visual.debug_bounds("browse-user-card-email").is_none());
        let first = window
            .update(visual, |shell, _, _| {
                let first = shell.workspace.browse.user(0).unwrap().name;
                assert_eq!(
                    rows(shell),
                    [
                        format!("{first} (on)").as_str(),
                        "-",
                        "Add Email…",
                        "Passwords…",
                        "-",
                        "New Browser User…",
                        "Manage Users…",
                    ]
                );
                first
            })
            .unwrap();

        // A click opens the menu over the card.
        visual.simulate_click(card.center(), gpui::Modifiers::default());
        visual.run_until_parked();
        window
            .update(visual, |shell, window, cx| {
                assert!(shell.menu_open(&MenuTarget::BrowseUser));
                // Add Email: the form for the user's email alone.
                shell.run_browse_user_menu("email", window, cx);
                assert!(!shell.menu_open(&MenuTarget::BrowseUser));
                let form = shell.browse_live.user_form.as_ref().unwrap();
                assert!(form.edit.is_some());
                let email = form.email.clone();
                email.update(cx, |input, cx| input.set_text(" me@gmail.com ".into(), cx));
                shell.create_browse_user(window, cx);
                assert!(!shell.browse_user_form_open());
                assert_eq!(shell.workspace.browse.user_count(), 1);
                let user = shell.workspace.browse.user(0).unwrap();
                assert_eq!(user.email.as_deref(), Some("me@gmail.com"));
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("browse-user-card-email").is_some());
        assert!(visual.debug_bounds("browse-user-card-add-email").is_none());
        let form = visual.debug_bounds("browse-user-form");
        assert!(form.is_none(), "the form closed");

        window
            .update(visual, |shell, window, cx| {
                // With an email: its sign-in, and Edit Email.
                let now = rows(shell);
                assert_eq!(&now[2..4], ["Sign in to Gmail", "Edit Email…"]);
                shell.run_browse_user_menu("sign-in", window, cx);
                let tab = shell.workspace.browse.model.active_tab().unwrap();
                assert_eq!(tab.url, crate::modes::sign_in_url("me@gmail.com"));
                // Edit Email starts from the address; emptied, it forgets it.
                shell.run_browse_user_menu("email", window, cx);
                let email = shell.browse_live.user_form.as_ref().unwrap().email.clone();
                assert_eq!(email.read(cx).content.to_string(), "me@gmail.com");
                email.update(cx, |input, cx| input.set_text(String::new(), cx));
                shell.create_browse_user(window, cx);
                assert_eq!(shell.workspace.browse.user(0).unwrap().email, None);

                // A second user: listed, and picked, it comes on screen.
                let work = shell.browse_add_user("Work", BrowseTint::Blue, cx).unwrap();
                assert_eq!(
                    rows(shell)[..2],
                    [format!("{first} (on)"), "Work".to_string()]
                );
                shell.run_browse_user_menu(&format!("user:{work}"), window, cx);
                assert_eq!(shell.workspace.browse.active_user(), work);
                assert_eq!(rows(shell)[1], "Work (on)");
                // New Browser User opens the form for a new user.
                shell.run_browse_user_menu("new-user", window, cx);
                let form = shell.browse_live.user_form.as_ref().unwrap();
                assert!(form.edit.is_none());
                shell.close_browse_user_form(window, cx);
                // Manage Users opens Settings at the users.
                shell.run_browse_user_menu("manage", window, cx);
                assert!(shell.settings.is_some());
                // Passwords opens Settings at the passwords of the user on screen.
                shell.run_browse_user_menu("passwords", window, cx);
                let settings = shell.settings.clone().unwrap();
                assert_eq!(
                    settings.read(cx).password_filter_for_test(),
                    Some("user-profile-2".into())
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_pull_down_slides_the_tabs_then_the_panel_picks_a_user(cx: &mut TestAppContext) {
        use crate::modes::{PULL_OPEN, PULL_STEP};
        let window = browse_window(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |shell, _, cx| {
                shell.browse_add_user("Work", BrowseTint::Blue, cx).unwrap();
                shell
                    .browse_add_user("Home", BrowseTint::Green, cx)
                    .unwrap();
                shell.invalidate_chrome(cx);
            })
            .unwrap();
        visual.run_until_parked();
        let sidebar = visual.debug_bounds("browse-sidebar").expect("the sidebar");
        let tabs = visual.debug_bounds("browse-tabs").expect("the tab list");
        let at = tabs.center();
        let wheel = move |dx: f32, dy: f32, phase: TouchPhase| ScrollWheelEvent {
            position: at,
            delta: ScrollDelta::Pixels(gpui::point(px(dx), px(dy))),
            modifiers: gpui::Modifiers::default(),
            touch_phase: phase,
        };
        let touch = |visual: &mut VisualTestContext| {
            visual.simulate_mouse_move(at, None, gpui::Modifiers::default());
            visual.simulate_event(wheel(0., 0., TouchPhase::Started));
        };
        let go = |visual: &mut VisualTestContext, dx: f32, dy: f32| {
            visual.simulate_event(wheel(dx, dy, TouchPhase::Moved));
            visual.run_until_parked();
        };
        let lift = |visual: &mut VisualTestContext| {
            visual.simulate_event(wheel(0., 0., TouchPhase::Ended));
            visual.run_until_parked();
        };
        let user = |visual: &mut VisualTestContext| {
            window
                .update(visual, |shell, _, _| shell.workspace.browse.active_user())
                .unwrap()
        };
        let picked = |visual: &mut VisualTestContext| {
            window
                .update(visual, |shell, _, _| {
                    shell
                        .browse_live
                        .user_pull
                        .as_ref()
                        .map(|pull| pull.picked())
                })
                .unwrap()
        };
        // First the tabs slide down after the fingers; no panel yet.
        touch(visual);
        go(visual, 0., 10.);
        go(visual, 0., 30.);
        let slid = visual.debug_bounds("browse-tabs").unwrap();
        assert!(slid.top() > tabs.top() + px(10.), "{slid:?} below {tabs:?}");
        assert!(visual.debug_bounds("browse-user-pull-slide").is_some());
        assert!(visual.debug_bounds("browse-user-picker").is_none());
        // Short of the panel, the lift changes nothing.
        lift(visual);
        assert_eq!(user(visual), 0);
        assert!(visual.debug_bounds("browse-user-picker").is_none());
        // Far enough: the panel fills the sidebar, every user in a row,
        // the user on screen picked and grown.
        touch(visual);
        go(visual, 0., 10.);
        go(visual, 0., PULL_OPEN);
        let panel = visual
            .debug_bounds("browse-user-picker")
            .expect("the panel");
        assert!(
            panel.size.width > sidebar.size.width - px(10.),
            "{panel:?} in {sidebar:?}"
        );
        assert!(
            panel.size.height > sidebar.size.height - px(10.),
            "{panel:?} in {sidebar:?}"
        );
        // A list: one user under the other, the one picked the taller.
        let first = visual.debug_bounds("browse-user-pick-0").unwrap();
        let second = visual.debug_bounds("browse-user-pick-1").unwrap();
        assert!(second.top() >= first.bottom() && (second.left() - first.left()).abs() < px(1.));
        assert!(first.size.height > second.size.height);
        assert!(visual.debug_bounds("browse-user-pick-2").is_some());
        assert!(visual.debug_bounds("browse-user-pick-name").is_some());
        assert_eq!(picked(visual), Some(0));
        // Less than a step does not pick; a step does, a user at a time.
        go(visual, PULL_STEP * 0.4, 0.);
        assert_eq!(picked(visual), Some(0));
        go(visual, PULL_STEP * 0.3, 0.);
        assert_eq!(picked(visual), Some(1));
        go(visual, PULL_STEP, 0.);
        assert_eq!(picked(visual), Some(2));
        go(visual, -PULL_STEP, 0.);
        assert_eq!(picked(visual), Some(1));
        assert_eq!(user(visual), 0);
        lift(visual);
        assert_eq!(user(visual), 1);
        assert!(visual.debug_bounds("browse-user-picker").is_none());
        assert_eq!(
            window
                .update(visual, |shell, _, _| shell.workspace.mode)
                .unwrap(),
            AppMode::Browser
        );
        // Opened and lifted on the user on screen: nothing changes.
        touch(visual);
        go(visual, 0., 10.);
        go(visual, 0., PULL_OPEN);
        lift(visual);
        assert_eq!(user(visual), 1);
        // Up first is the list's own scroll.
        touch(visual);
        go(visual, 0., -15.);
        go(visual, 0., PULL_OPEN * 2.);
        lift(visual);
        assert_eq!(user(visual), 1);
        // A pull whose lift never came lets go at the next touch.
        touch(visual);
        go(visual, 0., 10.);
        go(visual, 0., PULL_OPEN);
        go(visual, PULL_STEP, 0.);
        assert!(visual.debug_bounds("browse-user-picker").is_some());
        touch(visual);
        lift(visual);
        assert_eq!(user(visual), 1);
        assert!(visual.debug_bounds("browse-user-picker").is_none());
        // Farther than a step past the last user: "New User", whose lift
        // opens the form in the middle of the page.
        window
            .update(visual, |shell, window, cx| {
                shell.browse_new_tab(Some("https://w.test/".into()), None, true, window, cx);
            })
            .unwrap();
        visual.run_until_parked();
        touch(visual);
        go(visual, 0., 10.);
        go(visual, 0., PULL_OPEN);
        assert!(visual.debug_bounds("browse-user-pick-new").is_some());
        go(visual, 0., PULL_STEP);
        assert_eq!(picked(visual), Some(2));
        go(visual, 0., PULL_STEP * 1.2);
        assert_eq!(picked(visual), Some(3));
        lift(visual);
        assert_eq!(user(visual), 1);
        let form = visual.debug_bounds("browse-user-form").expect("the form");
        let page = window
            .update(visual, |shell, _, _| {
                let pane = shell.workspace.browse.active.expect("a page");
                shell.browse_live.pane_frames.borrow().get(&pane).copied()
            })
            .unwrap()
            .expect("the page's frame");
        let (form, page) = (form.center(), page.center());
        assert!((form.x - page.x).abs() < px(30.), "{form:?} at {page:?}");
        assert!((form.y - page.y).abs() < px(60.), "{form:?} at {page:?}");
        window
            .update(visual, |shell, window, cx| {
                shell.close_browse_user_form(window, cx)
            })
            .unwrap();
        visual.run_until_parked();
        // With one user the panel still opens: "New User" after it.
        window
            .update(visual, |shell, window, cx| {
                shell.browse_remove_user(2, window, cx).unwrap();
                shell.browse_remove_user(1, window, cx).unwrap();
            })
            .unwrap();
        visual.run_until_parked();
        touch(visual);
        go(visual, 0., 10.);
        go(visual, 0., PULL_OPEN);
        assert!(visual.debug_bounds("browse-user-picker").is_some());
        assert!(visual.debug_bounds("browse-user-pick-new").is_some());
        lift(visual);
        assert!(visual.debug_bounds("browse-user-form").is_none());
    }
}
