//! Plugins kept off for this run only (docs/native/plugins/marketplace.md
//! §11.3): a safe start holds all of them, and the culprit finder holds a
//! changing half. Nothing here is stored: the user's switches stay as they
//! are, and the next start has every plugin back.

use std::collections::BTreeSet;
use std::sync::{LazyLock, RwLock};

use crate::plugins::{required_off, Plugin};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Hold {
    #[default]
    None,
    /// A safe start: everything.
    All,
    /// These, and what needs one of them.
    Only(BTreeSet<String>),
}

static HOLD: LazyLock<RwLock<Hold>> = LazyLock::new(Default::default);

/// What this process holds. Plugins follow at their next load.
pub fn set(hold: Hold) {
    *HOLD.write().unwrap_or_else(|e| e.into_inner()) = hold;
}

pub fn current() -> Hold {
    HOLD.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Marks the plugins `hold` keeps off. They count as neither off nor broken.
pub(crate) fn apply(plugins: &mut [Plugin], hold: &Hold) {
    let held = match hold {
        Hold::None => return,
        Hold::All => plugins.iter().map(|p| p.key().to_owned()).collect(),
        Hold::Only(keys) => with_dependents(plugins, keys),
    };
    for plugin in plugins {
        plugin.held = held.contains(plugin.key());
    }
}

fn with_dependents(plugins: &[Plugin], keys: &BTreeSet<String>) -> BTreeSet<String> {
    let mut held = keys.clone();
    held.extend(required_off(plugins, keys));
    held
}

/// The search for the plugin that causes a problem: half of the suspects
/// are held, the user says whether the problem is gone, and the half it
/// must be in is halved again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    /// Who it may be, a plugin before the ones it needs: any first part of
    /// the list can be off while the rest runs.
    suspects: Vec<String>,
    /// How many of them, from the first, are held now.
    held: usize,
    /// The problem was gone with exactly these suspects off.
    seen_gone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Culprit(String),
    /// The problem stays with each of them off.
    NoPlugin,
}

impl Search {
    /// `plugins` are the active ones as (key, the keys it needs). `None`
    /// when there are none to look through.
    pub fn start(plugins: &[(String, Vec<String>)]) -> Option<Search> {
        let mut left: Vec<&(String, Vec<String>)> = plugins.iter().collect();
        let mut suspects = Vec::with_capacity(left.len());
        while !left.is_empty() {
            // One that nothing left needs; active plugins have no cycles.
            let next = (left.iter())
                .position(|(key, _)| !left.iter().any(|(_, needs)| needs.contains(key)))
                .unwrap_or(0);
            suspects.push(left.remove(next).0.clone());
        }
        let held = suspects.len().div_ceil(2);
        (held > 0).then_some(Search {
            suspects,
            held,
            seen_gone: false,
        })
    }

    /// What is off while the user looks.
    pub fn hold(&self) -> Hold {
        Hold::Only(self.suspects[..self.held].iter().cloned().collect())
    }

    pub fn suspects(&self) -> usize {
        self.suspects.len()
    }

    pub fn held(&self) -> usize {
        self.held
    }

    /// The most questions still to answer, this one included.
    pub fn questions_left(&self) -> u32 {
        let halvings = self.suspects.len().next_power_of_two().trailing_zeros();
        // The last suspect is confirmed unless the problem was gone without it.
        halvings + 1
    }

    /// The user looked: whether the problem is gone with [`Self::hold`] off.
    pub fn answer(&mut self, gone: bool) -> Option<Verdict> {
        if gone {
            self.suspects.truncate(self.held);
        } else {
            self.suspects.drain(..self.held);
        }
        self.seen_gone = gone;
        match self.suspects.as_slice() {
            [] => return Some(Verdict::NoPlugin),
            [last] if self.seen_gone => return Some(Verdict::Culprit(last.clone())),
            _ => {}
        }
        self.held = self.suspects.len().div_ceil(2);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugins(list: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
        list.iter()
            .map(|(key, needs)| {
                (
                    (*key).to_owned(),
                    needs.iter().map(|n| (*n).to_owned()).collect(),
                )
            })
            .collect()
    }

    fn held(search: &Search) -> BTreeSet<String> {
        match search.hold() {
            Hold::Only(keys) => keys,
            other => panic!("{other:?}"),
        }
    }

    /// Answers as a user whose problem comes from `culprit` would.
    fn find(all: &[(String, Vec<String>)], culprit: Option<&str>) -> (Verdict, u32) {
        let mut search = Search::start(all).unwrap();
        let most = search.questions_left();
        for asked in 1.. {
            assert!(asked <= most, "{asked} questions, promised {most}");
            let gone = culprit.is_some_and(|key| held(&search).contains(key));
            if let Some(verdict) = search.answer(gone) {
                return (verdict, asked);
            }
        }
        unreachable!()
    }

    #[test]
    fn it_finds_any_plugin_among_any_number() {
        for count in 1..=17 {
            let all: Vec<_> = (0..count).map(|n| (format!("a.p{n}"), vec![])).collect();
            for (key, _) in &all {
                assert_eq!(find(&all, Some(key)).0, Verdict::Culprit(key.clone()));
            }
            assert_eq!(find(&all, None).0, Verdict::NoPlugin);
        }
        assert_eq!(Search::start(&[]), None);
    }

    #[test]
    fn a_plugin_is_never_left_running_without_one_it_needs() {
        let all = plugins(&[
            ("a.base", &[]),
            ("a.middle", &["a.base"]),
            ("a.top", &["a.middle", "a.base"]),
            ("a.other", &[]),
        ]);
        for culprit in ["a.base", "a.middle", "a.top", "a.other"] {
            let mut search = Search::start(&all).unwrap();
            loop {
                let off = held(&search);
                for (key, needs) in &all {
                    // A cleared one may need a suspect; `apply` holds it too.
                    if search.suspects.contains(key) && !off.contains(key) {
                        assert!(needs.iter().all(|n| !off.contains(n)), "{key} in {off:?}");
                    }
                }
                if let Some(verdict) = search.answer(off.contains(culprit)) {
                    assert_eq!(verdict, Verdict::Culprit(culprit.into()));
                    break;
                }
            }
        }
    }
}
