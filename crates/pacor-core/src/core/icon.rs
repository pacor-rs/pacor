//! Resolve a configured platform-native icon file.
//!
//! Windows and macOS each consume exactly one native file: an `.ico` or an
//! `.icns`. Linux has two shapes of its own and resolves them in its backend.
//! Keeping the single-file lookup here makes the extension and missing-file
//! errors agree between every caller and every host.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

/// Resolve a configured platform-native icon file.
///
/// `setting` is the configuration key reported in errors (for example
/// `platforms.windows.icon`) and `extension` is the required extension without
/// the leading dot. Relative paths are resolved against `project_root`.
pub fn resolve_native_icon(
    project_root: &Path,
    configured: Option<&Path>,
    extension: &str,
    setting: &str,
) -> Result<Option<PathBuf>> {
    let Some(configured) = configured else {
        return Ok(None);
    };

    let path = if configured.is_absolute() {
        configured.to_path_buf()
    } else {
        project_root.join(configured)
    };

    let has_expected_extension = path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension));
    if !has_expected_extension {
        bail!(
            "`{setting}` must point at a .{extension} file: {}",
            path.display()
        );
    }
    if !path.is_file() {
        bail!(
            "`{setting}` points at {} which is not a file",
            path.display()
        );
    }

    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_icon_is_resolved_against_the_project_root() {
        let temp = tempfile::tempdir().unwrap();
        let icon = temp.path().join("icons/app.ico");
        std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
        std::fs::write(&icon, b"icon").unwrap();

        let resolved = resolve_native_icon(
            temp.path(),
            Some(Path::new("icons/app.ico")),
            "ico",
            "platforms.windows.icon",
        )
        .unwrap();

        assert_eq!(resolved, Some(icon));
    }

    #[test]
    fn an_absolute_icon_is_accepted_and_the_extension_is_case_insensitive() {
        let temp = tempfile::tempdir().unwrap();
        let icon = temp.path().join("App.ICNS");
        std::fs::write(&icon, b"icon").unwrap();

        let resolved = resolve_native_icon(
            Path::new("/unrelated"),
            Some(&icon),
            "icns",
            "platforms.macos.icon",
        )
        .unwrap();

        assert_eq!(resolved, Some(icon));
    }

    #[test]
    fn no_configured_icon_resolves_to_none() {
        assert_eq!(
            resolve_native_icon(Path::new("/project"), None, "ico", "platforms.windows.icon",)
                .unwrap(),
            None
        );
    }

    #[test]
    fn a_missing_icon_names_the_setting_and_path() {
        let error = resolve_native_icon(
            Path::new("/project"),
            Some(Path::new("icons/missing.ico")),
            "ico",
            "platforms.windows.icon",
        )
        .unwrap_err()
        .to_string();

        assert!(error.contains("platforms.windows.icon"), "{error}");
        assert!(error.contains("missing.ico"), "{error}");
        assert!(error.contains("not a file"), "{error}");
    }

    #[test]
    fn the_wrong_extension_names_the_expected_format() {
        let temp = tempfile::tempdir().unwrap();
        let icon = temp.path().join("icon.png");
        std::fs::write(&icon, b"icon").unwrap();

        let error = resolve_native_icon(
            temp.path(),
            Some(Path::new("icon.png")),
            "icns",
            "platforms.macos.icon",
        )
        .unwrap_err()
        .to_string();

        assert!(error.contains("platforms.macos.icon"), "{error}");
        assert!(error.contains(".icns"), "{error}");
        assert!(error.contains("icon.png"), "{error}");
    }
}
