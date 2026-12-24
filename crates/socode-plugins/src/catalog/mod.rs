//! The signed plugin catalog (docs/native/plugins/marketplace.md §5).
//!
//! - [`signed`]: the envelope and Ed25519 signatures over domain-separated
//!   payload bytes;
//! - [`trust`]: root and catalog keys, expiry and rollback memory;
//! - [`types`]: the payloads (index, plugin entries, featured, kill list),
//!   parsed so one bad entry is skipped, not the file;
//! - [`select`]: which release this SOCode installs;
//! - [`risk`]: the risk badge computed from a manifest;
//! - [`adds`]: what a plugin contributes, in words.
//!
//! No network here: `socode-core` fetches, persists the trust state and
//! hands bytes in.

pub mod adds;
pub mod risk;
pub mod select;
pub mod signed;
pub mod trust;
pub mod types;

pub use adds::{Added, adds};
pub use risk::Risk;
pub use select::{Compatibility, Host, killed, select};
pub use signed::{FileType, PublicKey};
pub use trust::{PINNED_ROOT_KEYS, Root, TrustState, file_identity};
pub use types::{
    CATALOG_VERSION, Collection, Featured, ImageRef, Index, KillList, Parsed, PluginEntry, Release,
    Skipped, Summary,
};
