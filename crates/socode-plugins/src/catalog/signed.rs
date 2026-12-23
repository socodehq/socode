//! The signed envelope every catalog file travels in (marketplace.md §5.1).
//!
//! ```json
//! { "payload": "<base64 of the payload bytes>",
//!   "signatures": [ { "keyId": "<16 hex>", "sig": "<base64 Ed25519>" } ] }
//! ```
//!
//! The payload stays an opaque byte string so a signature never depends on
//! how a JSON library reorders or re-escapes it. Each signature covers
//! `"socode-catalog-v1\0" + type + "\0" + payload`, where `type` is the
//! payload's own `type` field: a signature made for a kill list can then
//! never be replayed as an index, and nothing signed for another purpose
//! with the same key can pass as a catalog file.
//!
//! This module only checks bytes against keys; which keys count, and how
//! many, is `trust`'s business.

use std::collections::BTreeSet;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// Domain separation prefix; a new envelope format gets a new one.
pub const DOMAIN: &[u8] = b"socode-catalog-v1\0";
/// Largest envelope read, before parsing (the index of 20 000 plugins at
/// about 400 bytes each, base64-encoded, fits with room to spare).
pub const MAX_ENVELOPE_BYTES: usize = 8 * 1024 * 1024;
/// More signatures than any root threshold needs; a cap keeps a hostile
/// file from making us run thousands of verifications.
pub const MAX_SIGNATURES: usize = 8;
const KEY_ID_CHARS: usize = 16;

/// What a signed payload is. The name is part of what is signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileType {
    Root,
    Index,
    Plugin,
    Featured,
    #[serde(rename = "killlist")]
    KillList,
}

impl FileType {
    pub fn as_str(self) -> &'static str {
        match self {
            FileType::Root => "root",
            FileType::Index => "index",
            FileType::Plugin => "plugin",
            FileType::Featured => "featured",
            FileType::KillList => "killlist",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            FileType::Root,
            FileType::Index,
            FileType::Plugin,
            FileType::Featured,
            FileType::KillList,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == text)
    }
}

/// An Ed25519 public key (32 bytes).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| Error::invalid("an Ed25519 public key is 32 bytes"))?;
        Ok(Self(bytes))
    }

    /// A key written as standard base64, as in `root.json` and settings.
    pub fn from_base64(text: &str) -> Result<Self> {
        let bytes = BASE64
            .decode(text.trim())
            .map_err(|_| Error::invalid(format!("\"{text}\" is not a base64 public key")))?;
        Self::from_bytes(&bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_base64(&self) -> String {
        BASE64.encode(self.0)
    }

    /// The first 16 hex characters of SHA-256 over the key bytes. Only a
    /// hint for which key to try: verification always uses the full key.
    pub fn key_id(&self) -> String {
        let digest = Sha256::digest(self.0);
        let mut id = String::with_capacity(KEY_ID_CHARS);
        for byte in &digest[..KEY_ID_CHARS / 2] {
            id.push_str(&format!("{byte:02x}"));
        }
        id
    }

    fn verifies(&self, message: &[u8], signature: &[u8]) -> bool {
        UnparsedPublicKey::new(&ED25519, &self.0)
            .verify(message, signature)
            .is_ok()
    }
}

/// One signature in an envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    pub key_id: String,
    pub sig: String,
}

/// The file as served. Unknown fields are ignored: they are not signed, so
/// they can never change what a verified payload says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub payload: String,
    pub signatures: Vec<Signature>,
}

/// An envelope whose payload is decoded but whose signatures are not yet
/// counted against any key.
#[derive(Debug, Clone)]
pub struct Unverified {
    pub payload: Vec<u8>,
    pub kind: FileType,
    signatures: Vec<(String, Vec<u8>)>,
}

/// The fields every signed payload carries, read before the rest so the
/// signature check and the replay checks need no knowledge of the type.
#[derive(Debug, Clone, Deserialize)]
pub struct Header {
    #[serde(rename = "type")]
    pub kind: String,
    pub serial: u64,
    pub expires: String,
}

/// The bytes a signature covers.
pub fn signing_input(kind: FileType, payload: &[u8]) -> Vec<u8> {
    let mut input = Vec::with_capacity(DOMAIN.len() + 10 + payload.len());
    input.extend_from_slice(DOMAIN);
    input.extend_from_slice(kind.as_str().as_bytes());
    input.push(0);
    input.extend_from_slice(payload);
    input
}

