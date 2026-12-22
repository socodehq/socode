//! The prebuilt in-simulator programs, embedded and pinned by SHA-256
//! (task.md "Round 2": open question 14 allowed them as pinned assets).
//!
//! `scripts/build-sim-guest.sh` builds them from `crates/socode-sim-guest/`
//! and writes `assets/sim-guest/SHA256SUMS`; the constants below must match
//! it (a test checks both). The app writes them once into a folder of its
//! own ([`ensure_installed`]), from where `simctl spawn` runs them and
//! `DYLD_INSERT_LIBRARIES` loads the camera dylib: simulator processes see
//! the Mac's file system.

use crate::android::sha256;
use crate::error::{EmulatorError, ErrorCode};
use std::path::{Path, PathBuf};

/// One embedded program.
#[derive(Debug)]
pub struct Asset {
    pub name: &'static str,
    pub bytes: &'static [u8],
    pub sha256: &'static str,
}

/// Accessibility settings (L6).
pub static AX: Asset = Asset {
    name: "socode-sim-ax",
    bytes: include_bytes!("../../../assets/sim-guest/socode-sim-ax"),
    sha256: "aff002c95dbfd51a47b2bd413d4cf0da4f2d26a1164eee3272941d27095313d0",
};

/// iPhone Duo hinge, orientation and buttons (L5).
pub static DUO: Asset = Asset {
    name: "socode-sim-duo",
    bytes: include_bytes!("../../../assets/sim-guest/socode-sim-duo"),
    sha256: "c5e2d5f32a9709bfd3ed6f3ff077bc12eb44300fadb240e5dd4f04e30931a2fa",
};

/// The camera injector (L1).
pub static CAMERA: Asset = Asset {
    name: "libsocode-sim-camera.dylib",
    bytes: include_bytes!("../../../assets/sim-guest/libsocode-sim-camera.dylib"),
    sha256: "e212a85b1d4d9253e0f78b0894f2a5a2609470b9f112f0effaa07543f40e1dc0",
};

pub static ALL: [&Asset; 3] = [&AX, &DUO, &CAMERA];

/// The SHA256SUMS file the build script wrote.
pub const SHA256SUMS: &str = include_str!("../../../assets/sim-guest/SHA256SUMS");

/// Where the programs are written unless `SOCODE_SIM_GUEST_DIR` says
/// otherwise: `<temp>/socode-sim-guest`.
pub fn default_dir() -> PathBuf {
    std::env::var_os("SOCODE_SIM_GUEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("socode-sim-guest"))
}

impl Asset {
    /// Checks the embedded bytes against the pin.
    pub fn verify(&self) -> Result<(), EmulatorError> {
        let actual = sha256::hex_digest(self.bytes);
        if actual != self.sha256 {
            return Err(EmulatorError::new(
                ErrorCode::HelperFailed,
                format!(
                    "The bundled simulator program {} is damaged (SHA-256 {actual}).",
                    self.name
                ),
            ));
        }
        Ok(())
    }

    /// The program's path under `dir`: a folder per hash, so two app
    /// versions never overwrite each other's copy while it runs.
    pub fn path_in(&self, dir: &Path) -> PathBuf {
        dir.join(&self.sha256[..16]).join(self.name)
    }

    /// Writes the program into `dir` when its copy is missing or differs,
    /// executable, and answers its path.
    pub fn ensure_installed_in(&self, dir: &Path) -> Result<PathBuf, EmulatorError> {
        self.verify()?;
        let path = self.path_in(dir);
        if let Ok(bytes) = std::fs::read(&path) {
            if bytes.len() == self.bytes.len() && sha256::hex_digest(&bytes) == self.sha256 {
                return Ok(path);
            }
        }
        let failed = |err: std::io::Error| {
            EmulatorError::new(
                ErrorCode::HelperFailed,
                format!("Could not write {}: {err}.", path.display()),
            )
        };
        let folder = path.parent().expect("a folder per hash");
        std::fs::create_dir_all(folder).map_err(failed)?;
        // Write beside it and rename, so a concurrent reader never sees half
        // a program.
        let temp = folder.join(format!("{}.{}.tmp", self.name, std::process::id()));
        std::fs::write(&temp, self.bytes).map_err(failed)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755))
                .map_err(failed)?;
        }
        std::fs::rename(&temp, &path).map_err(|err| {
            let _ = std::fs::remove_file(&temp);
            failed(err)
        })?;
        Ok(path)
    }

    /// [`Asset::ensure_installed_in`] the [`default_dir`].
    pub fn ensure_installed(&self) -> Result<PathBuf, EmulatorError> {
        self.ensure_installed_in(&default_dir())
    }
}

/// Parses `SHA256SUMS` (`<hex>  <name>` lines).
pub fn parse_sums(text: &str) -> Vec<(&str, &str)> {
    text.lines()
        .filter_map(|line| {
            let (hash, name) = line.trim().split_once(char::is_whitespace)?;
            Some((name.trim().trim_start_matches('*'), hash))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_program_matches_its_pin_and_sha256sums() {
        let sums = parse_sums(SHA256SUMS);
        assert_eq!(sums.len(), ALL.len(), "{SHA256SUMS}");
        for asset in ALL {
            asset.verify().unwrap();
            let listed = sums
                .iter()
                .find(|(name, _)| *name == asset.name)
                .unwrap_or_else(|| panic!("{} missing from SHA256SUMS", asset.name));
            assert_eq!(listed.1, asset.sha256, "{}", asset.name);
        }
    }

    #[test]
    fn every_program_is_an_arm64_mach_o() {
        // MH_MAGIC_64, then CPU_TYPE_ARM64.
        for asset in ALL {
            assert_eq!(
                &asset.bytes[..4],
                &[0xcf, 0xfa, 0xed, 0xfe],
                "{}",
                asset.name
            );
            assert_eq!(&asset.bytes[4..8], &[0x0c, 0, 0, 0x01], "{}", asset.name);
        }
        // MH_EXECUTE (2) for the programs, MH_DYLIB (6) for the injector.
        assert_eq!(AX.bytes[12], 2);
        assert_eq!(DUO.bytes[12], 2);
        assert_eq!(CAMERA.bytes[12], 6);
    }

    #[test]
    fn installing_writes_once_and_repairs_a_damaged_copy() {
        let dir = std::env::temp_dir().join(format!("socode-guest-test-{}", std::process::id()));
        let path = AX.ensure_installed_in(&dir).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), AX.bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        std::fs::write(&path, b"damaged").unwrap();
        assert_eq!(AX.ensure_installed_in(&dir).unwrap(), path);
        assert_eq!(std::fs::read(&path).unwrap(), AX.bytes);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sums_parse() {
        assert_eq!(
            parse_sums("ab  one\ncd *two\n\n"),
            vec![("one", "ab"), ("two", "cd")]
        );
    }
}
