//! Implementations of the individual CLI commands.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};

use pacor_core::config::PacorConfig;
use pacor_core::core::source::BuildRequest as CoreBuildRequest;
use pacor_core::error::{ConfigurationError, Error};
use pacor_core::packaging::remove_output_directory;
use pacor_core::platforms::Platform;
use pacor_core::utils::command::CommandOutputMode;
use pacor_core::utils::fs::directory_size;
use pacor_packaging::{packager_for, source_for};

use super::output::{OutputFormatter, format_size};

/// Everything needed to run a build.
pub struct BuildRequest {
    pub target: Option<Platform>,
    pub formats: Vec<String>,
    pub use_existing_build: bool,
    pub skip_cleanup: bool,
    pub command_output: CommandOutputMode,
    pub config_path: Option<PathBuf>,
}

/// Build an installer for the requested target.
pub fn build(request: BuildRequest) -> Result<()> {
    let target = resolve_target(request.target)?;
    let formatter = OutputFormatter::new(CommandOutputMode::Normal);

    let mut config = PacorConfig::load_from(request.config_path.as_deref())?;
    pacor_packaging::apply_format_overrides(&mut config, target, &request.formats)?;

    formatter.section(&format!("Building for {target}"));

    let core_request = CoreBuildRequest {
        mode: config.build.mode,
        use_existing_build: request.use_existing_build,
        command_output: request.command_output,
    };
    let artifacts =
        pacor_packaging::build_project(&config, target, &core_request, request.skip_cleanup)?;

    formatter.build_success("Build Completed Successfully", &artifacts);
    Ok(())
}

/// Remove the output directory and Flutter build artifacts.
///
/// With a target, only that target's build directory and its artifacts are
/// removed: the output directory is shared by every platform, and deleting a
/// working AppImage because the user rebuilt the Windows installer is not what
/// `--target` promises.
pub fn clean(target: Option<Platform>, config_path: Option<&std::path::Path>) -> Result<()> {
    let formatter = OutputFormatter::new(CommandOutputMode::Normal);
    formatter.section("Cleaning Build Artifacts");

    let config = PacorConfig::load_from(config_path)?;
    let project_root = config.project_root()?;
    let output_dir = config.output_dir()?;

    let Some(target) = target else {
        if output_dir.exists() {
            formatter.info(&format!("Removing {}", output_dir.display()));
            remove_output_directory(&output_dir, &project_root)?;
        }

        let source = source_for(&config)?;
        source.clean(None)?;

        formatter.success("All build artifacts cleaned successfully");
        return Ok(());
    };

    let source = source_for(&config)?;
    if !source.targets().contains(&target) {
        anyhow::bail!(
            "{} projects do not support target `{target}`",
            source.kind()
        );
    }
    source.clean(Some(target))?;

    let builder = packager_for(target, &config)?;

    if output_dir.exists() {
        let removed = remove_target_artifacts(&output_dir, builder.artifact_suffixes())?;
        if removed == 0 {
            formatter.info(&format!(
                "No `{target}` artifacts in {}",
                output_dir.display()
            ));
        } else {
            formatter.info(&format!(
                "Removed {removed} `{target}` artifact(s) from {}",
                output_dir.display()
            ));
        }
    }

    formatter.success(&format!(
        "All `{target}` build artifacts cleaned successfully"
    ));
    Ok(())
}

/// Remove the artifacts and checksums of one target from `directory`.
///
/// A name matches when it ends with one of `suffixes`, or with
/// `<suffix>.sha1` for the checksum that accompanies the artifact. Only files
/// are removed; subdirectories and the artifacts of other targets stay.
fn remove_target_artifacts(directory: &Path, suffixes: &[&str]) -> Result<usize> {
    let mut removed = 0;

    for entry in fs::read_dir(directory)
        .with_context(|| format!("failed to read {}", directory.display()))?
    {
        let path = entry?.path();
        if !path.is_file() {
            continue;
        }

        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let belongs_to_target = suffixes
            .iter()
            .any(|suffix| name.ends_with(suffix) || name.ends_with(&format!("{suffix}.sha1")));
        if !belongs_to_target {
            continue;
        }

        fs::remove_file(&path).with_context(|| format!("failed to remove {}", path.display()))?;
        removed += 1;
    }

    Ok(removed)
}

