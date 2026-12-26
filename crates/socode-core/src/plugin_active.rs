//! How many Macs have a store plugin on (docs/native/plugins/marketplace.md
//! §8.3). Once a day the app names the plugins of the built-in store that are
//! on, and nothing else: no install id, no plugin from a folder or from Git,
//! none that is off. Only while the user shares usage counts
//! (docs/native/privacy.md).

use std::path::Path;
use std::time::Duration;

use socode_plugins::consent::State;
use socode_plugins::discovery::Location;
use socode_plugins::lockfile::Source;

use crate::plugins::Plugin;
use crate::store::Store;
use crate::telemetry;

/// The UTC day of the last count.
const SENT: &str = "plugins.activeSent";
/// The server reads no more.
const MAX_KEYS: usize = 100;

/// The plugins to name today, or nothing when today's count is done or the
/// user does not share usage counts. The day is spent by asking, also when
/// sending then fails: a server in trouble gets one request a day, not one
/// every quarter of an hour.
pub fn due(
    store: &Store,
    data_dir: &Path,
    catalog_url: &str,
    plugins: &[Plugin],
    now: i64,
) -> Option<Vec<String>> {
    if !telemetry::counted(data_dir) || !telemetry::sharing(data_dir) {
        return None;
    }
    take_day(store, keys(catalog_url, plugins), now)
}

fn take_day(store: &Store, keys: Vec<String>, now: i64) -> Option<Vec<String>> {
    let day = now.div_euclid(86_400).to_string();
    if keys.is_empty() || store.setting(SENT).ok()?.as_ref() == Some(&day) {
        return None;
    }
    store.save_setting(SENT, &day).ok()?;
    Some(keys)
}

/// The plugins of the catalog at `catalog_url` the user has on. A safe start
/// turns nothing off for good, so it does not change this.
fn keys(catalog_url: &str, plugins: &[Plugin]) -> Vec<String> {
    plugins
        .iter()
        .filter(|plugin| {
            matches!(
                &plugin.discovered.location,
                Location::Installed { source: Source::Catalog { catalog, .. } }
                    if catalog == catalog_url
            )
        })
        .filter(|plugin| {
            plugin.state == State::Approved
                && plugin.discovered.loaded.is_ok()
                && plugin.waiting.is_none()
        })
        .map(|plugin| plugin.key().to_owned())
        .take(MAX_KEYS)
        .collect()
}

/// Sends the count. A failure is nobody's problem.
pub fn send(catalog_url: &str, keys: &[String]) -> Result<(), String> {
    let url = format!("{catalog_url}active");
    crate::plugin_catalog::agent(&url, 0)
        .map_err(|e| e.message)?
        .post(&url)
        .timeout(Duration::from_secs(20))
        .set("Content-Type", "application/json")
        .send_string(&serde_json::json!({ "plugins": keys }).to_string())
        .map(|_| ())
        .map_err(|e| e.to_string())
}
