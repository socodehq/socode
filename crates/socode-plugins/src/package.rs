//! Store packages: a plugin tree as one `.tar.zst`
//! (docs/native/plugins/marketplace.md §5.2).
//!
//! The content hash is what is trusted; a package is only how the tree
//! travels. Packing is still reproducible (files in hash order, fixed
//! owners and times), so CI can compare two builds byte by byte. Unpacking
//! treats the archive as hostile: it runs before the hash can be checked.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use crate::contributions::check_relative_path;
use crate::hash::{self, MAX_FILES, MAX_TREE_BYTES};
use crate::{Error, Manifest, Result};

/// Largest package downloaded: the tree's own limit plus tar's overhead, for
/// a tree that does not compress. Native binaries travel as `artifacts`.
pub const MAX_PACKAGE_BYTES: u64 = MAX_TREE_BYTES + 4 * 1024 * 1024;
/// Largest archive read out of the compressed stream.
const MAX_ARCHIVE_BYTES: u64 = MAX_PACKAGE_BYTES;
/// Bounds what a hostile stream makes the decoder allocate (128 MiB).
const MAX_WINDOW_LOG: u32 = 27;
const LEVEL: i32 = 19;

fn bad(message: impl std::fmt::Display) -> Error {
    Error::new("package_invalid", format!("the package {message}"))
}

/// Packs the plugin at `root`, without its release assets.
pub fn pack(root: &Path, manifest: &Manifest) -> Result<Vec<u8>> {
    let artifacts = manifest.artifact_paths();
    let binaries = hash::binary_paths(manifest);
    let mut files = hash::list_files(root, &binaries)?;
    files.retain(|file| !artifacts.contains(file.path.as_str()));
    let total: u64 = files.iter().map(|file| file.size).sum();
    if total > MAX_TREE_BYTES {
        return Err(Error::new(
            "plugin_too_large",
            format!(
                "a store package holds at most {} MiB; ship native binaries as artifacts",
                MAX_TREE_BYTES >> 20
            ),
        ));
    }
    let mut archive = tar::Builder::new(Vec::new());
    for file in &files {
        let path = root.join(&file.path);
        let bytes = std::fs::read(&path).map_err(|e| Error::io(path.display(), e))?;
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(bytes.len() as u64);
        let program = binaries.contains(&file.path.as_str());
        header.set_mode(if program { 0o755 } else { 0o644 });
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        archive
            .append_data(&mut header, &file.path, bytes.as_slice())
            .map_err(|e| Error::io(path.display(), e))?;
    }
    let archive = archive.into_inner().map_err(|e| Error::io("package", e))?;
    zstd::bulk::compress(&archive, LEVEL).map_err(|e| Error::io("package", e))
}

/// Unpacks a package into `to`, a folder that must not exist yet. Only
/// regular files with plain relative paths are written, within the plugin
/// limits; anything else refuses the whole package.
pub fn unpack(package: &[u8], to: &Path) -> Result<()> {
    if package.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(bad("is too large"));
    }
    std::fs::create_dir_all(to.parent().unwrap_or(to)).map_err(|e| Error::io(to.display(), e))?;
    std::fs::create_dir(to).map_err(|e| Error::io(to.display(), e))?;
    let result = unpack_into(package, to);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(to);
    }
    result
}

