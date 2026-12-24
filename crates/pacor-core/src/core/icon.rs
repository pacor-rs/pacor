//! Resolve a platform-native icon from a configured directory.
//!
//! Linux has a size-indexed icon directory of its own in the Linux backend.
//! macOS and Windows each expect one native icon file: an `.icns` or `.ico`.
//! This helper makes that lookup consistent and names every candidate when the
//! choice is ambiguous.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// Find the one native icon in `directory`.
///
/// `preferred_name` (for example `app.icns`) wins when it exists; otherwise the
/// directory must contain exactly one file with `extension`. The error always
/// names the directory and the accepted file name.
pub fn find_native_icon(
    directory: &Path,
    extension: &str,
    preferred_name: &str,
) -> Result<PathBuf> {
    if !directory.is_dir() {
        bail!(
            "icon directory `{}` does not exist or is not a directory",
            directory.display()
        );
    }

    let preferred = directory.join(preferred_name);
    if preferred.is_file() {
        return Ok(preferred);
    }

    let wanted = extension.to_ascii_lowercase();
    let mut candidates: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(directory)
        .with_context(|| format!("failed to read icon directory `{}`", directory.display()))?
    {
        let path = entry?.path();
        if !path.is_file() {
            continue;
        }
        if path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case(&wanted))
        {
            candidates.push(path);
        }
    }
    candidates.sort();

    match candidates.as_slice() {
        [one] => Ok(one.clone()),
        [] => bail!(
            "no `.{}` icon found in `{}` (expected `{}` or one file with that extension)",
            extension,
            directory.display(),
            preferred_name
        ),
        many => bail!(
            "several `.{}` icons found in `{}`; choose one by naming it `{}` ({})",
            extension,
            directory.display(),
            preferred_name,
            many.iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_conventional_name_wins_among_several_icons() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("other.icns"), b"other").unwrap();
        std::fs::write(temp.path().join("app.icns"), b"app").unwrap();
        assert_eq!(
            find_native_icon(temp.path(), "icns", "app.icns").unwrap(),
            temp.path().join("app.icns")
        );
    }

    #[test]
    fn a_single_icon_with_any_name_is_accepted() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("My App.ICO"), b"icon").unwrap();
        assert_eq!(
            find_native_icon(temp.path(), "ico", "app.ico").unwrap(),
            temp.path().join("My App.ICO")
        );
    }

    #[test]
    fn an_ambiguous_or_missing_icon_is_an_error_that_names_the_directory() {
        let temp = tempfile::tempdir().unwrap();
        let missing = find_native_icon(temp.path(), "icns", "app.icns").unwrap_err();
        assert!(
            missing
                .to_string()
                .contains(&temp.path().display().to_string())
        );

        std::fs::write(temp.path().join("one.ico"), b"").unwrap();
        std::fs::write(temp.path().join("two.ico"), b"").unwrap();
        let ambiguous = find_native_icon(temp.path(), "ico", "app.ico").unwrap_err();
        let message = ambiguous.to_string();
        assert!(message.contains("one.ico"), "{message}");
        assert!(message.contains("two.ico"), "{message}");
    }
}