/// Reads the payload's header (`type`, `serial`, `expires`).
pub fn header(payload: &[u8]) -> Result<Header> {
    serde_json::from_slice(payload).map_err(|e| Error::invalid(format!("catalog file header: {e}")))
}

/// Decodes an envelope. Malformed signatures are refused, not skipped: a
/// file that carries one was not made by our publish job.
pub fn open(bytes: &[u8]) -> Result<Unverified> {
    if bytes.len() > MAX_ENVELOPE_BYTES {
        return Err(Error::invalid(format!(
            "catalog file is larger than {} MiB",
            MAX_ENVELOPE_BYTES / (1024 * 1024)
        )));
    }
    let envelope: Envelope = serde_json::from_slice(bytes)
        .map_err(|e| Error::invalid(format!("catalog envelope: {e}")))?;
    if envelope.signatures.is_empty() {
        return Err(Error::new(
            "catalog_signature",
            "catalog file is not signed",
        ));
    }
    if envelope.signatures.len() > MAX_SIGNATURES {
        return Err(Error::invalid(format!(
            "catalog file has more than {MAX_SIGNATURES} signatures"
        )));
    }
    let payload = BASE64
        .decode(envelope.payload.as_bytes())
        .map_err(|_| Error::invalid("catalog payload is not base64"))?;
    let kind_text = header(&payload)?.kind;
    let kind = FileType::parse(&kind_text)
        .ok_or_else(|| Error::invalid(format!("unknown catalog file type \"{kind_text}\"")))?;
    let mut signatures = Vec::with_capacity(envelope.signatures.len());
    for signature in envelope.signatures {
        let sig = BASE64
            .decode(signature.sig.as_bytes())
            .map_err(|_| Error::invalid("catalog signature is not base64"))?;
        if sig.len() != 64 || signature.key_id.len() != KEY_ID_CHARS {
            return Err(Error::invalid("malformed catalog signature"));
        }
        signatures.push((signature.key_id, sig));
    }
    Ok(Unverified {
        payload,
        kind,
        signatures,
    })
}

impl Unverified {
    /// The keys among `keys` with a valid signature over this payload, by
    /// key id. A key counts once however many times it signed.
    pub fn signers(&self, keys: &[PublicKey]) -> BTreeSet<String> {
        let input = signing_input(self.kind, &self.payload);
        let mut signed = BTreeSet::new();
        for key in keys {
            let id = key.key_id();
            if signed.contains(&id) {
                continue;
            }
            let valid = self
                .signatures
                .iter()
                .filter(|(key_id, _)| *key_id == id)
                .any(|(_, sig)| key.verifies(&input, sig));
            if valid {
                signed.insert(id);
            }
        }
        signed
    }
}

/// Signs `payload` with each PKCS#8 Ed25519 private key and returns the
/// envelope bytes. For the publish job and tests: the app itself never
/// holds a private key.
pub fn seal(payload: &[u8], private_keys: &[&[u8]]) -> Result<Vec<u8>> {
    let kind_text = header(payload)?.kind;
    let kind = FileType::parse(&kind_text)
        .ok_or_else(|| Error::invalid(format!("unknown catalog file type \"{kind_text}\"")))?;
    let input = signing_input(kind, payload);
    let mut signatures = Vec::with_capacity(private_keys.len());
    for pkcs8 in private_keys {
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8)
            .map_err(|_| Error::invalid("not a PKCS#8 Ed25519 private key"))?;
        let public = PublicKey::from_bytes(pair.public_key().as_ref())?;
        signatures.push(Signature {
            key_id: public.key_id(),
            sig: BASE64.encode(pair.sign(&input).as_ref()),
        });
    }
    let envelope = Envelope {
        payload: BASE64.encode(payload),
        signatures,
    };
    serde_json::to_vec(&envelope).map_err(|e| Error::new("io", e.to_string()))
}

/// A new key pair: the PKCS#8 private key and its public key. For the
/// people who hold root keys and for tests; the app never makes one.
pub fn generate_key() -> Result<(Vec<u8>, PublicKey)> {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
        .map_err(|_| Error::new("io", "the system gave no random bytes"))?;
    let public = public_key_of(pkcs8.as_ref())?;
    Ok((pkcs8.as_ref().to_vec(), public))
}

