//! What the store knows of ratings (marketplace.md §8): who is signed in,
//! what others wrote, and what the user may do about a plugin now. Ratings
//! are read when somebody opens them, never before.

use std::collections::BTreeMap;
use std::time::Duration;

use gpui::{App, Task};
use socode_core::plugin_account::{
    self as api, Account, Answer, Client, Failure, OwnRating, Poll, RATE_AFTER, Reviews, SignIn,
};
use socode_core::store::Store as Database;

use super::state::{self, Done, Store, now, source};
use crate::runtime::locked;

/// One plugin's ratings, as last read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Page {
    /// The version that was installed when this was read; another one now
    /// may have brought a receipt.
    installed: Option<String>,
    pub loading: bool,
    pub reviews: Option<Reviews>,
    pub error: Option<String>,
    /// When this install's receipt was given.
    pub receipt: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Flow {
    #[default]
    Idle,
    Starting,
    /// The user enters this code on GitHub.
    Code(String),
}

#[derive(Default)]
pub(crate) struct People {
    /// Who is signed in, also while their ratings are not here yet.
    pub login: Option<String>,
    pub account: Option<Account>,
    pub pages: BTreeMap<String, Page>,
    pub flow: Flow,
    /// Something is being written.
    pub sending: bool,
    /// Why the last sign-in, rating or report did not happen.
    pub problem: Option<String>,
    /// The sign-in in progress; dropping it ends it.
    waiting: Option<Task<()>>,
}

/// What a plugin's page offers about rating it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Turn {
    /// Only what is installed can be rated.
    Install,
    /// Installed without the store's receipt.
    NoReceipt,
    /// From then on.
    Wait(i64),
    /// The GitHub account is too new until then.
    NewAccount(i64),
    Rate,
    Own(OwnRating),
}

impl People {
    pub(super) fn turn(&self, key: &str, installed: bool, now: i64) -> Turn {
        let account = self.account.as_ref();
        let own = account.and_then(|a| a.ratings.iter().find(|r| r.plugin == key));
        if let Some(own) = own {
            return Turn::Own(own.clone());
        }
        if !installed {
            return Turn::Install;
        }
        let Some(receipt) = self.pages.get(key).and_then(|p| p.receipt) else {
            return Turn::NoReceipt;
        };
        if receipt + RATE_AFTER > now {
            return Turn::Wait(receipt + RATE_AFTER);
        }
        match account.and_then(|a| a.rate_from) {
            Some(from) if from > now => Turn::NewAccount(from),
            _ => Turn::Rate,
        }
    }

    fn keep(&mut self, rating: OwnRating) {
        if let Some(account) = &mut self.account {
            account.ratings.retain(|r| r.plugin != rating.plugin);
            account.ratings.push(rating);
        }
    }
}

fn people(cx: &mut App) -> &mut People {
    &mut cx.global_mut::<Store>().people
}

/// Runs `work` with the store's server off the main thread. `None` when this
/// build has no store.
fn ask<R: Send + 'static>(
    cx: &App,
    work: impl FnOnce(&Client, &crate::runtime::Database) -> Answer<R> + Send + 'static,
) -> Option<Task<Answer<R>>> {
    let (source, database) = (source()?, crate::plugins::store(cx)?);
    Some(cx.background_executor().spawn(async move {
        let client = Client::new(&source.url, &*locked(&database).map_err(broken)?);
        work(&client, &database)
    }))
}

/// [`ask`], then `then` on the main thread.
fn send<R: Send + 'static>(
    cx: &mut App,
    work: impl FnOnce(&Client, &crate::runtime::Database) -> Answer<R> + Send + 'static,
    then: impl FnOnce(Answer<R>, &mut App) + 'static,
) -> bool {
    let Some(task) = ask(cx, work) else {
        return false;
    };
    cx.spawn(async move |cx| {
        let answer = task.await;
        cx.update(|cx| {
            then(answer, cx);
            cx.refresh_windows();
        });
    })
    .detach();
    true
}

fn broken(message: String) -> Failure {
    Failure {
        code: "failed".into(),
        message,
    }
}

fn with_store<R>(
    database: &crate::runtime::Database,
    work: impl FnOnce(&Database) -> Result<R, String>,
) -> Answer<R> {
    work(&*locked(database).map_err(broken)?).map_err(broken)
}

