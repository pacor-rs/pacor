//! Composition roots and registries for `pacor`.
//!
//! This crate knows the concrete project sources and target packagers. It
//! resolves the project kind, builds the source/packager pair, and runs the
//! validate → plan → build → package pipeline. Neither registry is consulted by
//! the CLI or the packagers directly.

use anyhow::{Result, bail};

use pacor_core::config::{AndroidPackageFormat, InstallerFormat, LinuxPackageFormat, PacorConfig};
use pacor_core::core::source::{BuildRequest, ProjectKind, ProjectSource, TargetPackager};
use pacor_core::platforms::{BuildArtifact, Platform};

/// A boxed project source for the current configuration.
pub type BoxedSource<'a> = Box<dyn ProjectSource + 'a>;

/// A boxed target packager for the current configuration.
pub type BoxedPackager<'a> = Box<dyn TargetPackager + 'a>;

/// The project kind selected by configuration or by manifest analysis.
pub fn resolve_project_kind(config: &PacorConfig) -> Result<ProjectKind> {
    if let Some(kind) = config.project.kind.explicit() {
        return Ok(kind);
    }

    let root = config.project_root()?;
    let flutter = root.join("pubspec.yaml").is_file();
    let cargo = root.join("Cargo.toml").is_file();
    match (flutter, cargo) {
        (true, false) => Ok(ProjectKind::Flutter),
        (false, true) => Ok(ProjectKind::Cargo),
        (true, true) => bail!(
            "both pubspec.yaml and Cargo.toml are present in {}; set [project] kind = \"flutter\" or \"cargo\"",
            root.display()
        ),
        (false, false) => bail!(
            "no pubspec.yaml or Cargo.toml found in {}; set [project] kind explicitly",
            root.display()
        ),
    }
}

/// Create the project source selected by the configuration.
pub fn source_for<'a>(config: &'a PacorConfig) -> Result<BoxedSource<'a>> {
    match resolve_project_kind(config)? {
        ProjectKind::Flutter => Ok(Box::new(pacor_source_flutter::FlutterSource::new(config)?)),
        ProjectKind::Cargo => Ok(Box::new(pacor_source_cargo::CargoSource::new(config)?)),
    }
}

/// Create the packager for `target`.
pub fn packager_for<'a>(target: Platform, config: &'a PacorConfig) -> Result<BoxedPackager<'a>> {
    match target {
        Platform::Linux => Ok(Box::new(pacor_packaging_linux::LinuxBuilder::new(config)?)),
        Platform::MacOS => Ok(Box::new(pacor_packaging_macos::MacOSAppBuilder::new(
            config,
        )?)),
        Platform::Windows => Ok(Box::new(pacor_packaging_windows::WindowsBuilder::new(
            config,
        )?)),
        Platform::Android => Ok(Box::new(pacor_packaging_android::AndroidBuilder::new(
            config,
        )?)),
    }
}

