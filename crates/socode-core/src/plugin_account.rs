//! Rating plugins (docs/native/plugins/marketplace.md §8): the GitHub
//! account the user signed in with, the ratings everybody sees and the
//! user's own, and the install receipts a rating must show.
//!
//! Nothing here runs unless the user opens a plugin's page (its ratings are
//! read) or signs in. SOCode never sees a GitHub token: the store's server
//! talks to GitHub and gives this app a session, kept in the keychain.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::plugin_catalog::agent;
use crate::store::Store;

/// The login the user signed in with; the session itself is in the keychain.
const LOGIN: &str = "plugins.account";
/// `plugins.receipt.<key>`: [`Receipt`] as JSON.
const RECEIPTS: &str = "plugins.receipt.";
/// How long a plugin must have been installed before it can be rated.
pub const RATE_AFTER: i64 = 24 * 60 * 60;
pub const MAX_REVIEW: usize = 1000;
const MAX_ANSWER: u64 = 1024 * 1024;

/// Why the server did not do it: a code, and a sentence for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: String,
    pub message: String,
}

impl Failure {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }

    /// The session is over: signing in again is the way on.
    pub fn signed_out(&self) -> bool {
        self.code == "signed_out"
    }
}

pub type Answer<T> = Result<T, Failure>;

/// What the store's download answered with, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub receipt: String,
    pub at: i64,
}

/// Keeps the receipt of an install. One that is there stays: it is older.
pub fn keep_receipt(store: &Store, key: &str, receipt: &str, now: i64) -> Result<(), String> {
    let name = format!("{RECEIPTS}{key}");
    if store.setting(&name)?.is_some() {
        return Ok(());
    }
    let value = Receipt {
        receipt: receipt.to_owned(),
        at: now,
    };
    let text = serde_json::to_string(&value).map_err(|e| e.to_string())?;
    store.save_setting(&name, &text)
}

pub fn receipt(store: &Store, key: &str) -> Option<Receipt> {
    let text = store.setting(&format!("{RECEIPTS}{key}")).ok()??;
    serde_json::from_str(&text).ok()
}

pub fn forget_receipt(store: &Store, key: &str) -> Result<(), String> {
    store.delete_setting(&format!("{RECEIPTS}{key}"))
}