/// Remove pacor's cache of downloaded tools and templates.
///
/// Global rather than per-project: the cache lives in the user's configuration
/// directory and is shared by every project. Everything removed is fetched again
/// on demand.
pub fn cache_clean(dry_run: bool) -> Result<()> {
    let formatter = OutputFormatter::new(CommandOutputMode::Normal);
    formatter.section("Cleaning Cache");

    let root = pacor_core::tools::cache_root()
        .ok_or_else(|| anyhow!("failed to determine the user cache directory"))?;

    // Report the individual entries, so a destructive command says exactly what
    // it is about to remove.
    let mut entries: Vec<(PathBuf, u64)> = Vec::new();
    if root.exists() {
        for entry in
            fs::read_dir(&root).with_context(|| format!("failed to read {}", root.display()))?
        {
            let path = entry?.path();
            entries.push((path.clone(), directory_size(&path)));
        }
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));

    if entries.is_empty() {
        formatter.info(&format!("Nothing cached in {}", root.display()));
        formatter.success("Cache is already empty");
        return Ok(());
    }

    let total: u64 = entries.iter().map(|(_, size)| *size).sum();
    for (path, size) in &entries {
        formatter.info(&format!("{} ({})", path.display(), format_size(*size)));
    }

    if dry_run {
        formatter.success(&format!(
            "Would free {} (dry run, nothing was removed)",
            format_size(total)
        ));
        return Ok(());
    }

    for (path, _) in &entries {
        fs::remove_dir_all(path).with_context(|| format!("failed to remove {}", path.display()))?;
    }

    formatter.success(&format!(
        "Freed {} in {}",
        format_size(total),
        root.display()
    ));
    Ok(())
}

/// Validate the project and the build environment for a target.
pub fn check(target: Option<Platform>, config_path: Option<&std::path::Path>) -> Result<()> {
    let formatter = OutputFormatter::new(CommandOutputMode::Normal);
    formatter.section("Environment Validation");

    // The configuration decides which project this is: an explicit `--config` names a
    // file that may belong to another checkout, and the root has to follow it.
    let config = PacorConfig::load_from(config_path)?;
    let project_root = config.project_root()?;
    formatter.success(&format!("Project root: {}", project_root.display()));
    formatter.success("Configuration loaded and validated");

    let target = resolve_target(target)?;
    let request = CoreBuildRequest {
        mode: config.build.mode,
        use_existing_build: false,
        command_output: CommandOutputMode::None,
    };
    pacor_packaging::check_project(&config, target, &request)?;
    formatter.success(&format!("`{target}` build environment is valid"));

    Ok(())
}

/// Write the commented configuration template.
pub fn init(force_overwrite: bool, config_path: Option<&std::path::Path>) -> Result<()> {
    let formatter = OutputFormatter::new(CommandOutputMode::Normal);

    let path = match config_path {
        Some(path) => path.to_path_buf(),
        None => init_project_root().join(pacor_core::config::CONFIG_FILE_NAME),
    };

    if path.exists() && !force_overwrite {
        return Err(Error::Configuration(ConfigurationError::FileAlreadyExists {
            path: path.clone(),
        })
        .into());
    }

    std::fs::write(&path, pacor_core::config::CONFIG_TEMPLATE).map_err(|error| {
        Error::Configuration(ConfigurationError::WriteFailed {
            path: path.clone(),
            reason: error.to_string(),
        })
    })?;

    formatter.success(&format!("Configuration file written to {}", path.display()));
    formatter.info("Edit it and run `pacor build --target <os>`.");
    Ok(())
}

/// Print the effective configuration.
pub fn show(show_full_config: bool, config_path: Option<&std::path::Path>) -> Result<()> {
    let formatter = OutputFormatter::new(CommandOutputMode::Normal);
    let config = PacorConfig::load_from(config_path)?;

    formatter.section("Current Configuration");

    if show_full_config {
        let serialized = toml::to_string_pretty(&config).map_err(|error| {
            Error::Configuration(ConfigurationError::SerializationFailed {
                reason: error.to_string(),
            })
        })?;
        formatter.info(&serialized);
        return Ok(());
    }

    formatter.info(&config.app.to_string());
    formatter.info("Configured platforms:");
    for target in Platform::ALL {
        if let Some(summary) = platform_summary(&config, target) {
            formatter.success(&format!("  - {target}: {summary}"));
        }
    }

    Ok(())
}

