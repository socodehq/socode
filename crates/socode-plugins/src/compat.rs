//! Which SOCode a plugin really needs (docs/native/plugins/marketplace.md §12.1).
//!
//! Every manifest field, capability, contribution point, host method, event,
//! hook and UI component has a `since` version in its table. The highest one
//! a plugin uses is the oldest SOCode it can work on, and `engines.socode`
//! may not claim an older one.

use std::collections::BTreeSet;

use crate::capabilities::{HOST_SETTINGS_SINCE, REASON_SINCE};
use crate::contributions::{PANEL_AREAS_SINCE, Point};
use crate::manifest::{Manifest, field_since};
use crate::version::Version;
use crate::{Error, Result, hooks, host_api, ui};

/// One thing a plugin uses and the SOCode version that first has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    pub since: Version,
    /// What it is, for messages: "host method `agents.usage`".
    pub what: String,
}

fn requirement(since: &str, what: String) -> Option<Requirement> {
    // The tables' versions are checked by tests; a bad one is skipped
    // rather than failing a plugin for SOCode's mistake.
    Version::parse(since)
        .ok()
        .map(|since| Requirement { since, what })
}

/// Everything the plugin uses, each with its `since`: the manifest's
/// top-level fields, capabilities and their reasons, contribution points,
/// events and hooks it subscribes to, and the host methods and UI
/// components given (from a script bundle's static pass or a native smoke
/// test's recorded calls). Names no table knows are left out; validation
/// reports them.
pub fn requirements(
    manifest: &Manifest,
    used_methods: &BTreeSet<String>,
    used_components: &BTreeSet<String>,
) -> Vec<Requirement> {
    let mut reqs = Vec::new();
    // The keys the manifest has, as it serializes (absent and empty
    // optional fields are skipped).
    if let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(manifest) {
        for key in fields.keys() {
            if let Some(since) = field_since(key) {
                reqs.extend(requirement(since, format!("manifest field `{key}`")));
            }
        }
    }
    for capability in &manifest.capabilities {
        let kind = capability.kind;
        reqs.extend(requirement(
            kind.since(),
            format!("capability `{}`", kind.name()),
        ));
    }
    if manifest.capabilities.iter().any(|c| c.reason.is_some()) {
        reqs.extend(requirement(REASON_SINCE, "capability reason".to_owned()));
    }
    if manifest
        .capabilities
        .iter()
        .any(|c| !c.host_settings.is_empty())
    {
        reqs.extend(requirement(
            HOST_SETTINGS_SINCE,
            "capability `hostSettings`".to_owned(),
        ));
    }
    let contributes = &manifest.contributes;
    for &point in Point::ALL {
        if contributes.count(point) > 0 {
            let policy = point.policy();
            reqs.extend(requirement(
                policy.since,
                format!("contribution `{}`", policy.key),
            ));
        }
    }
    if contributes.panels.iter().any(|p| !p.areas.is_empty()) {
        reqs.extend(requirement(PANEL_AREAS_SINCE, "panel `areas`".to_owned()));
    }
    for event in &contributes.events {
        if let Some(since) = host_api::event_since(&event.on) {
            reqs.extend(requirement(since, format!("event `{}`", event.on)));
        }
    }
    for hook in &contributes.hooks {
        if let Some(since) = hooks::since(&hook.on) {
            reqs.extend(requirement(since, format!("hook `{}`", hook.on)));
        }
    }
    for name in used_methods {
        if let Some(method) = host_api::find(name) {
            reqs.extend(requirement(method.since, format!("host method `{name}`")));
        }
    }
    for name in used_components {
        if let Some(component) = ui::catalog::find(name) {
            reqs.extend(requirement(
                component.since,
                format!("UI component `{name}`"),
            ));
        }
    }
    reqs
}

/// The requirement with the highest `since` (the first of equals), `None`
/// when there are none.
pub fn minimum(reqs: &[Requirement]) -> Option<&Requirement> {
    reqs.iter()
        .fold(None, |best: Option<&Requirement>, req| match best {
            Some(best) if best.since >= req.since => Some(best),
            _ => Some(req),
        })
}

/// Fails when `engines.socode` names an older SOCode than the plugin uses:
/// "uses host method `agents.usage`, added in SOCode 0.1.16; set
/// engines.socode to ">=0.1.16"".
pub fn check_engine(
    manifest: &Manifest,
    used_methods: &BTreeSet<String>,
    used_components: &BTreeSet<String>,
) -> Result<()> {
    let declared = manifest.engine()?.minimum;
    let reqs = requirements(manifest, used_methods, used_components);
    match minimum(&reqs) {
        Some(req) if declared < req.since => Err(Error::invalid(format!(
            "uses {}, added in SOCode {}; set engines.socode to \">={}\"",
            req.what, req.since, req.since
        ))),
        _ => Ok(()),
    }
}