/// Who the user last signed in as.
pub fn login(store: &Store) -> Option<String> {
    store.setting(LOGIN).ok()?.filter(|login| !login.is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignIn {
    device_code: String,
    /// What the user types on GitHub's page.
    pub user_code: String,
    /// Seconds between two calls of [`Client::poll`].
    pub interval: u64,
    pub expires_in: u64,
}

impl SignIn {
    /// GitHub's page for the code. Fixed here: the server cannot send the
    /// user anywhere else.
    pub const URL: &'static str = "https://github.com/login/device";
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnRating {
    pub plugin: String,
    pub stars: u8,
    #[serde(default)]
    pub text: String,
    pub version: String,
    /// `ok`, `held` or `removed`.
    pub state: String,
    #[serde(default)]
    pub text_hidden: bool,
    /// Published from then on (Unix seconds).
    pub counts_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub login: String,
    /// When a new GitHub account may rate; `None` when it may now.
    #[serde(default)]
    pub rate_from: Option<i64>,
    #[serde(default)]
    pub ratings: Vec<OwnRating>,
}

/// One published review.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub id: i64,
    pub login: String,
    pub stars: u8,
    pub text: String,
    pub version: String,
    pub updated_at: i64,
}

/// What everybody sees of a plugin's ratings.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reviews {
    pub average: Option<f64>,
    pub count: u64,
    /// How many gave one star, two stars, …
    pub stars: [u64; 5],
    /// Written, and not counted yet.
    pub pending: u64,
    /// Taken out by the reviewers.
    pub removed: u64,
    pub reviews: Vec<Review>,
    /// [`Client::reviews`]' `before` for the rest.
    pub next: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    /// Not yet; with a longer interval when GitHub asks for one.
    Waiting(Option<u64>),
    SignedIn(Account),
}

/// The store's server, for one data folder.
pub struct Client {
    /// Ends in `/`.
    url: String,
    /// The keychain account of the session.
    item: String,
}

impl Client {
    /// `url` is the catalog's; the session is kept apart by server and by
    /// data folder, so a development build does not sign the app out.
    pub fn new(url: &str, store: &Store) -> Self {
        let host = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        let folder = store
            .data_dir()
            .and_then(|d| Some(d.file_name()?.to_string_lossy().into_owned()))
            .unwrap_or_default();
        Self {
            url: url.to_owned(),
            item: format!("store-session@{host}/{folder}"),
        }
    }

    fn entry(&self) -> Answer<keyring::Entry> {
        crate::credentials::entry(crate::plugin_host::secrets::SERVICE, &self.item)
            .map_err(keychain)
    }

    fn token(&self) -> Answer<String> {
        self.entry()?.get_password().map_err(|error| match error {
            keyring::Error::NoEntry => Failure::new("signed_out", "Sign in with GitHub first."),
            error => keychain(error),
        })
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Answer<(u16, Value)> {
        let url = format!("{}{path}", self.url);
        let mut request = agent(&url, 0)
            .map_err(|e| Failure::new(e.code, e.message))?
            .request(method, &url);
        if let Some(token) = token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        let sent = match body {
            Some(body) => request
                .set("Content-Type", "application/json")
                .send_string(&body.to_string()),
            None => request.call(),
        };
        let (status, response) = match sent {
            Ok(response) => (response.status(), response),
            Err(ureq::Error::Status(status, response)) => (status, response),
            Err(_) => {
                return Err(Failure::new(
                    "offline",
                    "SOCode could not reach the plugin store.",
                ))
            }
        };
        if status == 204 {
            // It has no body. A server that says it is gzip all the same
            // would make reading it an error.
            return Ok((status, Value::Null));
        }
        let mut text = String::new();
        let read = std::io::Read::read_to_string(
            &mut std::io::Read::take(response.into_reader(), MAX_ANSWER),
            &mut text,
        );
        let value: Value = serde_json::from_str(&text).unwrap_or_default();
        if (200..300).contains(&status) && read.is_ok() {
            return Ok((status, value));
        }
        let said = |name: &str| value[name].as_str().filter(|s| s.len() <= 300);
        Err(Failure::new(
            said("error").unwrap_or("failed"),
            said("message").unwrap_or("The plugin store has a problem. Try again later."),
        ))
    }

    /// What everybody sees of `key`'s ratings; from `before` on, older ones.
    pub fn reviews(&self, key: &str, before: Option<i64>) -> Answer<Reviews> {
        let more = before.map_or_else(String::new, |id| format!("?before={id}"));
        read(
            self.call("GET", &format!("ratings/{key}{more}"), None, None)?
                .1,
        )
    }

    pub fn start_sign_in(&self) -> Answer<SignIn> {
        read(self.call("POST", "account/sign-in", None, None)?.1)
    }

    /// Asks whether the user entered the code; keeps the session when they
    /// did.
    pub fn poll(&self, flow: &SignIn) -> Answer<Poll> {
        let body = json!({ "deviceCode": flow.device_code });
        let (status, mut answer) = self.call("POST", "account/sign-in/poll", None, Some(body))?;
        if status == 202 {
            return Ok(Poll::Waiting(answer["interval"].as_u64()));
        }
        let account: Account = read(answer["account"].take())?;
        let token = answer["token"].as_str().unwrap_or_default();
        self.entry()?.set_password(token).map_err(keychain)?;
        Ok(Poll::SignedIn(account))
    }

    pub fn account(&self) -> Answer<Account> {
        read(self.call("GET", "account", Some(&self.token()?), None)?.1)
    }

    /// Ends the session here, and on the server when it can be reached.
    pub fn sign_out(&self) -> Answer<()> {
        if let Ok(token) = self.token() {
            let _ = self.call("DELETE", "account/session", Some(&token), None);
        }
        self.forget_session()
    }

    /// Deletes the account and its ratings on the server, then the session.
    pub fn delete_account(&self) -> Answer<()> {
        self.call("DELETE", "account", Some(&self.token()?), None)?;
        self.forget_session()
    }

    fn forget_session(&self) -> Answer<()> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(keychain(error)),
        }
    }

    pub fn rate(
        &self,
        key: &str,
        stars: u8,
        text: &str,
        version: &str,
        receipt: Option<&str>,
    ) -> Answer<OwnRating> {
        let body = json!({ "stars": stars, "text": text, "version": version, "receipt": receipt });
        let token = self.token()?;
        read(
            self.call("PUT", &format!("ratings/{key}"), Some(&token), Some(body))?
                .1,
        )
    }

    pub fn take_back(&self, key: &str) -> Answer<()> {
        let token = self.token()?;
        self.call("DELETE", &format!("ratings/{key}"), Some(&token), None)?;
        Ok(())
    }

    /// Tells the store's reviewers about a review.
    pub fn report(&self, key: &str, id: i64) -> Answer<()> {
        let token = self.token()?;
        self.call(
            "POST",
            &format!("ratings/{key}/{id}/report"),
            Some(&token),
            None,
        )?;
        Ok(())
    }
}

/// Remembers who is signed in; `None` when nobody is.
pub fn save_login(store: &Store, login: Option<&str>) -> Result<(), String> {
    match login {
        Some(login) => store.save_setting(LOGIN, login),
        None => store.delete_setting(LOGIN),
    }
}

