//! Collie was called Rune Rex. These shims keep settings, folders, and links
//! made under the old name working.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// Read a `COLLIE_*` variable, or its Rune Rex name (`RUNE_REX_*`) when the
/// new one is unset.
pub fn var_os(name: &str) -> Option<OsString> {
    std::env::var_os(name).or_else(|| std::env::var_os(old_name(name)?))
}

fn old_name(name: &str) -> Option<String> {
    Some(format!("RUNE_REX_{}", name.strip_prefix("COLLIE_")?))
}

/// [`var_os`] for a variable that must be valid Unicode.
pub fn var(name: &str) -> Option<String> {
    var_os(name)?.into_string().ok()
}

/// Settings such as Command preferences: Application Support on a Mac,
/// `LOCALAPPDATA` on Windows, `XDG_CONFIG_HOME` elsewhere.
pub fn config_root() -> Option<PathBuf> {
    #[cfg(all(target_os = "android", feature = "android-client"))]
    if let Some(root) = crate::android_ssh::private_directory() {
        return Some(root.join("config"));
    }
    let (old, new) = if cfg!(target_os = "macos") {
        let support = home()?.join("Library/Application Support");
        (support.join("Rune Rex"), support.join("Collie"))
    } else if cfg!(windows) {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        (local.join("Rune Rex"), local.join("Collie"))
    } else {
        let config =
            absolute_var("XDG_CONFIG_HOME").or_else(|| home().map(|home| home.join(".config")))?;
        (config.join("rune-rex"), config.join("collie"))
    };
    Some(migrated(&old, new))
}

/// Local records such as the usage journal: Application Support on a Mac,
/// `XDG_STATE_HOME` elsewhere.
pub fn state_root() -> Option<PathBuf> {
    #[cfg(all(target_os = "android", feature = "android-client"))]
    if let Some(root) = crate::android_ssh::private_directory() {
        return Some(root.join("state"));
    }
    if cfg!(target_os = "macos") {
        return config_root();
    }
    let state =
        absolute_var("XDG_STATE_HOME").or_else(|| home().map(|home| home.join(".local/state")))?;
    Some(migrated(&state.join("rune-rex"), state.join("collie")))
}

/// Move `old` to `new` once, then leave a link at `old` so a Rune Rex build
/// that is still open keeps writing to the same folder. A failed move leaves
/// both alone: `new` is then created fresh, as for a first launch.
pub fn migrated(old: &Path, new: PathBuf) -> PathBuf {
    let real_dir = |path: &Path| path.symlink_metadata().is_ok_and(|meta| meta.is_dir());
    if !new.exists() && real_dir(old) {
        let _ = std::fs::rename(old, &new);
    }
    #[cfg(unix)]
    if new.is_dir()
        && old.symlink_metadata().is_err()
        && let Some(name) = new.file_name()
    {
        let _ = std::os::unix::fs::symlink(name, old);
    }
    new
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn absolute_var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("collie-legacy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn collie_variables_fall_back_to_their_rune_rex_names() {
        assert_eq!(
            old_name("COLLIE_SOCKET").as_deref(),
            Some("RUNE_REX_SOCKET")
        );
        assert_eq!(
            old_name("COLLIE_HQ_TOKEN_FILE").as_deref(),
            Some("RUNE_REX_HQ_TOKEN_FILE")
        );
        assert_eq!(old_name("HOME"), None);
    }

    #[test]
    fn moves_the_old_folder_once_and_links_it() {
        let root = scratch("move");
        let old = root.join("Rune Rex");
        std::fs::create_dir_all(old.join("profiles/work")).unwrap();
        std::fs::write(old.join("command.json"), "{}").unwrap();
        let new = migrated(&old, root.join("Collie"));
        assert_eq!(
            std::fs::read_to_string(new.join("command.json")).unwrap(),
            "{}"
        );
        assert!(new.join("profiles/work").is_dir());
        #[cfg(unix)]
        assert_eq!(std::fs::read_link(&old).unwrap(), Path::new("Collie"));
        std::fs::write(old.join("written-through-link"), "x").unwrap();
        assert!(new.join("written-through-link").is_file());
        // Running again changes nothing.
        assert_eq!(migrated(&old, new.clone()), new);
        assert!(new.join("command.json").is_file());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn keeps_an_existing_new_folder() {
        let root = scratch("keep");
        let old = root.join("rune-rex");
        let new = root.join("collie");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(old.join("stale"), "").unwrap();
        assert_eq!(migrated(&old, new.clone()), new);
        assert!(
            old.join("stale").is_file(),
            "an old folder beside a new one is left alone"
        );
        assert!(!new.join("stale").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
