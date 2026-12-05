//! Machine-local platform execution root (`<INSTRUKT_HOME>/platform/`).
//!
//! Enforces leaf-inclusive symlink confinement under `INSTRUKT_HOME` and
//! owner-only `0700` permissions so platform standing procedures execute
//! without requiring a local `instrukt` development checkout.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use instrukt_core::fsx;
use instrukt_core::home::Home;

/// Checks `<INSTRUKT_HOME>/platform/` read-only with leaf-inclusive symlink
/// confinement. Returns `Ok(None)` when absent, `Ok(Some(path))` when present
/// and a regular directory, or `Err` when symlinked, unconfined, or not a
/// directory.
pub(crate) fn check_platform_dir(home: &Home) -> Result<Option<PathBuf>, String> {
    let confined = fsx::confined(home.root(), Path::new("platform"))
        .map_err(|error| format!("platform execution root is unconfined: {error}"))?;
    match std::fs::symlink_metadata(&confined) {
        Ok(meta) if meta.file_type().is_symlink() => Err(format!(
            "platform execution root {} is a symbolic link",
            confined.display()
        )),
        Ok(meta) if meta.is_dir() => Ok(Some(home.platform_dir())),
        Ok(_) => Err(format!(
            "platform execution root {} is not a directory",
            confined.display()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "cannot inspect platform execution root {}: {error}",
            confined.display()
        )),
    }
}

/// Ensures `<INSTRUKT_HOME>/platform/` exists as a `0700` directory strictly
/// confined under `INSTRUKT_HOME`, failing visibly if it is a symbolic link or
/// non-directory.
pub(crate) fn ensure_platform_dir(home: &Home) -> Result<PathBuf, String> {
    let confined = fsx::confined(home.root(), Path::new("platform"))
        .map_err(|error| format!("platform execution root is unconfined: {error}"))?;
    match std::fs::symlink_metadata(&confined) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(format!(
                "platform execution root {} is a symbolic link",
                confined.display()
            ));
        }
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(format!(
                "platform execution root {} is not a directory",
                confined.display()
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fsx::create_dir_all(&confined).map_err(|err| {
                format!(
                    "cannot create platform execution root {}: {err}",
                    confined.display()
                )
            })?;
        }
        Err(error) => {
            return Err(format!(
                "cannot inspect platform execution root {}: {error}",
                confined.display()
            ));
        }
    }
    fsx::set_permissions(&confined, std::fs::Permissions::from_mode(0o700)).map_err(|err| {
        format!(
            "cannot restrict platform execution root {} to mode 0700: {err}",
            confined.display()
        )
    })?;
    Ok(home.platform_dir())
}

/// Verifies (when `check`) or creates/secures (`0700`) the machine-local
/// platform execution root for `instrukt install`.
pub(crate) fn prepare_platform_dir(home: &Home, check: bool) -> Result<(), String> {
    if check {
        match check_platform_dir(home)? {
            Some(_) => Ok(()),
            None => Err("platform execution root is absent; run `instrukt install`".to_owned()),
        }
    } else {
        ensure_platform_dir(home).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_platform_dir_creates_0700_and_refuses_symlinks_or_files() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root()).unwrap();
        assert_eq!(check_platform_dir(&home).unwrap(), None);

        let created = ensure_platform_dir(&home).unwrap();
        assert_eq!(created, home.platform_dir());
        let mode = std::fs::symlink_metadata(&created)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        assert_eq!(check_platform_dir(&home).unwrap(), Some(created.clone()));

        // Symlink in place of platform/ is refused.
        std::fs::remove_dir(&created).unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, &created).unwrap();
        assert!(check_platform_dir(&home).is_err());
        assert!(ensure_platform_dir(&home).is_err());

        // Regular file in place of platform/ is refused.
        std::fs::remove_file(&created).unwrap();
        std::fs::write(&created, b"not a dir").unwrap();
        assert!(check_platform_dir(&home).is_err());
        assert!(ensure_platform_dir(&home).is_err());
    }
}
