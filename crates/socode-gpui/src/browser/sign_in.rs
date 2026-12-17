//! Signing in as the browser user (docs/native/modes.md §"Signing in as the
//! user"). A browser user may have an email ([`crate::modes::BrowseUser`]);
//! the shell gives it to the user's pages ([`BrowserPage::set_user_email`]),
//! never to a project's.
//!
//! - On a site of the address's provider ([`sign_in_site`]) that the
//!   profile is not signed in to, a bar asks "Sign in to <site> as
//!   <email>?". **Sign in** opens the provider's sign-in with the address
//!   filled in, going back to the page after it ([`sign_in_url_for`]);
//!   **Not now** keeps it away from that site for the user until the app
//!   quits.
//!   - Google ([`google_site`]: YouTube and a few of Google's own hosts)
//!     takes any address but Outlook's; signed in is the profile's Google
//!     session cookies ([`has_google_session`]).
//!   - Microsoft ([`microsoft_site`]: Outlook's web hosts and Microsoft's
//!     account pages) takes Outlook's addresses
//!     ([`crate::modes::outlook_address`]); its session has no simple
//!     cookie test, so the address decides ([`microsoft_signed_in`]): a
//!     page of the mail that did not go to a sign-in page is signed in,
//!     and a sign-in page is offered the address (`login_hint`).
//! - On any other sign-in form without a saved login, "Fill as <email>"
//!   fills the user name field (`browser_passwords.rs`, [`offers_email_fill`];
//!   only on a real sign-in form, [`sign_in_form`]).
//!
//! Neither sends the email anywhere before the user's click: the checks read
//! the address and the profile's cookies through the page's own CDP
//! session, and the bar is the app's, not the page's.
use super::*;

/// Google's cookies of a signed-in session (on `.google.com`, and
/// YouTube's own on `.youtube.com`): `SID` and its secure twins. Google
/// deletes them on signing out; `NID`, `AEC` and consent cookies, which
/// anyone gets, are not among them.
const GOOGLE_SESSION_COOKIES: [&str; 3] = ["SID", "__Secure-1PSID", "__Secure-3PSID"];

/// Where those cookies are read from (`Network.getCookies`).
const GOOGLE_COOKIE_URLS: [&str; 3] = [
    "https://accounts.google.com/",
    "https://www.google.com/",
    "https://www.youtube.com/",
];

/// The Google hosts the bar shows on, besides `google.com` itself: the
/// everyday ones only, so consent, support and developer pages stay quiet.
const GOOGLE_HOSTS: [(&str, &str); 8] = [
    ("mail.google.com", "Gmail"),
    ("drive.google.com", "Google Drive"),
    ("docs.google.com", "Google Docs"),
    ("calendar.google.com", "Google Calendar"),
    ("meet.google.com", "Google Meet"),
    ("photos.google.com", "Google Photos"),
    ("keep.google.com", "Google Keep"),
    ("contacts.google.com", "Google Contacts"),
];

/// Outlook's web hosts: their mail pages are signed in, as a signed-out
/// visit goes on to a sign-in page or Microsoft's product page.
const OUTLOOK_HOSTS: [&str; 3] = [
    "outlook.live.com",
    "outlook.office.com",
    "outlook.office365.com",
];

/// Microsoft's sign-in pages (personal and work accounts).
const MICROSOFT_LOGIN_HOSTS: [&str; 2] = ["login.live.com", "login.microsoftonline.com"];

/// Microsoft's account pages.
const MICROSOFT_ACCOUNT_HOST: &str = "account.microsoft.com";

/// Whose sign-in a site is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Provider {
    Google,
    Microsoft,
}

impl Provider {
    /// Whether `email` is an account of the provider's: Outlook's
    /// addresses are Microsoft's; any other is offered at Google, which
    /// hosts companies' mail too (Google Workspace).
    pub(super) fn takes(self, email: &str) -> bool {
        let email = email.trim();
        email.contains('@')
            && match self {
                Provider::Google => !crate::modes::outlook_address(email),
                Provider::Microsoft => crate::modes::outlook_address(email),
            }
    }
}

/// A site the bar may show on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SignInSite {
    /// What "Not now" is kept by: the host without `www.` or `m.`.
    pub key: String,
    /// What the bar calls it.
    pub name: &'static str,
    pub provider: Provider,
    /// Google's name for the service, for its sign-in page.
    pub service: Option<&'static str>,
    /// A YouTube site: the sign-in goes back through YouTube's own
    /// `/signin`, which takes the session over to `youtube.com`.
    pub youtube: bool,
}

/// `url`'s host, lowercased and without a trailing dot, if it is https.
fn https_host(url: &str) -> Option<(url::Url, String)> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    let host = host.trim_end_matches('.').to_owned();
    Some((parsed, host))
}

