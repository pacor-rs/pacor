//! Adapters from the shared Linux build inputs to the individual package formats.
//!
//! The crate receives an already-built application; this module only adds the
//! Linux files (desktop entry, icons, resources) and drives the selected formats.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use pacor_core::config::{AppConfig, LinuxConfig, LinuxPackageFormat};
use pacor_core::core::arch::Arch;
use pacor_core::core::source::{ProjectInfo, Resource};
use pacor_core::utils::command::CommandOutputMode;

use crate::appimage::{AppImageBuildConfig, AppImageBuilder};
use crate::deb::{DebianPackageBuildConfig, DebianPackageBuilder};
use crate::icon::Icon;
use crate::{desktop, icons};

/// Resolved inputs shared by every Linux package format.
///
/// Borrows from [`crate::LinuxBuilder`], which owns the configuration; this keeps
/// the per-format adapters free of builder state.
pub(crate) struct LinuxBuildContext<'a> {
    pub app_config: &'a AppConfig,
    pub linux_config: &'a LinuxConfig,
    pub project: &'a ProjectInfo,
    pub project_root: &'a Path,
    pub bundle_root: &'a Path,
    pub resources: &'a [Resource],
    pub output_dir: &'a Path,
    pub tools_dir: &'a Path,
    pub arch: &'a Arch,
}

/// Build one configured package format and return the artifact path.
pub(crate) fn build_installer(
    context: &LinuxBuildContext<'_>,
    format: LinuxPackageFormat,
    command_output_mode: &CommandOutputMode,
) -> Result<PathBuf> {
    info!(format = %format, "Building Linux installer");
    if !context.bundle_root.exists() {
        bail!(
            "application build directory does not exist: {}",
            context.bundle_root.display()
        );
    }

    let icons = icons::search_icons(
        context.linux_config.icon_directory(),
        context.tools_dir,
        context.project_root,
    )?;
    let primary_icon = icons::resolve_primary_icon(&icons)?;
    debug!(icon = %primary_icon.path().display(), "Primary icon selected");

    let executable_name = context.project.name();
    let desktop_entry = desktop::create_desktop_entry(
        context.app_config,
        executable_name,
        context.linux_config.desktop().unwrap_or_default(),
    );

    match format {
        LinuxPackageFormat::AppImage => build_appimage(
            context,
            primary_icon,
            &icons,
            desktop_entry,
            command_output_mode,
        ),
        LinuxPackageFormat::Deb => build_deb(context, &icons, desktop_entry),
        LinuxPackageFormat::Rpm => bail!(
            "RPM packaging is not implemented yet; `platforms.linux.formats` supports: appimage, deb"
        ),
    }
}

/// Text used for the Debian `Description` field.
///
/// Prefers the application's default-locale description — the same text that
/// becomes the desktop entry `Comment` — so `dpkg`/`apt` and the application
/// menu agree. Falls back to the manifest description when metadata omits one.
fn package_description<'a>(app_config: &'a AppConfig, project: &'a ProjectInfo) -> &'a str {
    app_config
        .description()
        .unwrap_or_else(|| project.description())
}

/// Configured formats in a stable order.
///
/// `formats` is a `HashSet`, so without this the artifact order (and therefore
/// the build log) would vary between runs.
pub(crate) fn sorted_formats(linux_config: &LinuxConfig) -> Vec<LinuxPackageFormat> {
    let mut formats: Vec<LinuxPackageFormat> = linux_config.formats().iter().copied().collect();
    formats.sort_by_key(|format| format.to_string());
    formats
}

/// Build an AppImage.
fn build_appimage(
    context: &LinuxBuildContext<'_>,
    primary_icon: &Icon,
    icons: &BTreeMap<u32, Icon>,
    mut desktop_entry: pacor_core::core::freedesktop::FreeDesktop,
    command_output_mode: &CommandOutputMode,
) -> Result<PathBuf> {
    info!("Starting AppImage build");

    desktop_entry.set_exec("AppRun");

    let executable_name = context.project.name();
    let appimage_artifact_name = pacor_core::packaging::artifact_name(
        executable_name,
        context.project.version(),
        context.arch,
        "",
        "AppImage",
    );

    let builder = AppImageBuilder::from_config(AppImageBuildConfig {
        app_display_name: context
            .app_config
            .name()
            .unwrap_or_else(|| context.project.name()),
        app_executable_name: executable_name,
        primary_icon,
        additional_icons: icons,
        bundle_root: context.bundle_root,
        resources: context.resources,
        tools_directory: context.tools_dir,
        output_directory: context.output_dir,
        desktop: &desktop_entry,
        target_architecture: context.arch,
        artifact_name: &appimage_artifact_name,
    });

    builder.build_appimage(command_output_mode)
}

/// Build a Debian package.
fn build_deb(
    context: &LinuxBuildContext<'_>,
    icons: &BTreeMap<u32, Icon>,
    desktop_entry: pacor_core::core::freedesktop::FreeDesktop,
) -> Result<PathBuf> {
    info!("Starting Debian package build");

    let executable_name = context.project.name();
    let deb_artifact_name = pacor_core::packaging::artifact_name(
        executable_name,
        context.project.version(),
        context.arch,
        "",
        "deb",
    );

    let builder = DebianPackageBuilder::from_config(DebianPackageBuildConfig {
        app_config: context.app_config,
        app_executable_name: executable_name,
        additional_icons: icons,
        bundle_root: context.bundle_root,
        resources: context.resources,
        output_directory: context.output_dir,
        desktop: &desktop_entry,
        target_architecture: context.arch,
        package_version: context.project.version(),
        package_description: package_description(context.app_config, context.project),
        debian_package_config: context.linux_config.deb.clone().unwrap_or_default(),
        artifact_name: &deb_artifact_name,
        maintainer: context.linux_config.maintainer(),
    });

    builder.build_package()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pacor_core::config::{AppMetadata, LinuxConfig};
    use pacor_core::core::source::ProjectInfo;
    use pacor_core::i18n::Locale;
    use std::collections::{HashMap, HashSet};

    fn app_config_with(description: Option<&str>) -> AppConfig {
        AppConfig {
            default_locale: Locale::EnUs,
            i18n: HashMap::from([(
                Locale::EnUs,
                AppMetadata::new(
                    Some("Demo"),
                    Some("Demo"),
                    description,
                    "Publisher",
                    Some("Copyright"),
                ),
            )]),
            authors: Some(HashSet::new()),
            url: "https://example.com".to_string(),
        }
    }

    fn project(description: &str) -> ProjectInfo {
        ProjectInfo::new(
            "demo".to_string(),
            "1.0.0".to_string(),
            description.to_string(),
        )
    }

    #[test]
    fn description_prefers_the_localized_metadata() {
        let project = project("manifest description");
        let config = app_config_with(Some("App description"));
        assert_eq!(package_description(&config, &project), "App description");
    }

    #[test]
    fn description_falls_back_to_the_manifest() {
        let project = project("manifest description");
        let config = app_config_with(None);
        assert_eq!(
            package_description(&config, &project),
            "manifest description"
        );
    }

    #[test]
    fn formats_are_sorted_for_stable_artifacts() {
        let config: LinuxConfig = toml::from_str("formats = [\"deb\", \"appimage\"]\n").unwrap();
        assert_eq!(
            sorted_formats(&config),
            vec![LinuxPackageFormat::AppImage, LinuxPackageFormat::Deb]
        );
    }
}