/// Whether `failure` says that nobody is signed in any more; then this
/// forgets who was.
fn ended(failure: &Failure, cx: &mut App) -> bool {
    if failure.signed_out() {
        let people = people(cx);
        (people.login, people.account) = (None, None);
        send(
            cx,
            |_, db| with_store(db, |s| api::save_login(s, None)),
            |_, _| {},
        );
    }
    failure.signed_out()
}

fn installed_version(key: &str, cx: &App) -> Option<String> {
    Some(state::installed(key, cx)?.manifest()?.version.clone())
}

/// Reads `key`'s ratings, its receipt and the user's own ratings. Does
/// nothing while they are here or on their way.
pub(super) fn open(key: &str, cx: &mut App) {
    let installed = installed_version(key, cx);
    // Reading must not go through `people`: that draws the screen again.
    let Some(known) = cx.try_global::<Store>().map(|s| &s.people) else {
        return;
    };
    if (known.pages.get(key)).is_some_and(|p| p.loading || p.installed == installed) {
        return;
    }
    let account = known.login.is_some() && known.account.is_none();
    let wanted = key.to_owned();
    let key = key.to_owned();
    let started = send(
        cx,
        {
            let key = key.clone();
            move |client, db| {
                let receipt = with_store(db, |s| Ok(api::receipt(s, &wanted)))?;
                let account = account.then(|| client.account());
                Ok((receipt, account, client.reviews(&key, None)))
            }
        },
        {
            let key = key.clone();
            move |answer, cx| {
                let page = |cx: &mut App, change: &dyn Fn(&mut Page)| {
                    let page = people_page(cx, &key);
                    page.loading = false;
                    change(page);
                };
                let (receipt, account, reviews) = match answer {
                    Ok(answer) => answer,
                    Err(failure) => {
                        return page(cx, &|p| p.error = Some(failure.message.clone()));
                    }
                };
                match account {
                    Some(Ok(account)) => people(cx).account = Some(account),
                    Some(Err(failure)) => {
                        ended(&failure, cx);
                    }
                    None => {}
                }
                page(cx, &|p| {
                    p.receipt = receipt.as_ref().map(|r| r.at);
                    match &reviews {
                        Ok(reviews) => p.reviews = Some(reviews.clone()),
                        Err(failure) => p.error = Some(failure.message.clone()),
                    }
                });
            }
        },
    );
    let page = people_page(cx, &key);
    page.installed = installed;
    page.loading = started;
    page.error = None;
}

fn people_page<'a>(cx: &'a mut App, key: &str) -> &'a mut Page {
    people(cx).pages.entry(key.to_owned()).or_default()
}

/// Reads them again the next time they are drawn.
pub(super) fn retry(key: &str, cx: &mut App) {
    people(cx).pages.remove(key);
    cx.refresh_windows();
}

/// The next reviews of `key`.
pub(super) fn more(key: &str, cx: &mut App) {
    let page = people_page(cx, key);
    let Some(before) = page.reviews.as_ref().and_then(|r| r.next) else {
        return;
    };
    if std::mem::replace(&mut page.loading, true) {
        return;
    }
    let (wanted, key) = (key.to_owned(), key.to_owned());
    send(
        cx,
        move |client, _| client.reviews(&wanted, Some(before)),
        move |answer, cx| {
            let page = people_page(cx, &key);
            page.loading = false;
            match (answer, &mut page.reviews) {
                (Ok(next), Some(reviews)) => {
                    reviews.reviews.extend(next.reviews);
                    reviews.next = next.next;
                    page.error = None;
                }
                (Err(failure), _) => page.error = Some(failure.message),
                _ => {}
            }
        },
    );
}

/// Asks GitHub for a code, then waits until the user entered it.
pub(super) fn sign_in(cx: &mut App) {
    if people(cx).flow != Flow::Idle {
        return;
    }
    people(cx).problem = None;
    let Some(start) = ask(cx, |client, _| client.start_sign_in()) else {
        people(cx).problem = Some("This build of SOCode has no plugin store.".into());
        return;
    };
    let task = cx.spawn(async move |cx| {
        let result = match start.await {
            Ok(flow) => wait(flow, cx).await,
            Err(failure) => Err(failure),
        };
        cx.update(|cx| {
            let people = people(cx);
            people.flow = Flow::Idle;
            match result {
                Ok(account) => {
                    people.login = Some(account.login.clone());
                    people.account = Some(account);
                }
                Err(failure) => people.problem = Some(failure.message),
            }
            cx.refresh_windows();
        });
    });
    let people = people(cx);
    people.flow = Flow::Starting;
    people.waiting = Some(task);
    cx.refresh_windows();
}

