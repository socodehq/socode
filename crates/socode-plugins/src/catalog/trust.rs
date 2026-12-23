//! Which catalog files to believe (marketplace.md §5.1): a TUF-style chain
//! small enough to run by hand.
//!
//! - Root keys (offline) sign `root.json`, which names the root keys, how
//!   many of them must sign (`threshold`) and the catalog keys.
//! - Catalog keys sign every other file.
//! - Every signed payload has a `serial` that only grows and an `expires`.
//!   A file past its `expires` is refused (a mirror cannot freeze us on an
//!   old catalog forever) and so is a serial lower than one already seen for
//!   the same file (a mirror cannot roll us back to an older one).
//!
//! The memory of what was seen lives in [`TrustState`], which `socode-core`
//! persists per catalog. Time is a parameter so every rule is testable.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::signed::{self, FileType, PublicKey, Unverified};
use crate::lockfile::parse_rfc3339;
use crate::{Error, Result};

/// The official catalog's root keys, standard base64. Empty until the
/// offline keys exist; private catalogs and tests pass their own keys to
/// [`TrustState::bootstrap`].
pub const PINNED_ROOT_KEYS: &[&str] = &[];

const MAX_KEYS: usize = 16;

/// The parsed keys of [`PINNED_ROOT_KEYS`].
pub fn pinned_root_keys() -> Result<Vec<PublicKey>> {
    PINNED_ROOT_KEYS
        .iter()
        .map(|key| PublicKey::from_base64(key))
        .collect()
}

/// `root.json`'s payload. Unknown fields are ignored like on every catalog
/// payload (a newer root may say more); they are signed, so ignoring them
/// changes nothing an attacker controls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Root {
    #[serde(rename = "type")]
    pub kind: String,
    pub serial: u64,
    pub expires: String,
    pub threshold: u32,
    pub root_keys: Vec<RootKey>,
    pub catalog_keys: Vec<CatalogKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootKey {
    pub id: String,
    pub public_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogKey {
    pub id: String,
    pub public_key: String,
    pub expires: String,
}

impl Root {
    pub fn parse(payload: &[u8]) -> Result<Self> {
        let root: Root = serde_json::from_slice(payload)
            .map_err(|e| Error::invalid(format!("root.json: {e}")))?;
        if root.kind != FileType::Root.as_str() {
            return Err(Error::invalid("root.json is not a root file"));
        }
        parse_rfc3339(&root.expires)?;
        if root.root_keys.is_empty() || root.root_keys.len() > MAX_KEYS {
            return Err(Error::invalid(format!(
                "root.json must name 1–{MAX_KEYS} root keys"
            )));
        }
        if root.catalog_keys.len() > MAX_KEYS {
            return Err(Error::invalid(format!(
                "root.json names more than {MAX_KEYS} catalog keys"
            )));
        }
        if root.threshold == 0 || root.threshold as usize > root.root_keys.len() {
            return Err(Error::invalid(
                "root.json threshold must be at least 1 and at most the number of root keys",
            ));
        }
        // The id is a public function of the key; a mismatch means a
        // hand-edited or confused file.
        for (id, key) in root
            .root_keys
            .iter()
            .map(|k| (&k.id, &k.public_key))
            .chain(root.catalog_keys.iter().map(|k| (&k.id, &k.public_key)))
        {
            if PublicKey::from_base64(key)?.key_id() != *id {
                return Err(Error::invalid(format!(
                    "root.json key id {id} does not match its key"
                )));
            }
        }
        for key in &root.catalog_keys {
            parse_rfc3339(&key.expires)?;
        }
        let distinct: BTreeSet<&str> = root.root_keys.iter().map(|k| k.id.as_str()).collect();
        if distinct.len() != root.root_keys.len() {
            return Err(Error::invalid("root.json lists a root key twice"));
        }
        Ok(root)
    }

    pub fn root_public_keys(&self) -> Vec<PublicKey> {
        self.root_keys
            .iter()
            .filter_map(|k| PublicKey::from_base64(&k.public_key).ok())
            .collect()
    }

    /// Catalog keys still valid at `now`.
    pub fn catalog_public_keys(&self, now: i64) -> Vec<PublicKey> {
        self.catalog_keys
            .iter()
            .filter(|k| parse_rfc3339(&k.expires).is_ok_and(|expires| expires > now))
            .filter_map(|k| PublicKey::from_base64(&k.public_key).ok())
            .collect()
    }

    fn has_threshold(&self, file: &Unverified, keys: &[PublicKey]) -> bool {
        file.signers(keys).len() >= self.threshold as usize
    }
}

/// The last serial seen for one file identity, and a hash of the payload
/// that carried it so the same serial with other bytes is caught.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Seen {
    pub serial: u64,
    pub sha256: String,
}