fn unpack_into(package: &[u8], to: &Path) -> Result<()> {
    let mut decoder =
        zstd::stream::read::Decoder::with_buffer(package).map_err(|e| bad(format!("{e}")))?;
    decoder
        .window_log_max(MAX_WINDOW_LOG)
        .map_err(|e| bad(format!("{e}")))?;
    // The cap is on what comes out, so a small bomb stops here.
    let mut archive = tar::Archive::new(decoder.take(MAX_ARCHIVE_BYTES));
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    let entries = archive
        .entries()
        .map_err(|e| bad(format!("cannot be read: {e}")))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| bad(format!("cannot be read: {e}")))?;
        if entry.header().entry_type() != tar::EntryType::Regular {
            return Err(bad("holds something other than files"));
        }
        let path = String::from_utf8(entry.path_bytes().into_owned())
            .map_err(|_| bad("has a file name that is not UTF-8"))?;
        check_relative_path(&path).map_err(|e| bad(format!("has a bad path: {}", e.message)))?;
        if !seen.insert(path.to_lowercase()) {
            return Err(bad(format!("holds \"{path}\" twice")));
        }
        if seen.len() > MAX_FILES {
            return Err(bad(format!("has more than {MAX_FILES} files")));
        }
        let size = entry.header().size().map_err(|e| bad(format!("{e}")))?;
        total = total.saturating_add(size);
        if total > MAX_TREE_BYTES {
            return Err(bad(format!(
                "unpacks to more than {} MiB",
                MAX_TREE_BYTES >> 20
            )));
        }
        #[cfg(unix)]
        let program = entry.header().mode().is_ok_and(|mode| mode & 0o111 != 0);
        let target = to.join(&path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent.display(), e))?;
        }
        let mut file =
            std::fs::File::create_new(&target).map_err(|e| Error::io(target.display(), e))?;
        let written = std::io::copy(&mut entry, &mut file)
            .map_err(|e| bad(format!("cannot be read: {e}")))?;
        if written != size {
            return Err(bad("ends early"));
        }
        #[cfg(unix)]
        if program {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o755))
                .map_err(|e| Error::io(target.display(), e))?;
        }
    }
    if seen.is_empty() {
        return Err(bad("is empty"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin() -> (tempfile::TempDir, Manifest) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("themes")).unwrap();
        std::fs::write(dir.path().join("themes/a.json"), "{}").unwrap();
        let json = r#"{"manifestVersion":1,"id":"a","name":"A","version":"1.0.0",
          "engines":{"socode":">=0.1.0"},"execution":"data",
          "contributes":{"themes":[{"id":"a","title":"A","path":"themes/a.json"}]}}"#;
        std::fs::write(dir.path().join("socode-plugin.json"), json).unwrap();
        (dir, Manifest::parse(json).unwrap())
    }

    /// A package with one entry built by hand.
    fn hostile(kind: tar::EntryType, path: &str, link: Option<&str>) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        // Written raw: the builder refuses the paths under test.
        header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
        header.set_entry_type(kind);
        header.set_size(0);
        header.set_mode(0o644);
        if let Some(link) = link {
            header.set_link_name(link).unwrap();
        }
        header.set_cksum();
        let mut archive = tar::Builder::new(Vec::new());
        archive.append(&header, std::io::empty()).unwrap();
        zstd::bulk::compress(&archive.into_inner().unwrap(), 1).unwrap()
    }

    #[test]
    fn a_package_round_trips_with_the_same_hash() {
        let (dir, manifest) = plugin();
        let package = pack(dir.path(), &manifest).unwrap();
        assert_eq!(package, pack(dir.path(), &manifest).unwrap());
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("tree");
        unpack(&package, &to).unwrap();
        assert_eq!(
            hash::plugin_hash(dir.path(), &manifest).unwrap(),
            hash::plugin_hash(&to, &manifest).unwrap()
        );
    }

    #[test]
    fn a_package_preserves_program_and_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let target = crate::manifest::current_target();
        let program = if cfg!(windows) {
            "bin/tool.exe"
        } else {
            "bin/tool"
        };
        let json = format!(
            r#"{{"manifestVersion":1,"id":"tool","name":"Tool","version":"1.0.0",
               "engines":{{"socode":">=0.1.0"}},"execution":"native","pluginApi":1,
               "main":{{"{target}":"{program}"}},
               "contributes":{{"commands":[{{"id":"go","title":"Go"}}]}}}}"#
        );
        let manifest = Manifest::parse(&json).unwrap();
        manifest.validate().unwrap();
        std::fs::write(dir.path().join("socode-plugin.json"), &json).unwrap();
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join(program), b"native worker").unwrap();
        std::fs::write(dir.path().join("docs/message.txt"), b"message").unwrap();

        let package = pack(dir.path(), &manifest).unwrap();
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("tree");
        unpack(&package, &to).unwrap();
        assert_eq!(std::fs::read(to.join(program)).unwrap(), b"native worker");
        assert_eq!(
            std::fs::read(to.join("docs/message.txt")).unwrap(),
            b"message"
        );
        assert_eq!(
            hash::plugin_hash(dir.path(), &manifest).unwrap(),
            hash::plugin_hash(&to, &manifest).unwrap()
        );

        let program_permissions = std::fs::metadata(to.join(program)).unwrap().permissions();
        let regular_permissions = std::fs::metadata(to.join("docs/message.txt"))
            .unwrap()
            .permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(program_permissions.mode() & 0o777, 0o755);
            assert_eq!(regular_permissions.mode() & 0o111, 0);
        }
        #[cfg(windows)]
        {
            assert!(!program_permissions.readonly());
            assert!(!regular_permissions.readonly());
        }
    }

    #[test]
    fn hostile_entries_refuse_the_package_and_leave_nothing() {
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("tree");
        for package in [
            hostile(tar::EntryType::Regular, "../escape", None),
            hostile(tar::EntryType::Regular, "/etc/escape", None),
            hostile(tar::EntryType::Regular, "a/../../escape", None),
            hostile(tar::EntryType::Symlink, "link", Some("/etc/passwd")),
            hostile(tar::EntryType::Link, "link", Some("socode-plugin.json")),
            hostile(tar::EntryType::Fifo, "pipe", None),
            b"not a package".to_vec(),
            zstd::bulk::compress(&[0u8; 1024], 1).unwrap(),
        ] {
            assert_eq!(unpack(&package, &to).unwrap_err().code, "package_invalid");
            assert!(!to.exists());
        }
        assert!(!out.path().join("escape").exists());
    }

    #[test]
    fn a_small_package_cannot_unpack_past_the_limit() {
        let mut header = tar::Header::new_gnu();
        header.set_path("big").unwrap();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(0o644);
        let size = MAX_TREE_BYTES + 1;
        header.set_size(size);
        header.set_cksum();
        let mut archive = tar::Builder::new(Vec::new());
        archive
            .append(&header, std::io::repeat(0).take(size))
            .unwrap();
        let bomb = zstd::bulk::compress(&archive.into_inner().unwrap(), 1).unwrap();
        assert!(bomb.len() < 100 * 1024);
        let out = tempfile::tempdir().unwrap();
        let error = unpack(&bomb, &out.path().join("tree")).unwrap_err();
        assert!(error.message.contains("more than 50 MiB"), "{error}");
    }

    #[test]
    fn unpacking_never_writes_into_an_existing_folder() {
        let (dir, manifest) = plugin();
        let package = pack(dir.path(), &manifest).unwrap();
        assert!(unpack(&package, dir.path()).is_err());
        assert!(dir.path().join("socode-plugin.json").exists());
    }
}