/// The host methods a script bundle may call, found by a static pass: every
/// `<namespace>.<method>` in the text that names a method of
/// `host_api::METHODS` and is not part of a longer name, whatever comes
/// before it (`socode.agents.usage(`, `.agents.usage(`, `"agents.usage"`).
///
/// It is conservative: a name in a comment or a string that is never
/// called is counted too, which only raises the plugin's minimum SOCode.
/// A name built at run time (`host.call("agents." + verb)`) is not seen.
pub fn scan_script_methods(bundle: &str) -> BTreeSet<String> {
    let bytes = bundle.as_bytes();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    host_api::METHODS
        .iter()
        .filter(|method| {
            bundle.match_indices(method.name).any(|(at, name)| {
                let end = at + name.len();
                let before_ok = at == 0 || !ident(bytes[at - 1]);
                let after_ok = end == bytes.len() || !ident(bytes[end]);
                before_ok && after_ok
            })
        })
        .map(|method| method.name.to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::Kind;
    use crate::contributions::EVENTS;

    /// The release after the newest tag when the tables were derived;
    /// raise it with each release.
    const NEXT_RELEASE: &str = "0.1.30";

    fn manifest(engine: &str, capabilities: &str, contributes: &str) -> Manifest {
        Manifest::parse(&format!(
            r#"{{"manifestVersion":1,"id":"p","name":"P","version":"1.0.0",
            "engines":{{"socode":"{engine}"}},"execution":"script","pluginApi":1,
            "main":"main.js","capabilities":[{capabilities}],"contributes":{{{contributes}}}}}"#
        ))
        .unwrap()
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn every_since_parses_and_is_not_after_the_next_release() {
        let next = Version::parse(NEXT_RELEASE).unwrap();
        let mut all: Vec<(String, &str)> = Vec::new();
        all.extend(
            host_api::METHODS
                .iter()
                .map(|m| (format!("method {}", m.name), m.since)),
        );
        all.extend(
            Kind::ALL
                .iter()
                .map(|k| (format!("capability {}", k.name()), k.since())),
        );
        all.extend(Point::ALL.iter().map(|p| {
            let policy = p.policy();
            (format!("point {}", policy.key), policy.since)
        }));
        for event in EVENTS {
            let since = host_api::event_since(event).expect(event);
            all.push((format!("event {event}"), since));
        }
        for hook in crate::contributions::HOOKS {
            let since = hooks::since(hook).expect(hook);
            all.push((format!("hook {hook}"), since));
        }
        all.extend(
            ui::catalog::all()
                .iter()
                .map(|c| (format!("component {}", c.name), c.since)),
        );
        all.extend(
            crate::manifest::FIELD_SINCE
                .iter()
                .map(|(f, s)| (format!("field {f}"), *s)),
        );
        all.push(("capability reason".to_owned(), REASON_SINCE));
        all.push(("host settings".to_owned(), HOST_SETTINGS_SINCE));
        all.push(("panel areas".to_owned(), PANEL_AREAS_SINCE));
        for (what, since) in all {
            let version = Version::parse(since).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(version <= next, "{what}: {since} is after {NEXT_RELEASE}");
            assert!(version.pre.is_none(), "{what}: {since}");
        }
    }

    #[test]
    fn a_panel_names_the_places_it_can_go() {
        let with = |areas: &str| {
            let panels = format!(
                r#""panels":[{{"id":"b","title":"B","icon":"web","area":"right","areas":{areas}}}]"#
            );
            manifest(">=0.1.29", "", &panels)
        };
        let m = with(r#"["dock","right"]"#);
        use crate::contributions::PanelArea::{Dock, Right};
        assert_eq!(m.contributes.panels[0].places(), [Right, Dock]);
        let tier = crate::tier::Tier::Script;
        m.contributes.validate(tier).unwrap();
        let error = check_engine(&m, &set(&[]), &set(&[])).unwrap_err();
        assert!(error.to_string().contains("0.1.30"), "{error}");
        for wrong in [r#"["dock"]"#, r#"["right","right"]"#] {
            assert!(with(wrong).contributes.validate(tier).is_err(), "{wrong}");
        }
    }

    #[test]
    fn requirements_cover_what_the_plugin_uses() {
        let m = manifest(
            ">=0.1.0",
            r#"{"kind":"agent:control","reason":"Stops conversations."},{"kind":"storage:own"}"#,
            r#""commands":[{"id":"go","title":"Go"}],
               "buttons":[{"id":"b","title":"B","command":"go","place":"editor.context"}],
               "events":[{"on":"worktree.created"}],
               "hooks":[{"on":"agent.launch.before"}]"#,
        );
        let reqs = requirements(
            &m,
            &set(&["agents.usage", "storage.get", "made.up"]),
            &set(&["AgentView", "Stack", "MadeUp"]),
        );
        let find = |what: &str| {
            reqs.iter()
                .find(|r| r.what == what)
                .unwrap_or_else(|| panic!("{what} in {reqs:?}"))
                .since
                .to_string()
        };
        assert_eq!(find("manifest field `manifestVersion`"), "0.1.0");
        assert_eq!(find("capability `agent:control`"), "0.1.16");
        assert_eq!(find("capability `storage:own`"), "0.1.0");
        assert_eq!(find("capability reason"), "0.1.22");
        assert_eq!(find("contribution `commands`"), "0.1.0");
        assert_eq!(find("contribution `buttons`"), "0.1.16");
        assert_eq!(find("event `worktree.created`"), "0.1.16");
        assert_eq!(find("hook `agent.launch.before`"), "0.1.16");
        assert_eq!(find("host method `agents.usage`"), "0.1.16");
        assert_eq!(find("host method `storage.get`"), "0.1.0");
        assert_eq!(find("UI component `AgentView`"), "0.1.16");
        assert_eq!(find("UI component `Stack`"), "0.1.0");
        assert!(!reqs.iter().any(|r| r.what.contains("made.up")));
        assert!(!reqs.iter().any(|r| r.what.contains("MadeUp")));
        // Absent fields are not requirements.
        assert!(!reqs.iter().any(|r| r.what == "manifest field `requires`"));
        assert!(!reqs.iter().any(|r| r.what == "contribution `themes`"));

        let min = minimum(&reqs).unwrap();
        assert_eq!(min.what, "capability reason");
        assert_eq!(min.since.to_string(), "0.1.22");
        assert!(minimum(&[]).is_none());
    }

    #[test]
    fn minimum_keeps_the_first_of_equals() {
        let req = |since: &str, what: &str| Requirement {
            since: Version::parse(since).unwrap(),
            what: what.to_owned(),
        };
        let reqs = [
            req("0.1.0", "a"),
            req("0.1.16", "b"),
            req("0.1.16", "c"),
            req("0.1.2", "d"),
        ];
        assert_eq!(minimum(&reqs).unwrap().what, "b");
    }

    #[test]
    fn check_engine_names_what_needs_a_newer_socode() {
        let m = manifest(">=0.1.0", r#"{"kind":"agent:read"}"#, "");
        let err = check_engine(&m, &set(&["agents.usage"]), &BTreeSet::new()).unwrap_err();
        assert_eq!(err.code, "plugin_invalid");
        assert_eq!(
            err.message,
            "uses host method `agents.usage`, added in SOCode 0.1.16; set engines.socode to \">=0.1.16\""
        );
        assert!(check_engine(&m, &set(&["agents.sessions"]), &BTreeSet::new()).is_ok());

        let raised = manifest(">=0.1.16", r#"{"kind":"agent:read"}"#, "");
        assert!(check_engine(&raised, &set(&["agents.usage"]), &BTreeSet::new()).is_ok());

        let reason = manifest(
            ">=0.1.16",
            r#"{"kind":"storage:own","reason":"Keeps your drafts."}"#,
            "",
        );
        assert_eq!(
            check_engine(&reason, &BTreeSet::new(), &BTreeSet::new())
                .unwrap_err()
                .message,
            "uses capability reason, added in SOCode 0.1.22; set engines.socode to \">=0.1.22\""
        );

        let view = manifest(">=0.1.0", "", "");
        assert_eq!(
            check_engine(&view, &BTreeSet::new(), &set(&["AgentView"]))
                .unwrap_err()
                .message,
            "uses UI component `AgentView`, added in SOCode 0.1.16; set engines.socode to \">=0.1.16\""
        );
        let hook = manifest(
            ">=0.1.0",
            r#"{"kind":"agent:hooks"}"#,
            r#""hooks":[{"on":"worktree.create.before"}]"#,
        );
        assert_eq!(
            check_engine(&hook, &BTreeSet::new(), &BTreeSet::new())
                .unwrap_err()
                .message,
            "uses hook `worktree.create.before`, added in SOCode 0.1.16; set engines.socode to \">=0.1.16\""
        );
    }

    #[test]
    fn the_script_scan_finds_called_methods() {
        let bundle = r#"
            const u = await socode.agents.usage({ session });
            api.agents.limits();
            host.call("db.query", { sql });
            host.call('app.theme.set', {});
            x.fs.readTextual();      // not a method: a longer name
            myagents.stop();         // not a method: a longer namespace
            storage.get"#;
        assert_eq!(
            scan_script_methods(bundle),
            set(&[
                "agents.limits",
                "agents.usage",
                "app.theme.set",
                "db.query",
                "storage.get",
            ])
        );
        assert!(scan_script_methods("").is_empty());
        // Over-reporting: a name in a comment counts too.
        assert_eq!(scan_script_methods("// TODO: git.diff"), set(&["git.diff"]));
    }
}