/// The site `url` is on, if the bar may show there: Google's
/// ([`google_site`]) or Microsoft's ([`microsoft_site`]).
pub(super) fn sign_in_site(url: &str) -> Option<SignInSite> {
    google_site(url).or_else(|| microsoft_site(url))
}

/// The Google site `url` is on, if the bar may show there: `google.com`
/// (with `www.`), the hosts of [`GOOGLE_HOSTS`], and `youtube.com` (with
/// `www.` and `m.`) and `music.youtube.com`, over https. Never the sign-in
/// pages (`accounts.google.com`, `accounts.youtube.com`).
pub(super) fn google_site(url: &str) -> Option<SignInSite> {
    let (_, host) = https_host(url)?;
    let host = host.as_str();
    let site = |key: &str, name, service, youtube| SignInSite {
        key: key.to_owned(),
        name,
        provider: Provider::Google,
        service,
        youtube,
    };
    Some(match host {
        "youtube.com" | "www.youtube.com" | "m.youtube.com" => {
            site("youtube.com", "YouTube", Some("youtube"), true)
        }
        "music.youtube.com" => site(host, "YouTube Music", Some("youtube"), true),
        "google.com" | "www.google.com" => site("google.com", "Google", None, false),
        _ => {
            let (host, name) = GOOGLE_HOSTS.iter().find(|(h, _)| *h == host)?;
            let service = (*host == "mail.google.com").then_some("mail");
            site(host, name, service, false)
        }
    })
}

/// The Microsoft site `url` is on, if the bar may show there: Outlook's
/// web hosts ([`OUTLOOK_HOSTS`]), Microsoft's sign-in pages
/// ([`MICROSOFT_LOGIN_HOSTS`]) and its account pages, over https.
pub(super) fn microsoft_site(url: &str) -> Option<SignInSite> {
    let (_, host) = https_host(url)?;
    let name = if OUTLOOK_HOSTS.contains(&host.as_str()) {
        "Outlook"
    } else if host == MICROSOFT_ACCOUNT_HOST {
        "your Microsoft account"
    } else if MICROSOFT_LOGIN_HOSTS.contains(&host.as_str()) {
        "Microsoft"
    } else {
        return None;
    };
    Some(SignInSite {
        key: host,
        name,
        provider: Provider::Microsoft,
        service: None,
        youtube: false,
    })
}

/// Whether the bar may ask on `url` before the sign-in is checked: a site
/// of the bar's, an address of its provider's, and no "Not now" for the
/// site yet.
pub(super) fn may_offer(
    url: &str,
    email: Option<&str>,
    declined: impl Fn(&str) -> bool,
) -> Option<SignInSite> {
    let site = sign_in_site(url)?;
    (email.is_some_and(|email| site.provider.takes(email)) && !declined(&site.key)).then_some(site)
}