/// Check that a kind supports a target, with a readable supported-target list.
fn ensure_target_supported(source: &dyn ProjectSource, target: Platform) -> Result<()> {
    if source.targets().contains(&target) {
        return Ok(());
    }
    let supported = source
        .targets()
        .iter()
        .map(|platform| platform.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    bail!(
        "{} projects do not support target `{target}`; supported targets: {supported}",
        source.kind()
    )
}

/// Validate the project and target without running any build command.
pub fn check_project(config: &PacorConfig, target: Platform, request: &BuildRequest) -> Result<()> {
    let source = source_for(config)?;
    ensure_target_supported(&*source, target)?;
    source.validate(target)?;
    let packager = packager_for(target, config)?;
    packager.plan(&*source, request)?;
    Ok(())
}

/// Run the complete build pipeline for one target.
///
/// Every cheap check runs first. Each goal yields one build and is handed to the
/// packager in the same order; source cleanup happens only after success unless
/// `skip_cleanup` is set.
pub fn build_project(
    config: &PacorConfig,
    target: Platform,
    request: &BuildRequest,
    skip_cleanup: bool,
) -> Result<Vec<BuildArtifact>> {
    let source = source_for(config)?;
    ensure_target_supported(&*source, target)?;
    source.validate(target)?;
    let packager = packager_for(target, config)?;
    let goals = packager.plan(&*source, request)?;

    let mut artifacts = Vec::new();
    for goal in goals {
        let built = source.build(goal, request)?;
        artifacts.extend(packager.package(&built, request)?);
    }

    if !skip_cleanup {
        source.after_build(target)?;
    }
    Ok(artifacts)
}

/// Apply `--format` overrides onto `config` for `target`.
///
/// `--format` cannot be validated by the argument parser, because the set of
/// valid values depends on `--target` (only Linux takes several formats, macOS
/// and Android take exactly one, Windows maps to a single installer format).
/// The knowledge therefore lives here, next to the target dispatch, rather than
/// in the CLI.
pub fn apply_format_overrides(
    config: &mut PacorConfig,
    target: Platform,
    formats: &[String],
) -> Result<()> {
    if formats.is_empty() {
        return Ok(());
    }

    match target {
        Platform::Linux => {
            let parsed: std::collections::HashSet<LinuxPackageFormat> = formats
                .iter()
                .map(|format| format.parse::<LinuxPackageFormat>())
                .collect::<std::result::Result<_, _>>()
                .map_err(anyhow::Error::msg)?;

            config
                .platforms
                .linux
                .get_or_insert_with(Default::default)
                .formats = parsed;
        }

        Platform::Windows => {
            // The Windows configuration holds a single installer format, so
            // accepting several values and silently ignoring them would hide a
            // user mistake.
            let [format] = formats else {
                bail!(
                    "`--target windows` takes a single `--format` (got {})",
                    formats.join(", ")
                );
            };

            let format = format
                .parse::<InstallerFormat>()
                .map_err(anyhow::Error::msg)?;

            config
                .platforms
                .windows
                .get_or_insert_with(Default::default)
                .installer_format = format;
        }

        Platform::MacOS => require_single_format(formats, pacor_packaging_macos::SUPPORTED_FORMAT)?,
        Platform::Android => {
            // `apk` and `aab` are independent artifacts, so several values are
            // meaningful here — unlike the single-format backends above.
            let parsed: std::collections::BTreeSet<AndroidPackageFormat> = formats
                .iter()
                .map(|format| format.parse::<AndroidPackageFormat>())
                .collect::<std::result::Result<_, _>>()
                .map_err(anyhow::Error::msg)?;

            config
                .platforms
                .android
                .get_or_insert_with(Default::default)
                .formats = parsed;
        }
    }

    Ok(())
}

/// These backends produce exactly one format; accept it and reject anything else.
fn require_single_format(formats: &[String], supported: &str) -> Result<()> {
    match formats {
        [only] if only == supported => Ok(()),
        _ => bail!(
            "unsupported format for this target: {requested} (supported: {supported})",
            requested = formats.join(", ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The configuration the format-override tests run against.
    ///
    /// Parsed from TOML rather than written as a struct literal: `PacorConfig` also
    /// records the directory it was loaded from, which is deliberately not a field
    /// callers can set.
    fn config() -> PacorConfig {
        toml::from_str(
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            authors = []

            [app.i18n.en-US]
            name = "Demo"
            display_name = "Demo"
            publisher = "Publisher"
            "#,
        )
        .expect("the test configuration must parse")
    }

    fn formats(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn no_override_leaves_the_configuration_untouched() {
        let mut config = config();
        apply_format_overrides(&mut config, Platform::Linux, &[]).unwrap();

        assert!(config.platforms.linux.is_none());
        assert!(config.platforms.windows.is_none());
    }

    #[test]
    fn linux_accepts_several_formats_and_creates_the_section_when_absent() {
        let mut config = config();
        apply_format_overrides(&mut config, Platform::Linux, &formats(&["deb", "appimage"]))
            .unwrap();

        let linux = config.platforms.linux.expect("section should be created");
        assert!(linux.formats.contains(&LinuxPackageFormat::Deb));
        assert!(linux.formats.contains(&LinuxPackageFormat::AppImage));
        assert!(!linux.formats.contains(&LinuxPackageFormat::Rpm));
    }

    #[test]
    fn linux_rejects_an_unknown_format_and_names_the_valid_ones() {
        let mut config = config();
        let error = apply_format_overrides(&mut config, Platform::Linux, &formats(&["rpm2"]))
            .unwrap_err()
            .to_string();

        assert!(error.contains("rpm2"), "{error}");
        assert!(error.contains("appimage"), "{error}");
        // A failed override must not partially apply.
        assert!(config.platforms.linux.is_none());
    }

    #[test]
    fn windows_maps_to_a_single_installer_format() {
        let mut config = config();
        apply_format_overrides(&mut config, Platform::Windows, &formats(&["msi"])).unwrap();

        assert_eq!(
            config.platforms.windows.unwrap().installer_format,
            InstallerFormat::Msi
        );
    }

    /// The install scope belongs to the format, so `--format` can select the
    /// elevated NSIS package and a bare `nsis` is rejected instead of silently
    /// choosing the user scope.
    #[test]
    fn windows_selects_the_nsis_install_mode_through_the_format() {
        let mut override_config = config();
        apply_format_overrides(
            &mut override_config,
            Platform::Windows,
            &formats(&["nsis=machine"]),
        )
        .unwrap();
        assert_eq!(
            override_config.platforms.windows.unwrap().installer_format,
            InstallerFormat::Nsis(pacor_core::config::NsisInstallMode::Machine)
        );

        let mut old_config = config();
        let error = apply_format_overrides(&mut old_config, Platform::Windows, &formats(&["nsis"]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("nsis"), "{error}");
        assert!(error.contains("nsis=user"), "{error}");
        assert!(error.contains("nsis=machine"), "{error}");
    }

    #[test]
    fn windows_rejects_several_formats_instead_of_silently_ignoring_them() {
        let mut config = config();
        let error =
            apply_format_overrides(&mut config, Platform::Windows, &formats(&["nsis", "msi"]))
                .unwrap_err()
                .to_string();

        assert!(error.contains("single `--format`"), "{error}");
        assert!(error.contains("nsis, msi"), "{error}");
    }

    #[test]
    fn single_format_backends_accept_their_format_only() {
        let mut config = config();
        assert!(apply_format_overrides(&mut config, Platform::MacOS, &formats(&["dmg"])).is_ok());

        let error = apply_format_overrides(&mut config, Platform::MacOS, &formats(&["apk"]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("supported: dmg"), "{error}");
    }

    #[test]
    fn android_accepts_several_formats_and_creates_the_section_when_absent() {
        let mut config = config();
        apply_format_overrides(&mut config, Platform::Android, &formats(&["aab", "apk"])).unwrap();

        let android = config.platforms.android.expect("section should be created");
        assert!(android.builds_apk());
        assert!(android.builds_bundle());
        assert_eq!(android.format_list(), "apk, aab");
    }

    /// Bundles are opt-in, and `--format` must not silently keep the APK.
    #[test]
    fn android_can_be_restricted_to_the_bundle() {
        let mut config = config();
        apply_format_overrides(&mut config, Platform::Android, &formats(&["aab"])).unwrap();

        let android = config.platforms.android.unwrap();
        assert!(!android.builds_apk());
        assert!(android.builds_bundle());
    }

    #[test]
    fn android_rejects_an_unknown_format_and_names_the_valid_ones() {
        let mut config = config();
        let error = apply_format_overrides(&mut config, Platform::Android, &formats(&["dmg"]))
            .unwrap_err()
            .to_string();

        assert!(error.contains("dmg"), "{error}");
        assert!(error.contains("apk, aab"), "{error}");
        // A failed override must not partially apply.
        assert!(config.platforms.android.is_none());
    }

    fn config_in(directory: &std::path::Path, project: &str) -> PacorConfig {
        let path = directory.join("pacor.toml");
        std::fs::write(
            &path,
            format!(
                r#"
                {project}
                [app]
                default_locale = "en-US"
                url = "https://example.com"
                [app.i18n.en-US]
                publisher = "p"
                "#
            ),
        )
        .unwrap();
        PacorConfig::load_from(Some(&path)).unwrap()
    }

    #[test]
    fn auto_detection_uses_the_manifest_that_exists() {
        let temp = tempfile::tempdir().unwrap();
        let config = config_in(temp.path(), "");
        std::fs::write(
            temp.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\n",
        )
        .unwrap();
        assert_eq!(resolve_project_kind(&config).unwrap(), ProjectKind::Cargo);

        let temp = tempfile::tempdir().unwrap();
        let config = config_in(temp.path(), "");
        std::fs::write(
            temp.path().join("pubspec.yaml"),
            "name: demo\nversion: 1.0.0\n",
        )
        .unwrap();
        assert_eq!(resolve_project_kind(&config).unwrap(), ProjectKind::Flutter);
    }

    #[test]
    fn auto_detection_refuses_both_manifests_and_explains_the_choice() {
        let temp = tempfile::tempdir().unwrap();
        let config = config_in(temp.path(), "");
        std::fs::write(
            temp.path().join("pubspec.yaml"),
            "name: demo\nversion: 1.0.0\n",
        )
        .unwrap();
        std::fs::write(
            temp.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\n",
        )
        .unwrap();
        let error = resolve_project_kind(&config).unwrap_err().to_string();
        assert!(error.contains("pubspec.yaml"), "{error}");
        assert!(error.contains("Cargo.toml"), "{error}");
        assert!(error.contains("[project] kind"), "{error}");
    }

    #[test]
    fn an_explicit_kind_wins_over_the_manifest_filenames() {
        let temp = tempfile::tempdir().unwrap();
        let config = config_in(temp.path(), "[project]\nkind = \"cargo\"\n");
        std::fs::write(
            temp.path().join("pubspec.yaml"),
            "name: demo\nversion: 1.0.0\n",
        )
        .unwrap();
        assert_eq!(resolve_project_kind(&config).unwrap(), ProjectKind::Cargo);
    }
}