/// The public key of a PKCS#8 Ed25519 private key.
pub fn public_key_of(pkcs8: &[u8]) -> Result<PublicKey> {
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8)
        .map_err(|_| Error::invalid("not a PKCS#8 Ed25519 private key"))?;
    PublicKey::from_bytes(pair.public_key().as_ref())
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub fn key() -> (Vec<u8>, PublicKey) {
        generate_key().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::key;
    use super::*;

    const INDEX: &[u8] = br#"{"type":"index","serial":1,"expires":"2030-01-01T00:00:00Z"}"#;

    #[test]
    fn good_signature_verifies() {
        let (private, public) = key();
        let file = seal(INDEX, &[&private]).unwrap();
        let opened = open(&file).unwrap();
        assert_eq!(opened.kind, FileType::Index);
        assert_eq!(opened.payload, INDEX);
        assert_eq!(
            opened.signers(std::slice::from_ref(&public)),
            BTreeSet::from([public.key_id()])
        );
        assert_eq!(public.key_id().len(), 16);
        assert_eq!(PublicKey::from_base64(&public.to_base64()).unwrap(), public);
    }

    #[test]
    fn wrong_key_does_not_verify() {
        let (private, _) = key();
        let (_, other) = key();
        let opened = open(&seal(INDEX, &[&private]).unwrap()).unwrap();
        assert!(opened.signers(&[other]).is_empty());
    }

    #[test]
    fn a_key_id_alone_proves_nothing() {
        let (private, public) = key();
        let (other_private, _) = key();
        let mut envelope: Envelope =
            serde_json::from_slice(&seal(INDEX, &[&other_private]).unwrap()).unwrap();
        // A forger copies the trusted key's id onto its own signature.
        envelope.signatures[0].key_id = public.key_id();
        let opened = open(&serde_json::to_vec(&envelope).unwrap()).unwrap();
        assert!(opened.signers(std::slice::from_ref(&public)).is_empty());
        let good = open(&seal(INDEX, &[&private]).unwrap()).unwrap();
        assert_eq!(good.signers(&[public]).len(), 1);
    }

    #[test]
    fn tampered_payload_does_not_verify() {
        let (private, public) = key();
        let mut envelope: Envelope =
            serde_json::from_slice(&seal(INDEX, &[&private]).unwrap()).unwrap();
        envelope.payload =
            BASE64.encode(br#"{"type":"index","serial":2,"expires":"2030-01-01T00:00:00Z"}"#);
        let opened = open(&serde_json::to_vec(&envelope).unwrap()).unwrap();
        assert!(opened.signers(&[public]).is_empty());
    }

    #[test]
    fn signature_is_bound_to_the_type() {
        let (private, public) = key();
        let killlist = br#"{"type":"killlist","serial":1,"expires":"2030-01-01T00:00:00Z"}"#;
        let mut envelope: Envelope =
            serde_json::from_slice(&seal(INDEX, &[&private]).unwrap()).unwrap();
        // The same bytes signed as an index, then relabelled as a kill list.
        let relabelled = String::from_utf8(INDEX.to_vec())
            .unwrap()
            .replace("index", "killlist");
        assert_eq!(relabelled.as_bytes(), killlist);
        envelope.payload = BASE64.encode(killlist);
        let opened = open(&serde_json::to_vec(&envelope).unwrap()).unwrap();
        assert_eq!(opened.kind, FileType::KillList);
        assert!(opened.signers(std::slice::from_ref(&public)).is_empty());
        // And the domain prefix is part of what is signed.
        let input = signing_input(FileType::Index, INDEX);
        assert!(input.starts_with(b"socode-catalog-v1\0index\0"));
    }

    #[test]
    fn limits_and_malformed_envelopes() {
        let (private, _) = key();
        assert!(open(&vec![b' '; MAX_ENVELOPE_BYTES + 1]).is_err());
        let keys: Vec<Vec<u8>> = (0..=MAX_SIGNATURES).map(|_| key().0).collect();
        let refs: Vec<&[u8]> = keys.iter().map(Vec::as_slice).collect();
        assert!(open(&seal(INDEX, &refs).unwrap()).is_err());
        let unsigned = serde_json::to_vec(&Envelope {
            payload: BASE64.encode(INDEX),
            signatures: vec![],
        })
        .unwrap();
        assert_eq!(open(&unsigned).unwrap_err().code, "catalog_signature");
        assert!(open(b"{}").is_err());
        let unknown = br#"{"type":"mystery","serial":1,"expires":"2030-01-01T00:00:00Z"}"#;
        assert!(seal(unknown, &[&private]).is_err());
        assert!(PublicKey::from_base64("AAAA").is_err());
    }
}