fn read<T: DeserializeOwned>(value: Value) -> Answer<T> {
    serde_json::from_value(value).map_err(|_| {
        Failure::new(
            "failed",
            "The plugin store gave an answer this SOCode cannot read.",
        )
    })
}

fn keychain(error: keyring::Error) -> Failure {
    Failure::new("keychain", format!("The keychain did not answer: {error}"))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A server that gives `answers` one after the other and keeps what it
    /// was asked: the request line, the session and the body.
    fn serve(answers: Vec<(u16, Value)>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for (status, answer) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut ask = line.trim().trim_end_matches(" HTTP/1.1").to_owned();
                let mut length = 0;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    let header = line.trim().to_ascii_lowercase();
                    if header.is_empty() {
                        break;
                    }
                    if let Some(n) = header.strip_prefix("content-length: ") {
                        length = n.parse().unwrap();
                    }
                    if header.starts_with("authorization") {
                        ask.push_str(&format!(" [{}]", line.trim()));
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                ask.push_str(&String::from_utf8(body).unwrap());
                seen.lock().unwrap().push(ask);
                let body = if answer.is_null() {
                    String::new()
                } else {
                    answer.to_string()
                };
                if status == 204 {
                    // As the real server: named gzip, without a body.
                    write!(
                        stream,
                        "HTTP/1.1 204 No Content\r\nContent-Encoding: gzip\r\n\r\n"
                    )
                    .unwrap();
                    continue;
                }
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (url, asked)
    }

    #[test]
    fn signing_in_keeps_a_session_and_rating_uses_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("socode.db")).unwrap();
        let account = json!({ "login": "ada", "rateFrom": null, "ratings": [] });
        let rating = json!({ "plugin": "acme.tool", "stars": 4, "text": "Good", "version": "1.0.0",
            "state": "ok", "textHidden": false, "updatedAt": 5, "countsAt": 9 });
        let (url, asked) = serve(vec![
            (
                200,
                json!({ "deviceCode": "d", "userCode": "ABCD-1234", "interval": 5, "expiresIn": 900 }),
            ),
            (202, json!({ "state": "waiting", "interval": 10 })),
            (200, json!({ "token": "secret", "account": account })),
            (200, rating),
            (
                403,
                json!({ "error": "own_plugin", "message": "You cannot rate it." }),
            ),
            (204, Value::Null),
            (204, Value::Null),
        ]);
        let client = Client::new(&url, &store);
        assert!(client.account().unwrap_err().signed_out());
        let flow = client.start_sign_in().unwrap();
        assert_eq!(flow.user_code, "ABCD-1234");
        assert_eq!(client.poll(&flow), Ok(Poll::Waiting(Some(10))));
        let Ok(Poll::SignedIn(account)) = client.poll(&flow) else {
            panic!("signed in")
        };
        assert_eq!(account.login, "ada");

        let own = client
            .rate("acme.tool", 4, "Good", "1.0.0", Some("r"))
            .unwrap();
        assert_eq!((own.stars, own.counts_at), (4, 9));
        let refused = client.rate("acme.own", 5, "", "1.0.0", None).unwrap_err();
        assert_eq!(refused, Failure::new("own_plugin", "You cannot rate it."));
        client.take_back("acme.tool").unwrap();
        client.sign_out().unwrap();
        assert!(client.token().unwrap_err().signed_out());

        let asked = asked.lock().unwrap();
        assert_eq!(asked[1], r#"POST /account/sign-in/poll{"deviceCode":"d"}"#);
        assert!(asked[3].starts_with("PUT /ratings/acme.tool [Authorization: Bearer secret]{"));
        assert!(asked[3].contains(r#""receipt":"r""#));
        assert_eq!(
            asked[6],
            "DELETE /account/session [Authorization: Bearer secret]"
        );
    }

    #[test]
    fn a_server_that_is_gone_or_talks_nonsense_is_a_sentence() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let (url, _) = serve(vec![(500, Value::Null), (200, json!([1]))]);
        let client = Client::new(&url, &store);
        assert_eq!(client.reviews("a.b", None).unwrap_err().code, "failed");
        assert_eq!(client.reviews("a.b", None).unwrap_err().code, "failed");
        let nobody = Client::new("http://127.0.0.1:9/", &store);
        assert_eq!(nobody.reviews("a.b", None).unwrap_err().code, "offline");
    }

    #[test]
    fn the_first_receipt_stays_until_the_plugin_goes() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        keep_receipt(&store, "a.b", "first", 5).unwrap();
        keep_receipt(&store, "a.b", "update", 9).unwrap();
        let kept = receipt(&store, "a.b").unwrap();
        assert_eq!((kept.receipt.as_str(), kept.at), ("first", 5));
        forget_receipt(&store, "a.b").unwrap();
        assert_eq!(receipt(&store, "a.b"), None);
    }
}