/// Human-readable summary of a configured target, or `None` when absent.
fn platform_summary(config: &PacorConfig, target: Platform) -> Option<String> {
    let platforms = &config.platforms;
    match target {
        Platform::Linux => platforms.linux.as_ref().map(|linux| {
            let formats = linux
                .formats()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            format!("formats = [{formats}]")
        }),
        Platform::Windows => platforms.windows.as_ref().map(|windows| {
            format!(
                "installer = {}, portable = {}",
                windows.installer_format(),
                windows.is_portable_build_enabled()
            )
        }),
        Platform::MacOS => platforms
            .macos
            .as_ref()
            .map(|_| "dmg + updater archive".to_string()),
        Platform::Android => platforms.android.as_ref().map(|android| {
            let abis = android
                .target_abi
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "formats = [{}], target_abi = [{abis}]",
                android.format_list()
            )
        }),
    }
}

/// Resolve the target, defaulting to the host platform.
pub fn resolve_target(target: Option<Platform>) -> Result<Platform> {
    target.or_else(Platform::host).ok_or_else(|| {
        anyhow!(
            "the host platform `{}` is not supported; pass --target explicitly",
            std::env::consts::OS
        )
    })
}

/// Find the directory a new `pacor.toml` should be written to.
///
/// Walk up to the nearest directory holding a project manifest or an existing
/// configuration; fall back to the current directory.
fn init_project_root() -> PathBuf {
    let current = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut directory = Some(current.as_path());
    while let Some(candidate) = directory {
        if candidate.join("pubspec.yaml").is_file()
            || candidate.join("Cargo.toml").is_file()
            || candidate
                .join(pacor_core::config::CONFIG_FILE_NAME)
                .is_file()
        {
            return candidate.to_path_buf();
        }
        directory = candidate.parent();
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// The concise configuration summary has to name the NSIS install mode;
    /// otherwise the `machine` scope is invisible unless `--full` is passed.
    #[test]
    fn the_windows_summary_names_the_nsis_install_mode() {
        let config: PacorConfig = toml::from_str(
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            authors = []
            [app.i18n.en-US]
            name = "Demo"
            display_name = "Demo"
            publisher = "Publisher"
            [platforms.windows]
            installer_format = { nsis = "machine" }
            "#,
        )
        .unwrap();

        assert_eq!(
            platform_summary(&config, Platform::Windows).as_deref(),
            Some("installer = nsis (machine), portable = true")
        );
    }

    #[test]
    fn only_the_requested_target_is_removed_from_the_output_directory() {
        let temp = TempDir::new().unwrap();
        for name in [
            "app-1.0.0-x64.AppImage",
            "app-1.0.0-x64.AppImage.sha1",
            "app-1.0.0-x64.deb",
            "app-1.0.0-x64-setup.exe",
            "notes.txt",
        ] {
            fs::write(temp.path().join(name), name).unwrap();
        }

        let removed = remove_target_artifacts(temp.path(), &[".AppImage", ".deb"]).unwrap();

        assert_eq!(removed, 3);
        assert!(!temp.path().join("app-1.0.0-x64.AppImage").exists());
        assert!(!temp.path().join("app-1.0.0-x64.AppImage.sha1").exists());
        assert!(!temp.path().join("app-1.0.0-x64.deb").exists());
        assert!(
            temp.path().join("app-1.0.0-x64-setup.exe").is_file(),
            "another target's artifact must survive"
        );
        assert!(
            temp.path().join("notes.txt").is_file(),
            "files that are not artifacts must survive"
        );
    }

    #[test]
    fn checksums_are_matched_only_for_the_configured_suffixes() {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join("other.deb.sha1"), "sha1").unwrap();
        fs::write(temp.path().join("other.zip.sha1"), "sha1").unwrap();

        let removed = remove_target_artifacts(temp.path(), &[".deb"]).unwrap();

        assert_eq!(removed, 1);
        assert!(!temp.path().join("other.deb.sha1").exists());
        assert!(temp.path().join("other.zip.sha1").is_file());
    }

    #[test]
    fn a_directory_named_like_an_artifact_is_left_alone() {
        let temp = TempDir::new().unwrap();
        fs::create_dir(temp.path().join("bundle.deb")).unwrap();

        let removed = remove_target_artifacts(temp.path(), &[".deb"]).unwrap();

        assert_eq!(removed, 0);
        assert!(temp.path().join("bundle.deb").is_dir());
    }
}