async fn wait(flow: SignIn, cx: &mut gpui::AsyncApp) -> Answer<Account> {
    cx.update(|cx| {
        people(cx).flow = Flow::Code(flow.user_code.clone());
        cx.refresh_windows();
    });
    let mut interval = flow.interval.max(5);
    let mut left = flow.expires_in;
    while left > interval {
        cx.background_executor()
            .timer(Duration::from_secs(interval))
            .await;
        left -= interval;
        let asked = flow.clone();
        let poll = cx.update(|cx| {
            ask(cx, move |client, db| {
                let answer = client.poll(&asked)?;
                if let Poll::SignedIn(account) = &answer {
                    with_store(db, |s| api::save_login(s, Some(&account.login)))?;
                }
                Ok(answer)
            })
        });
        let Some(poll) = poll else {
            break;
        };
        match poll.await {
            Ok(Poll::SignedIn(account)) => return Ok(account),
            Ok(Poll::Waiting(slower)) => interval = slower.unwrap_or(interval).max(interval),
            // The connection may be back by the next time.
            Err(failure) if matches!(&*failure.code, "offline" | "github_unavailable") => {}
            Err(failure) => return Err(failure),
        }
    }
    Err(broken("The code is no longer valid. Start again.".into()))
}

/// Ends a sign-in in progress and clears what the last action said.
pub(super) fn leave(cx: &mut App) {
    if !cx.has_global::<Store>() {
        return;
    }
    let people = people(cx);
    people.waiting = None;
    people.flow = Flow::Idle;
    people.problem = None;
}

/// Sends something the user wrote: `then` keeps the answer, `said` is what
/// the screen says once it is done.
fn write<R: Send + 'static>(
    cx: &mut App,
    said: String,
    work: impl FnOnce(&Client, &crate::runtime::Database) -> Answer<R> + Send + 'static,
    then: impl FnOnce(R, &mut App) + 'static,
) {
    if people(cx).sending {
        return;
    }
    let started = send(cx, work, move |answer, cx| {
        people(cx).sending = false;
        match answer {
            Ok(value) => {
                then(value, cx);
                people(cx).problem = None;
                cx.global_mut::<Store>().done = Some(Done { text: said });
            }
            Err(failure) => {
                ended(&failure, cx);
                people(cx).problem = Some(failure.message);
            }
        }
    });
    let people = people(cx);
    people.sending = started;
    people.problem = None;
}

/// Writes or changes the user's rating of the installed `key`.
pub(super) fn rate(key: String, stars: u8, text: String, version: String, cx: &mut App) {
    write(
        cx,
        "Your rating is saved".into(),
        move |client, db| {
            let receipt = with_store(db, |s| Ok(api::receipt(s, &key)))?;
            let receipt = receipt.as_ref().map(|r| r.receipt.as_str());
            client.rate(&key, stars, &text, &version, receipt)
        },
        |rating, cx| people(cx).keep(rating),
    );
}

pub(super) fn take_back(key: String, cx: &mut App) {
    let gone = key.clone();
    write(
        cx,
        "Your rating is gone".into(),
        move |client, _| client.take_back(&key),
        move |(), cx| {
            if let Some(account) = &mut people(cx).account {
                account.ratings.retain(|r| r.plugin != gone);
            }
        },
    );
}

pub(super) fn report(key: String, id: i64, cx: &mut App) {
    write(
        cx,
        "Thank you, the reviewers will read it".into(),
        move |client, _| client.report(&key, id),
        |(), _| {},
    );
}

/// Signs out of this SOCode; with `delete`, deletes the account and its
/// ratings first.
pub(super) fn sign_out(delete: bool, cx: &mut App) {
    let said = if delete {
        "Your account and ratings are deleted"
    } else {
        "You are signed out"
    };
    write(
        cx,
        said.into(),
        move |client, db| {
            if delete {
                client.delete_account()?;
            } else {
                client.sign_out()?;
            }
            with_store(db, |s| api::save_login(s, None))
        },
        |(), cx| {
            let people = people(cx);
            (people.login, people.account) = (None, None);
        },
    );
}

/// Whether `key` can be rated at this moment.
pub(super) fn turn(key: &str, cx: &App) -> Turn {
    let installed = state::installed(key, cx).is_some();
    (cx.global::<Store>().people).turn(key, installed, now())
}
