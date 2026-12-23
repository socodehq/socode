//! Keys and `root.json` files (marketplace.md §5.1). Root keys stay with
//! the people who hold them; only `root` reads them, on their machine.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::json;
use socode_plugins::catalog::{PublicKey, Root, signed};
use socode_plugins::lockfile::format_rfc3339;
use socode_plugins::{Error, Result};

const DAY: i64 = 24 * 60 * 60;

/// A new private key (PKCS#8) and its public key.
pub fn new_key() -> Result<(Vec<u8>, PublicKey)> {
    signed::generate_key()
}

/// A private key as one line of text, for a file or a CI secret.
pub fn encode_private(pkcs8: &[u8]) -> String {
    BASE64.encode(pkcs8)
}

pub fn decode_private(text: &str) -> Result<Vec<u8>> {
    let pkcs8 = BASE64
        .decode(text.trim())
        .map_err(|_| Error::invalid("not a private key made by \"socode-catalog keygen\""))?;
    signed::public_key_of(&pkcs8)?;
    Ok(pkcs8)
}

/// What the next root says.
pub struct NewRoot<'a> {
    /// The root it replaces; `None` for the first.
    pub previous: Option<&'a Root>,
    pub root_keys: &'a [PublicKey],
    pub threshold: u32,
    pub catalog_keys: &'a [PublicKey],
    pub root_days: i64,
    pub catalog_days: i64,
    /// Private root keys that sign it: enough of the new ones, and of the
    /// replaced root's.
    pub signers: &'a [Vec<u8>],
    pub now: i64,
}

/// Makes and signs `roots/<serial>.json`, and returns it with its serial.
/// Refuses a root no app would accept.
pub fn make_root(new: &NewRoot<'_>) -> Result<(u64, Vec<u8>)> {
    let serial = new.previous.map_or(1, |root| root.serial + 1);
    let expires = |days: i64| format_rfc3339(new.now + days * DAY);
    let payload = json!({
        "type": "root",
        "serial": serial,
        "expires": expires(new.root_days),
        "threshold": new.threshold,
        "rootKeys": new.root_keys.iter().map(|key| json!({
            "id": key.key_id(),
            "publicKey": key.to_base64(),
        })).collect::<Vec<_>>(),
        "catalogKeys": new.catalog_keys.iter().map(|key| json!({
            "id": key.key_id(),
            "publicKey": key.to_base64(),
            "expires": expires(new.catalog_days),
        })).collect::<Vec<_>>(),
    });
    let payload = serde_json::to_vec(&payload).map_err(|e| Error::new("io", e.to_string()))?;
    let root = Root::parse(&payload)?;
    let signers: Vec<&[u8]> = new.signers.iter().map(Vec::as_slice).collect();
    let file = signed::seal(&payload, &signers)?;
    let opened = signed::open(&file)?;
    let enough = |by: &Root| opened.signers(&by.root_public_keys()).len() >= by.threshold as usize;
    if !enough(&root) {
        return Err(Error::new(
            "catalog_signature",
            format!("{} of the new root keys must sign it", root.threshold),
        ));
    }
    if let Some(previous) = new.previous
        && !enough(previous)
    {
        return Err(Error::new(
            "catalog_signature",
            format!(
                "{} of the keys of root {} must sign it too",
                previous.threshold, previous.serial
            ),
        ));
    }
    Ok((serial, file))
}