/// Whether the Microsoft page at `url` needs no sign-in as `email`, read
/// from its address alone:
///
/// - a sign-out (`logout`, `logoff`, `signout` in the path): never asked;
/// - Outlook: any page but its front door (`/`, `/owa/`), as a signed-out
///   visit to the mail goes on to a sign-in page;
/// - the account pages: any but the signed-out landing page (`/account`);
/// - the sign-in pages: any but where a sign-in starts (`login.srf`,
///   `oauth20_authorize.srf`; OAuth's `…/authorize`, SAML, WS-Federation),
///   and those already for `email` (`login_hint` or `username`).
///
/// Anything unreadable counts as signed in: no bar.
pub(super) fn microsoft_signed_in(url: &str, email: &str) -> bool {
    let Some((parsed, host)) = https_host(url) else {
        return true;
    };
    let path = parsed.path().to_ascii_lowercase();
    if ["logout", "logoff", "signout", "sign-out"]
        .iter()
        .any(|word| path.contains(word))
    {
        return true;
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let hinted = || {
        parsed.query_pairs().any(|(key, value)| {
            (key == "login_hint" || key == "username")
                && value.trim().eq_ignore_ascii_case(email.trim())
        })
    };
    match host.as_str() {
        "login.live.com" => {
            hinted()
                || !matches!(
                    segments.as_slice(),
                    [] | ["login.srf"] | ["oauth20_authorize.srf"]
                )
        }
        "login.microsoftonline.com" => {
            let starts = (path.contains("/oauth2/") && path.ends_with("/authorize"))
                || path.ends_with("/saml2")
                || path.ends_with("/wsfed");
            hinted() || !starts
        }
        MICROSOFT_ACCOUNT_HOST => segments.first() != Some(&"account"),
        _ => !matches!(segments.as_slice(), [] | ["owa"]),
    }
}

/// `url` with its `login_hint` set to `email` (one before is dropped);
/// the rest of the address stays as it was written.
fn with_login_hint(url: &str, email: &str) -> String {
    let hint: String = url::form_urlencoded::byte_serialize(email.trim().as_bytes()).collect();
    let (rest, fragment) = match url.split_once('#') {
        Some((rest, fragment)) => (rest, Some(fragment)),
        None => (url, None),
    };
    let (base, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut pairs: Vec<String> = (query.split('&'))
        .filter(|pair| !pair.is_empty() && !pair.starts_with("login_hint="))
        .map(str::to_owned)
        .collect();
    pairs.push(format!("login_hint={hint}"));
    let mut out = format!("{base}?{}", pairs.join("&"));
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

/// Whether a Google session is among `Network.getCookies`' answer
/// ([`GOOGLE_SESSION_COOKIES`] with a value, on `google.com` or
/// `youtube.com`).
pub(super) fn has_google_session(answer: &serde_json::Value) -> bool {
    let Some(cookies) = answer["cookies"].as_array() else {
        return false;
    };
    cookies.iter().any(|cookie| {
        let name = cookie["name"].as_str().unwrap_or("");
        let value = cookie["value"].as_str().unwrap_or("");
        let domain = (cookie["domain"].as_str().unwrap_or(""))
            .trim_start_matches('.')
            .to_ascii_lowercase();
        let ours = ["google.com", "youtube.com"]
            .iter()
            .any(|d| domain == *d || domain.ends_with(&format!(".{d}")));
        GOOGLE_SESSION_COOKIES.contains(&name) && !value.is_empty() && ours
    })
}

/// The provider's sign-in for `email` from the page at `url` on `site`,
/// going back to the page:
///
/// - Google's, through YouTube's `/signin` for YouTube;
/// - on a Microsoft sign-in page, the same page with the address as its
///   `login_hint`;
/// - on Outlook, its mail with the hint (which goes to the sign-in);
/// - on the account pages, Microsoft's sign-in with the hint, which goes
///   back to them.
pub(super) fn sign_in_url_for(site: &SignInSite, url: &str, email: &str) -> String {
    if site.provider == Provider::Microsoft {
        let email = email.trim();
        let hint: String = url::form_urlencoded::byte_serialize(email.as_bytes()).collect();
        return match site.key.as_str() {
            host if MICROSOFT_LOGIN_HOSTS.contains(&host) => with_login_hint(url, email),
            MICROSOFT_ACCOUNT_HOST => format!("https://login.live.com/login.srf?login_hint={hint}"),
            host => format!("https://{host}/mail/?login_hint={hint}"),
        };
    }
    let back = if site.youtube {
        let next: String = url::form_urlencoded::byte_serialize(url.as_bytes()).collect();
        format!("https://www.youtube.com/signin?action_handle_signin=true&app=desktop&next={next}")
    } else {
        url.to_owned()
    };
    crate::modes::google_sign_in_url(email, site.service, &back)
}

/// The hosts whose pages are all sign-in pages.
const SIGN_IN_HOSTS: [&str; 4] = [
    "accounts.google.com",
    "login.live.com",
    "login.microsoftonline.com",
    "login.microsoft.com",
];

/// Whether `url` is a sign-in page by its address: Google's and
/// Microsoft's sign-in hosts ([`SIGN_IN_HOSTS`]), or a path with a part
/// naming one (`login`, `signin`, `sign-in`, `sign_in`, `log-in`,
/// `logon`, `auth` but not `author`).
pub(super) fn known_sign_in_page(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "https" | "http") {
        return false;
    }
    let host = (parsed.host_str().unwrap_or("").to_ascii_lowercase())
        .trim_end_matches('.')
        .to_owned();
    if SIGN_IN_HOSTS.contains(&host.as_str()) {
        return true;
    }
    let path = parsed.path().to_ascii_lowercase();
    path.split('/').any(|part| {
        let auth = part.contains("auth")
            && !(part.contains("author")
                && !part.contains("authoriz")
                && !part.contains("authoris"));
        auth || ["login", "signin", "sign-in", "sign_in", "log-in", "logon"]
            .iter()
            .any(|word| part.contains(word))
    })
}

/// Whether a focused user name field belongs to a sign-in, so its user's
/// email may be offered: its form (or, outside any form, the page's
/// formless fields) has a password field (`form_password`, shown or
/// not: a two-step sign-in hides it), it says it holds a user name
/// (`autocomplete="username"`), or its document is a known sign-in page
/// ([`known_sign_in_page`]). A newsletter's email box is none of these.
pub(super) fn sign_in_form(url: &str, form_password: bool, autocomplete: &str) -> bool {
    let username =
        (autocomplete.split_ascii_whitespace()).any(|token| token.eq_ignore_ascii_case("username"));
    form_password || username || known_sign_in_page(url)
}

/// Whether a focused sign-in field offers "Fill as <email>": a user name
/// field (never a password field) of a sign-in form ([`sign_in_form`]), a
/// user with an email, and a site known to have no saved login
/// (`logins_known`: the vault could say).
pub(super) fn offers_email_fill(
    username_field: bool,
    sign_in_form: bool,
    email: Option<&str>,
    saved_logins: usize,
    logins_known: bool,
) -> bool {
    username_field
        && sign_in_form
        && email.is_some_and(|e| !e.trim().is_empty())
        && saved_logins == 0
        && logins_known
}

/// The sites each user said "Not now" to this run, by the user's profile
/// store and the site's key.
#[derive(Default)]
struct Declined(std::collections::HashSet<(String, String)>);
impl Global for Declined {}

fn declined(store: &str, site: &str, cx: &App) -> bool {
    cx.try_global::<Declined>()
        .is_some_and(|d| d.0.contains(&(store.to_owned(), site.to_owned())))
}

/// The bar's question.
#[derive(Clone, Debug)]
struct Offer {
    site: SignInSite,
    email: String,
    store: String,
}

/// A page's sign-in offer.
#[derive(Default)]
pub(super) struct PageSignIn {
    /// The user's email ([`BrowserPage::set_user_email`]).
    email: Option<String>,
    offer: Option<Offer>,
    /// The address the last check was made for.
    checked: Option<String>,
    checking: Option<gpui::Task<()>>,
}

impl BrowserPage {
    /// The email of the browser user whose page this is; `None` for any
    /// other page. The shell sets it, and again when it changes.
    pub(crate) fn set_user_email(&mut self, email: Option<String>, cx: &mut Context<Self>) {
        let email = email.filter(|e| !e.trim().is_empty());
        if self.sign_in.email == email {
            return;
        }
        self.sign_in.email = email;
        self.sign_in.offer = None;
        self.sign_in.checked = None;
        self.sign_in.checking = None;
        self.check_sign_in(cx);
        cx.notify();
    }

    pub(super) fn user_email(&self) -> Option<&str> {
        self.sign_in.email.as_deref()
    }

    /// The page committed `url`: the offer follows it, read afresh (a
    /// sign-in elsewhere comes back to the same address).
    pub(super) fn sign_in_follow_address(&mut self, url: &str, cx: &mut Context<Self>) {
        self.sign_in.checked = None;
        self.check_sign_in_at(url.to_owned(), cx);
    }

    /// Checks the page's address once (a load ended: the first commit may
    /// have come before the page's CDP session).
    pub(super) fn check_sign_in(&mut self, cx: &mut Context<Self>) {
        self.check_sign_in_at(self.url.clone(), cx);
    }

    fn check_sign_in_at(&mut self, url: String, cx: &mut Context<Self>) {
        if self.sign_in.checked.as_deref() == Some(url.as_str()) {
            return;
        }
        let store = history::store_name(&self.host.options.borrow().profile);
        let site = store.as_deref().and_then(|store| {
            may_offer(&url, self.sign_in.email.as_deref(), |site| {
                declined(store, site, cx)
            })
        });
        let (Some(site), Some(store), Some(email)) = (site, store, self.sign_in.email.clone())
        else {
            self.sign_in.checking = None;
            if self.sign_in.offer.take().is_some() {
                cx.notify();
            }
            return;
        };
        if (self.sign_in.offer.as_ref()).is_some_and(|o| o.site.key != site.key) {
            self.sign_in.offer = None;
            cx.notify();
        }
        if site.provider == Provider::Microsoft {
            // The address says it: no cookies to read.
            self.sign_in.checking = None;
            let signed_in = microsoft_signed_in(&url, &email);
            self.sign_in.checked = Some(url);
            self.sign_in.offer = (!signed_in).then_some(Offer { site, email, store });
            cx.notify();
            return;
        }
        // No session to ask yet: the load's end asks again.
        let Some(cdp) = self.cdp() else { return };
        self.sign_in.checked = Some(url);
        let cookies = cdp.call(
            "Network.getCookies",
            serde_json::json!({ "urls": GOOGLE_COOKIE_URLS }),
            None,
        );
        self.sign_in.checking = Some(cx.spawn(async move |this, cx| {
            // Unread, the user may be signed in: no bar.
            let signed_in = match cookies.await {
                Ok(answer) => has_google_session(&answer),
                Err(_) => true,
            };
            let _ = this.update(cx, |page, cx| {
                page.sign_in.checking = None;
                page.sign_in_checked(Offer { site, email, store }, signed_in, cx);
            });
        }));
    }

    /// The cookies were read: the bar asks unless the profile is signed in,
    /// or the page, its user's email or the user's answer changed meanwhile.
    fn sign_in_checked(&mut self, offer: Offer, signed_in: bool, cx: &mut Context<Self>) {
        let still = sign_in_site(&self.url).is_some_and(|s| s.key == offer.site.key)
            && self.sign_in.email.as_deref() == Some(offer.email.as_str())
            && !declined(&offer.store, &offer.site.key, cx);
        self.sign_in.offer = (still && !signed_in).then_some(offer);
        cx.notify();
    }

    /// The bar's Sign in: the provider's sign-in with the email filled in.
    fn sign_in_accepted(&mut self, cx: &mut Context<Self>) {
        let Some(offer) = self.sign_in.offer.take() else {
            return;
        };
        let url = sign_in_url_for(&offer.site, &self.url, &offer.email);
        self.load(url, cx);
        cx.notify();
    }

    /// The bar's Not now: the site asks this user no more this run.
    fn sign_in_declined(&mut self, cx: &mut Context<Self>) {
        let Some(offer) = self.sign_in.offer.take() else {
            return;
        };
        cx.default_global::<Declined>()
            .0
            .insert((offer.store, offer.site.key));
        cx.notify();
    }

    /// "Sign in to <site> as <email>?" over the page.
    pub(super) fn sign_in_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let offer = self.sign_in.offer.as_ref()?;
        // The page moved on to another site, or (at Microsoft) to a
        // signed-in page, meanwhile.
        if sign_in_site(&self.url).is_none_or(|s| s.key != offer.site.key)
            || (offer.site.provider == Provider::Microsoft
                && microsoft_signed_in(&self.url, &offer.email))
        {
            return None;
        }
        Some(
            sites::bar()
                .id("browser-sign-in-bar")
                .child(icon("account-user", 14.).text_color(content(0.6)))
                .child(div().flex_1().min_w_0().text_size(px(12.)).child(format!(
                    "Sign in to {} as {}?",
                    offer.site.name, offer.email
                )))
                .child(
                    modal::ghost_button("browser-sign-in-not-now", "Not now")
                        .h(px(26.))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.sign_in_declined(cx))),
                )
                .child(
                    modal::primary_button("browser-sign-in", "Sign in")
                        .h(px(26.))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.sign_in_accepted(cx))),
                )
                .into_any_element(),
        )
    }

    #[cfg(test)]
    fn sign_in_offer_for_test(&self) -> Option<(String, String)> {
        let offer = self.sign_in.offer.as_ref()?;
        Some((offer.site.key.clone(), offer.email.clone()))
    }

    /// As if the cookies of the page's address were read.
    #[cfg(test)]
    fn sign_in_checked_for_test(&mut self, signed_in: bool, cx: &mut Context<Self>) {
        let site = sign_in_site(&self.url).unwrap();
        let email = self.sign_in.email.clone().unwrap();
        let store = history::store_name(&self.host.options.borrow().profile).unwrap();
        self.sign_in_checked(Offer { site, email, store }, signed_in, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_bar_shows_on_a_few_google_sites_only() {
        let key = |url: &str| google_site(url).map(|s| s.key);
        for (url, site) in [
            ("https://www.youtube.com/watch?v=1", "youtube.com"),
            ("https://m.youtube.com/", "youtube.com"),
            ("https://youtube.com/", "youtube.com"),
            ("https://music.youtube.com/", "music.youtube.com"),
            ("https://www.google.com/search?q=a", "google.com"),
            ("https://google.com/", "google.com"),
            ("https://mail.google.com/mail/u/0/", "mail.google.com"),
            ("https://docs.google.com/document/d/1", "docs.google.com"),
            ("https://Drive.Google.com./drive", "drive.google.com"),
            ("https://calendar.google.com/", "calendar.google.com"),
            ("https://meet.google.com/abc", "meet.google.com"),
        ] {
            assert_eq!(key(url).as_deref(), Some(site), "{url}");
        }
        for url in [
            // The sign-in pages themselves.
            "https://accounts.google.com/ServiceLogin?Email=a",
            "https://accounts.youtube.com/accounts/SetSID",
            // Not on the list, or not Google's.
            "https://consent.google.com/ml",
            "https://support.google.com/",
            "https://notyoutube.com/",
            "https://youtube.com.example/",
            "https://google.com.tr/",
            // Not over https.
            "http://www.youtube.com/",
            "about:blank",
            "not a url",
        ] {
            assert_eq!(key(url), None, "{url}");
        }
        let youtube = google_site("https://www.youtube.com/").unwrap();
        assert_eq!(
            (youtube.name, youtube.service),
            ("YouTube", Some("youtube"))
        );
        let gmail = google_site("https://mail.google.com/").unwrap();
        assert_eq!((gmail.name, gmail.service), ("Gmail", Some("mail")));
    }

    #[test]
    fn only_a_users_google_address_is_offered_where_not_declined() {
        let none = |_: &str| false;
        let url = "https://www.youtube.com/";
        assert!(may_offer(url, Some("me@gmail.com"), none).is_some());
        assert!(may_offer(url, Some("me@company.example"), none).is_some());
        // No email: never.
        assert!(may_offer(url, None, none).is_none());
        assert!(may_offer(url, Some("  "), none).is_none());
        // Outlook's addresses are Microsoft accounts.
        assert!(may_offer(url, Some("me@hotmail.com"), none).is_none());
        // "Not now" for the site.
        assert!(may_offer(url, Some("me@gmail.com"), |s| s == "youtube.com").is_none());
        assert!(
            may_offer("https://mail.google.com/", Some("me@gmail.com"), |s| s
                == "youtube.com")
            .is_some()
        );
        // The sign-in page.
        assert!(may_offer("https://accounts.google.com/", Some("me@gmail.com"), none).is_none());
    }

    #[test]
    fn a_session_is_googles_sid_cookies_with_a_value() {
        let cookies = |list: serde_json::Value| json!({ "cookies": list });
        assert!(!has_google_session(&cookies(json!([]))));
        assert!(!has_google_session(&json!({})));
        // Anyone's cookies.
        assert!(!has_google_session(&cookies(json!([
            {"name": "NID", "value": "x", "domain": ".google.com"},
            {"name": "AEC", "value": "x", "domain": ".google.com"},
            {"name": "__Host-GAPS", "value": "x", "domain": "accounts.google.com"},
            {"name": "VISITOR_INFO1_LIVE", "value": "x", "domain": ".youtube.com"},
        ]))));
        assert!(has_google_session(&cookies(json!([
            {"name": "SID", "value": "abc", "domain": ".google.com"},
        ]))));
        assert!(has_google_session(&cookies(json!([
            {"name": "__Secure-1PSID", "value": "abc", "domain": ".youtube.com"},
        ]))));
        // Empty, or another site's cookie of the same name.
        assert!(!has_google_session(&cookies(json!([
            {"name": "SID", "value": "", "domain": ".google.com"},
            {"name": "SID", "value": "abc", "domain": "notgoogle.com"},
        ]))));
    }

    #[test]
    fn sign_in_goes_back_to_the_page() {
        let drive = google_site("https://drive.google.com/drive/").unwrap();
        assert_eq!(
            sign_in_url_for(&drive, "https://drive.google.com/drive/", "me@gmail.com"),
            "https://accounts.google.com/ServiceLogin?continue=\
             https%3A%2F%2Fdrive.google.com%2Fdrive%2F&Email=me%40gmail.com"
        );
        let youtube = google_site("https://www.youtube.com/").unwrap();
        let url = sign_in_url_for(
            &youtube,
            "https://www.youtube.com/watch?v=a&t=1",
            "me@gmail.com",
        );
        assert_eq!(
            url,
            "https://accounts.google.com/ServiceLogin?service=youtube&continue=\
             https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue\
             %26app%3Ddesktop%26next%3Dhttps%253A%252F%252Fwww.youtube.com%252Fwatch\
             %253Fv%253Da%2526t%253D1&Email=me%40gmail.com"
        );
    }

    #[gpui::test]
    fn the_bar_asks_until_signed_in_or_not_now(cx: &mut gpui::TestAppContext) {
        let page = |url: &str, cx: &mut gpui::TestAppContext| {
            cx.new(|cx| BrowserPage::new(url.into(), String::new(), 100, "/tmp".into(), cx))
        };
        let youtube = page("https://www.youtube.com/", cx);
        youtube.update(cx, |page, cx| {
            page.set_user_email(Some("me@gmail.com".into()), cx);
            // No CDP session to read the cookies with: nothing.
            page.sign_in_follow_address("https://www.youtube.com/", cx);
            assert_eq!(page.sign_in_offer_for_test(), None);
            page.sign_in_checked_for_test(true, cx);
            assert_eq!(page.sign_in_offer_for_test(), None, "signed in");
            page.sign_in_checked_for_test(false, cx);
            assert_eq!(
                page.sign_in_offer_for_test(),
                Some(("youtube.com".into(), "me@gmail.com".into()))
            );
            // Another site of the page's: the bar goes.
            page.sign_in_follow_address("https://example.com/", cx);
            assert_eq!(page.sign_in_offer_for_test(), None);
            page.url = "https://m.youtube.com/".into();
            page.sign_in_checked_for_test(false, cx);
            page.sign_in_declined(cx);
            assert_eq!(page.sign_in_offer_for_test(), None);
            page.sign_in_checked_for_test(false, cx);
            assert_eq!(page.sign_in_offer_for_test(), None, "not now, this run");
            // The user's email forgotten: never.
            page.url = "https://mail.google.com/".into();
            page.sign_in_checked_for_test(false, cx);
            assert!(page.sign_in_offer_for_test().is_some(), "another site");
            page.set_user_email(None, cx);
            assert_eq!(page.sign_in_offer_for_test(), None);
        });
    }

    #[test]
    fn the_email_is_offered_for_a_user_name_field_without_saved_logins() {
        let email = Some("me@gmail.com");
        assert!(offers_email_fill(true, true, email, 0, true));
        // A password field: never.
        assert!(!offers_email_fill(false, true, email, 0, true));
        // Not a sign-in form (a newsletter's box).
        assert!(!offers_email_fill(true, false, email, 0, true));
        // No email.
        assert!(!offers_email_fill(true, true, None, 0, true));
        assert!(!offers_email_fill(true, true, Some(""), 0, true));
        // Saved logins are offered instead, or may be once the vault opens.
        assert!(!offers_email_fill(true, true, email, 1, true));
        assert!(!offers_email_fill(true, true, email, 0, false));
    }

    #[test]
    fn only_a_sign_in_forms_field_is_a_sign_in() {
        let page = "https://shop.example/blog/post";
        // A newsletter's email box: no password, no user name, no sign-in.
        assert!(!sign_in_form(page, false, ""));
        assert!(!sign_in_form(page, false, "email"));
        // Its form has a password field (shown or not).
        assert!(sign_in_form(page, true, ""));
        assert!(sign_in_form(page, true, "email"));
        // It says it holds a user name.
        assert!(sign_in_form(page, false, "username"));
        assert!(sign_in_form(page, false, "section-a Username webauthn"));
        // A sign-in page by its address.
        for url in [
            "https://accounts.google.com/v3/signin/identifier?flowName=x",
            "https://login.live.com/login.srf",
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
            "https://shop.example/login",
            "https://shop.example/account/Sign-In?next=/",
            "https://shop.example/users/sign_in",
            "https://shop.example/signin.html",
            "https://shop.example/oauth2/authorize",
            "https://shop.example/auth/start",
            "https://shop.example/u/log-in",
        ] {
            assert!(known_sign_in_page(url), "{url}");
            assert!(sign_in_form(url, false, "email"), "{url}");
        }
        for url in [
            page,
            "https://shop.example/",
            "https://shop.example/authors/jane",
            "https://shop.example/newsletter?ref=login",
            "https://login.example.com/",
            "about:blank",
            "not a url",
        ] {
            assert!(!known_sign_in_page(url), "{url}");
        }
    }

    #[test]
    fn microsoft_sites_take_outlooks_addresses() {
        let key = |url: &str| microsoft_site(url).map(|s| (s.key, s.name));
        for (url, site, name) in [
            (
                "https://outlook.live.com/mail/0/",
                "outlook.live.com",
                "Outlook",
            ),
            (
                "https://Outlook.Office.com./mail/",
                "outlook.office.com",
                "Outlook",
            ),
            (
                "https://outlook.office365.com/owa/",
                "outlook.office365.com",
                "Outlook",
            ),
            (
                "https://login.live.com/login.srf",
                "login.live.com",
                "Microsoft",
            ),
            (
                "https://login.microsoftonline.com/common/oauth2/authorize",
                "login.microsoftonline.com",
                "Microsoft",
            ),
            (
                "https://account.microsoft.com/account",
                "account.microsoft.com",
                "your Microsoft account",
            ),
        ] {
            assert_eq!(key(url), Some((site.to_owned(), name)), "{url}");
            assert_eq!(
                sign_in_site(url).map(|s| s.provider),
                Some(Provider::Microsoft)
            );
        }
        for url in [
            "http://outlook.live.com/mail/",
            "https://www.microsoft.com/microsoft-365/outlook",
            "https://outlook.live.com.example/",
            "https://signup.live.com/",
        ] {
            assert_eq!(key(url), None, "{url}");
        }
        let none = |_: &str| false;
        let login = "https://login.live.com/login.srf";
        assert!(may_offer(login, Some("me@outlook.com"), none).is_some());
        assert!(may_offer(login, Some(" Me@Hotmail.com "), none).is_some());
        // Not a Microsoft account.
        assert!(may_offer(login, Some("me@gmail.com"), none).is_none());
        assert!(may_offer(login, None, none).is_none());
        assert!(may_offer(login, Some("me@live.com"), |s| s == "login.live.com").is_none());
        // And Google's sites never take Outlook's.
        assert!(may_offer("https://www.youtube.com/", Some("me@outlook.com"), none).is_none());
    }

    #[test]
    fn microsoft_is_signed_in_by_where_its_pages_go() {
        let me = "me@outlook.com";
        let signed_in = |url: &str| microsoft_signed_in(url, me);
        // Outlook's mail did not go to a sign-in page: signed in.
        for url in [
            "https://outlook.live.com/mail/0/inbox",
            "https://outlook.live.com/calendar/0/view/month",
            "https://outlook.office.com/mail/",
            // Signed out, or on the way: no bar.
            "https://outlook.live.com/owa/logoff.owa",
            "https://login.live.com/logout.srf",
            // A sign-in's later steps.
            "https://login.live.com/ppsecure/post.srf?id=1",
            "https://login.microsoftonline.com/common/login",
            "https://login.microsoftonline.com/common/reprocess?ctx=x",
            // The account's own pages.
            "https://account.microsoft.com/",
            "https://account.microsoft.com/profile/",
            // Unreadable.
            "not a url",
            "http://login.live.com/login.srf",
        ] {
            assert!(signed_in(url), "{url}");
        }
        for url in [
            "https://outlook.live.com/",
            "https://outlook.live.com/owa/",
            "https://login.live.com/login.srf?wa=wsignin1.0&wreply=https%3A%2F%2Foutlook.live.com",
            "https://login.live.com/oauth20_authorize.srf?client_id=1",
            "https://login.live.com/",
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize?client_id=1",
            "https://login.microsoftonline.com/contoso.example/oauth2/authorize",
            "https://login.microsoftonline.com/common/saml2",
            "https://account.microsoft.com/account?lang=en-us",
            // Another address's sign-in.
            "https://login.live.com/login.srf?login_hint=you%40outlook.com",
        ] {
            assert!(!signed_in(url), "{url}");
        }
        // Already a sign-in for the address.
        assert!(signed_in(
            "https://login.live.com/login.srf?login_hint=ME%40outlook.com"
        ));
        assert!(signed_in(
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize?username=me%40outlook.com"
        ));
    }

    #[test]
    fn microsofts_sign_in_takes_the_address_as_its_hint() {
        let site = |url: &str| microsoft_site(url).unwrap();
        let me = " me+x@outlook.com ";
        let url = "https://login.live.com/login.srf?wa=wsignin1.0&wreply=https%3A%2F%2Fa&login_hint=old#top";
        assert_eq!(
            sign_in_url_for(&site(url), url, me),
            "https://login.live.com/login.srf?wa=wsignin1.0&wreply=https%3A%2F%2Fa\
             &login_hint=me%2Bx%40outlook.com#top"
        );
        let url = "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
        assert_eq!(
            sign_in_url_for(&site(url), url, me),
            format!("{url}?login_hint=me%2Bx%40outlook.com")
        );
        // Outlook's mail, as a new user's sign-in.
        let url = "https://outlook.live.com/owa/";
        assert_eq!(
            sign_in_url_for(&site(url), url, "me@outlook.com"),
            crate::modes::sign_in_url("me@outlook.com")
        );
        let url = "https://outlook.office.com/";
        assert_eq!(
            sign_in_url_for(&site(url), url, "me@outlook.com"),
            "https://outlook.office.com/mail/?login_hint=me%40outlook.com"
        );
        let url = "https://account.microsoft.com/account";
        assert_eq!(
            sign_in_url_for(&site(url), url, "me@outlook.com"),
            "https://login.live.com/login.srf?login_hint=me%40outlook.com"
        );
        // The hint is the address it offers: no bar after the click.
        let url = "https://login.live.com/login.srf?wa=wsignin1.0";
        let next = sign_in_url_for(&site(url), url, "me@outlook.com");
        assert!(microsoft_signed_in(&next, "me@outlook.com"));
    }

    #[gpui::test]
    fn the_bar_offers_microsoft_sign_in_from_the_address(cx: &mut gpui::TestAppContext) {
        let login = "https://login.live.com/login.srf?wa=wsignin1.0";
        let page =
            cx.new(|cx| BrowserPage::new(login.into(), String::new(), 100, "/tmp".into(), cx));
        page.update(cx, |page, cx| {
            // A Google address is not offered at Microsoft.
            page.set_user_email(Some("me@gmail.com".into()), cx);
            page.sign_in_follow_address(login, cx);
            assert_eq!(page.sign_in_offer_for_test(), None);
            // An Outlook one is, with no cookies to read first.
            page.set_user_email(Some("me@outlook.com".into()), cx);
            page.sign_in_follow_address(login, cx);
            assert_eq!(
                page.sign_in_offer_for_test(),
                Some(("login.live.com".into(), "me@outlook.com".into()))
            );
            // Sign in: the page again, with the address as its hint.
            page.sign_in_accepted(cx);
            assert_eq!(page.sign_in_offer_for_test(), None);
            assert_eq!(page.url, format!("{login}&login_hint=me%40outlook.com"));
            let url = page.url.clone();
            page.sign_in_follow_address(&url, cx);
            assert_eq!(
                page.sign_in_offer_for_test(),
                None,
                "already for the address"
            );
            // Outlook's mail is signed in.
            page.sign_in_follow_address("https://outlook.live.com/mail/0/", cx);
            assert_eq!(page.sign_in_offer_for_test(), None);
            // Not now keeps the site away for this user, not another site.
            page.sign_in_follow_address("https://outlook.live.com/owa/", cx);
            assert_eq!(
                page.sign_in_offer_for_test().map(|o| o.0),
                Some("outlook.live.com".into())
            );
            page.sign_in_declined(cx);
            page.sign_in_follow_address("https://outlook.live.com/owa/", cx);
            assert_eq!(page.sign_in_offer_for_test(), None, "not now, this run");
            page.sign_in_follow_address(login, cx);
            assert!(page.sign_in_offer_for_test().is_some(), "another site");
        });
    }
}