/// What one catalog's client trusts and has seen; persisted by the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustState {
    pub root: Root,
    /// SHA-256 of the trusted root's payload bytes, so fetching the same
    /// root again is a no-op and a same-serial different root is refused.
    pub root_sha256: String,
    /// By file identity (`index`, `featured`, `killlist`, `plugin:<key>`).
    #[serde(default)]
    pub seen: BTreeMap<String, Seen>,
}

/// A verified payload, before it is recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub kind: FileType,
    pub serial: u64,
    pub payload: Vec<u8>,
    sha256: String,
}

/// The identity a file's serial is remembered under.
pub fn file_identity(kind: FileType, key: Option<&str>) -> String {
    match key {
        Some(key) => format!("{}:{key}", kind.as_str()),
        None => kind.as_str().to_owned(),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn refused(message: impl Into<String>) -> Error {
    Error::new("catalog_signature", message)
}

impl TrustState {
    /// Trusts a first `root.json` because `pinned` keys (built into the app,
    /// or the `rootKey` of a private catalog) signed it: at least the root's
    /// threshold of the pinned keys and of its own root keys.
    ///
    /// Expiry is not checked here or in [`Self::update_root`], so a fresh
    /// app can walk an old chain of roots (`roots/<serial>.json`) to the
    /// current one; [`Self::verify`] refuses every file while the trusted
    /// root has expired.
    pub fn bootstrap(root_file: &[u8], pinned: &[PublicKey]) -> Result<Self> {
        let file = signed::open(root_file)?;
        if file.kind != FileType::Root {
            return Err(Error::invalid("expected a root.json"));
        }
        let root = Root::parse(&file.payload)?;
        if !root.has_threshold(&file, pinned) {
            return Err(refused("root.json is not signed by the pinned root keys"));
        }
        if !root.has_threshold(&file, &root.root_public_keys()) {
            return Err(refused("root.json is not signed by its own root keys"));
        }
        Ok(Self {
            root,
            root_sha256: sha256_hex(&file.payload),
            seen: BTreeMap::new(),
        })
    }

    /// Moves to a newer root. It must be signed by the current root's
    /// threshold of current root keys (so a stolen catalog key or a new key
    /// alone cannot rotate) and by its own threshold of its own root keys
    /// (so the new holders really hold their keys). The serial must grow;
    /// the same root again is accepted and changes nothing.
    pub fn update_root(&mut self, root_file: &[u8]) -> Result<()> {
        let file = signed::open(root_file)?;
        if file.kind != FileType::Root {
            return Err(Error::invalid("expected a root.json"));
        }
        let sha256 = sha256_hex(&file.payload);
        let root = Root::parse(&file.payload)?;
        if root.serial == self.root.serial && sha256 == self.root_sha256 {
            return Ok(());
        }
        if root.serial <= self.root.serial {
            return Err(Error::new(
                "catalog_rollback",
                format!(
                    "root.json serial {} is not newer than {}",
                    root.serial, self.root.serial
                ),
            ));
        }
        if !self
            .root
            .has_threshold(&file, &self.root.root_public_keys())
        {
            return Err(refused(
                "the new root.json is not signed by the current root keys",
            ));
        }
        if !root.has_threshold(&file, &root.root_public_keys()) {
            return Err(refused(
                "the new root.json is not signed by its own root keys",
            ));
        }
        self.root = root;
        self.root_sha256 = sha256;
        Ok(())
    }

    /// Checks a non-root file without recording it: the trusted root is
    /// unexpired, the file has the `expected` type, an unexpired catalog
    /// key signed it, it has not expired, and its serial is not older than
    /// the last one seen for `identity`.
    pub fn verify(
        &self,
        identity: &str,
        bytes: &[u8],
        expected: FileType,
        now: i64,
    ) -> Result<Verified> {
        if expected == FileType::Root {
            return Err(Error::invalid(
                "root.json goes through bootstrap or update_root",
            ));
        }
        if parse_rfc3339(&self.root.expires)? <= now {
            return Err(Error::new(
                "catalog_expired",
                "the catalog's root.json has expired; it needs a new one",
            ));
        }
        let file = signed::open(bytes)?;
        if file.kind != expected {
            return Err(Error::invalid(format!(
                "expected a {} file, got {}",
                expected.as_str(),
                file.kind.as_str()
            )));
        }
        if file.signers(&self.root.catalog_public_keys(now)).is_empty() {
            return Err(refused(format!(
                "{identity} is not signed by a current catalog key"
            )));
        }
        let header = signed::header(&file.payload)?;
        if parse_rfc3339(&header.expires)? <= now {
            return Err(Error::new(
                "catalog_expired",
                format!("{identity} expired at {}", header.expires),
            ));
        }
        let sha256 = sha256_hex(&file.payload);
        if let Some(seen) = self.seen.get(identity) {
            if header.serial < seen.serial {
                return Err(Error::new(
                    "catalog_rollback",
                    format!(
                        "{identity} serial {} is older than {} already seen",
                        header.serial, seen.serial
                    ),
                ));
            }
            if header.serial == seen.serial && sha256 != seen.sha256 {
                return Err(Error::new(
                    "catalog_rollback",
                    format!(
                        "{identity} serial {} was seen with other contents",
                        header.serial
                    ),
                ));
            }
        }
        Ok(Verified {
            kind: file.kind,
            serial: header.serial,
            payload: file.payload,
            sha256,
        })
    }

    /// Remembers a verified file's serial for `identity`.
    pub fn record(&mut self, identity: &str, verified: &Verified) {
        self.seen.insert(
            identity.to_owned(),
            Seen {
                serial: verified.serial,
                sha256: verified.sha256.clone(),
            },
        );
    }

    /// [`Self::verify`], then [`Self::record`]; returns the payload bytes.
    pub fn open(
        &mut self,
        identity: &str,
        bytes: &[u8],
        expected: FileType,
        now: i64,
    ) -> Result<Vec<u8>> {
        let verified = self.verify(identity, bytes, expected, now)?;
        self.record(identity, &verified);
        Ok(verified.payload)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::catalog::signed::testing::key;
    use crate::lockfile::format_rfc3339;

    /// A catalog's keys and a way to sign roots and files with them.
    pub struct Keys {
        pub roots: Vec<(Vec<u8>, PublicKey)>,
        pub catalog: (Vec<u8>, PublicKey),
    }

    impl Keys {
        pub fn new(roots: usize) -> Self {
            Self {
                roots: (0..roots).map(|_| key()).collect(),
                catalog: key(),
            }
        }

        pub fn root_public(&self) -> Vec<PublicKey> {
            self.roots
                .iter()
                .map(|(_, public)| public.clone())
                .collect()
        }

        pub fn root_payload(
            &self,
            serial: u64,
            threshold: u32,
            expires: i64,
            catalog_expires: i64,
        ) -> Vec<u8> {
            let entry = |public: &PublicKey| serde_json::json!({ "id": public.key_id(), "publicKey": public.to_base64() });
            let roots: Vec<_> = self.roots.iter().map(|(_, p)| entry(p)).collect();
            let mut catalog = entry(&self.catalog.1);
            catalog["expires"] = format_rfc3339(catalog_expires).into();
            serde_json::to_vec(&serde_json::json!({
                "type": "root",
                "serial": serial,
                "expires": format_rfc3339(expires),
                "threshold": threshold,
                "rootKeys": roots,
                "catalogKeys": [catalog],
            }))
            .unwrap()
        }

        /// Signs with the root keys at `indexes`.
        pub fn sign_root(&self, payload: &[u8], indexes: &[usize]) -> Vec<u8> {
            let private: Vec<&[u8]> = indexes
                .iter()
                .map(|i| self.roots[*i].0.as_slice())
                .collect();
            signed::seal(payload, &private).unwrap()
        }

        pub fn sign_file(&self, payload: &[u8]) -> Vec<u8> {
            signed::seal(payload, &[&self.catalog.0]).unwrap()
        }

        /// A trust state on a one-key root valid until `far`.
        pub fn state(&self, far: i64) -> TrustState {
            let root = self.sign_root(&self.root_payload(1, 1, far, far), &[0]);
            TrustState::bootstrap(&root, &self.root_public()).unwrap()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::Keys;
    use super::*;
    use crate::lockfile::format_rfc3339;

    const NOW: i64 = 1_800_000_000;
    const FAR: i64 = NOW + 90 * 86_400;

    fn file(kind: &str, serial: u64, expires: i64, extra: &str) -> Vec<u8> {
        format!(
            r#"{{"type":"{kind}","serial":{serial},"expires":"{}"{extra}}}"#,
            format_rfc3339(expires)
        )
        .into_bytes()
    }

    #[test]
    fn verifies_a_file_signed_by_the_catalog_key() {
        let keys = Keys::new(1);
        let mut state = keys.state(FAR);
        let payload = file("index", 3, NOW + 3600, "");
        let opened = state
            .open("index", &keys.sign_file(&payload), FileType::Index, NOW)
            .unwrap();
        assert_eq!(opened, payload);
        assert_eq!(state.seen["index"].serial, 3);
        // The state persists.
        let json = serde_json::to_string(&state).unwrap();
        assert_eq!(serde_json::from_str::<TrustState>(&json).unwrap(), state);
    }

    #[test]
    fn refuses_other_keys_and_root_keys_on_files() {
        let keys = Keys::new(1);
        let state = keys.state(FAR);
        let payload = file("index", 1, NOW + 3600, "");
        let stranger = Keys::new(1);
        let error = state
            .verify("index", &stranger.sign_file(&payload), FileType::Index, NOW)
            .unwrap_err();
        assert_eq!(error.code, "catalog_signature");
        // A root key is not a catalog key.
        let by_root = keys.sign_root(&payload, &[0]);
        assert!(
            state
                .verify("index", &by_root, FileType::Index, NOW)
                .is_err()
        );
    }

    #[test]
    fn refuses_the_wrong_type() {
        let keys = Keys::new(1);
        let state = keys.state(FAR);
        let payload = file("featured", 1, NOW + 3600, "");
        assert!(
            state
                .verify("index", &keys.sign_file(&payload), FileType::Index, NOW)
                .is_err()
        );
    }

    #[test]
    fn refuses_expired_files_and_catalog_keys_and_roots() {
        let keys = Keys::new(1);
        let state = keys.state(FAR);
        let stale = file("index", 1, NOW - 1, "");
        assert_eq!(
            state
                .verify("index", &keys.sign_file(&stale), FileType::Index, NOW)
                .unwrap_err()
                .code,
            "catalog_expired"
        );

        // Catalog key expired, root still valid.
        let root = keys.sign_root(&keys.root_payload(1, 1, FAR, NOW - 1), &[0]);
        let state = TrustState::bootstrap(&root, &keys.root_public()).unwrap();
        let fresh = file("index", 1, NOW + 3600, "");
        assert_eq!(
            state
                .verify("index", &keys.sign_file(&fresh), FileType::Index, NOW)
                .unwrap_err()
                .code,
            "catalog_signature"
        );

        // Root expired: nothing is believed.
        let root = keys.sign_root(&keys.root_payload(1, 1, NOW - 1, FAR), &[0]);
        let state = TrustState::bootstrap(&root, &keys.root_public()).unwrap();
        assert_eq!(
            state
                .verify("index", &keys.sign_file(&fresh), FileType::Index, NOW)
                .unwrap_err()
                .code,
            "catalog_expired"
        );
    }

    #[test]
    fn refuses_rollback_and_same_serial_with_other_bytes() {
        let keys = Keys::new(1);
        let mut state = keys.state(FAR);
        let v5 = keys.sign_file(&file("index", 5, NOW + 3600, ""));
        state.open("index", &v5, FileType::Index, NOW).unwrap();
        let v4 = keys.sign_file(&file("index", 4, NOW + 3600, ""));
        assert_eq!(
            state
                .verify("index", &v4, FileType::Index, NOW)
                .unwrap_err()
                .code,
            "catalog_rollback"
        );
        // The same file again is fine (a refresh with nothing new).
        state.open("index", &v5, FileType::Index, NOW).unwrap();
        let v5_other = keys.sign_file(&file("index", 5, NOW + 3600, r#","plugins":[]"#));
        assert_eq!(
            state
                .verify("index", &v5_other, FileType::Index, NOW)
                .unwrap_err()
                .code,
            "catalog_rollback"
        );
        // Serials are per file: another identity starts fresh.
        let plugin = keys.sign_file(&file("plugin", 1, NOW + 3600, ""));
        state
            .open("plugin:acme.x", &plugin, FileType::Plugin, NOW)
            .unwrap();
        let v6 = keys.sign_file(&file("index", 6, NOW + 3600, ""));
        state.open("index", &v6, FileType::Index, NOW).unwrap();
        assert_eq!(state.seen["index"].serial, 6);
    }

    #[test]
    fn bootstrap_needs_the_pinned_keys_and_its_own_threshold() {
        let keys = Keys::new(3);
        let payload = keys.root_payload(1, 2, FAR, FAR);
        // Two of three sign: accepted.
        let good = keys.sign_root(&payload, &[0, 2]);
        assert!(TrustState::bootstrap(&good, &keys.root_public()).is_ok());
        // One of three: below threshold.
        let one = keys.sign_root(&payload, &[1]);
        assert!(TrustState::bootstrap(&one, &keys.root_public()).is_err());
        // Signed by its own keys, but the app pinned others.
        let other = Keys::new(2);
        assert_eq!(
            TrustState::bootstrap(&good, &other.root_public())
                .unwrap_err()
                .code,
            "catalog_signature"
        );
        // A threshold larger than the key list is malformed.
        let bad = keys.sign_root(&keys.root_payload(1, 4, FAR, FAR), &[0, 1, 2]);
        assert!(TrustState::bootstrap(&bad, &keys.root_public()).is_err());
        // A catalog file is not a root.
        let index = keys.sign_root(&file("index", 1, FAR, ""), &[0, 1]);
        assert!(TrustState::bootstrap(&index, &keys.root_public()).is_err());
    }

    #[test]
    fn root_rotation_needs_old_and_new_keys() {
        let old = Keys::new(2);
        let root = old.sign_root(&old.root_payload(1, 2, FAR, FAR), &[0, 1]);
        let mut state = TrustState::bootstrap(&root, &old.root_public()).unwrap();

        // The next root moves to two new root keys and a new catalog key.
        let new = Keys::new(2);
        let payload = new.root_payload(2, 2, FAR, FAR);
        let sign_both = |old_indexes: &[usize], new_indexes: &[usize]| {
            let mut private: Vec<&[u8]> = old_indexes
                .iter()
                .map(|i| old.roots[*i].0.as_slice())
                .collect();
            private.extend(new_indexes.iter().map(|i| new.roots[*i].0.as_slice()));
            signed::seal(&payload, &private).unwrap()
        };

        // Only the new keys: refused (a stolen set of keys cannot rotate).
        let error = state.update_root(&sign_both(&[], &[0, 1])).unwrap_err();
        assert_eq!(error.code, "catalog_signature");
        // Old threshold met but only one new key: refused.
        assert!(state.update_root(&sign_both(&[0, 1], &[0])).is_err());
        // One old key: below the current threshold.
        assert!(state.update_root(&sign_both(&[1], &[0, 1])).is_err());
        assert_eq!(state.root.serial, 1);

        // Both: accepted.
        let rotated = sign_both(&[0, 1], &[0, 1]);
        state.update_root(&rotated).unwrap();
        assert_eq!(state.root.serial, 2);
        // The same root again changes nothing.
        state.update_root(&rotated).unwrap();

        // Files now need the new catalog key.
        let payload = file("index", 1, NOW + 3600, "");
        assert!(
            state
                .verify("index", &old.sign_file(&payload), FileType::Index, NOW)
                .is_err()
        );
        assert!(
            state
                .verify("index", &new.sign_file(&payload), FileType::Index, NOW)
                .is_ok()
        );

        // An older root, properly signed, is a rollback.
        let back = old.sign_root(&old.root_payload(1, 2, FAR, FAR), &[0, 1]);
        assert_eq!(
            state.update_root(&back).unwrap_err().code,
            "catalog_rollback"
        );
    }

    #[test]
    fn mismatched_key_ids_are_refused() {
        let keys = Keys::new(1);
        let payload = keys.root_payload(1, 1, FAR, FAR);
        let text = String::from_utf8(payload)
            .unwrap()
            .replace(&keys.catalog.1.key_id(), "0000000000000000");
        let root = keys.sign_root(text.as_bytes(), &[0]);
        assert!(TrustState::bootstrap(&root, &keys.root_public()).is_err());
    }

    #[test]
    fn pinned_keys_parse() {
        // Empty until the offline keys exist; must always parse.
        assert_eq!(pinned_root_keys().unwrap().len(), PINNED_ROOT_KEYS.len());
    }
}
