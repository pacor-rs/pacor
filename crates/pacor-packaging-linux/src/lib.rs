//! Linux target packager: AppImage and DEB artifacts from a built Linux application.
//!
//! Package formats are independent of the project source. The Flutter source
//! still knows its own per-format template rebuild; this crate only receives a
//! [`BuiltApp`] with a bundle root, an executable and optional resources.

#[macro_use]
extern crate tracing;

use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};

use pacor_core::config::{LinuxConfig, PacorConfig};
use pacor_core::core::arch::Arch;
use pacor_core::core::source::{
    BuildGoal, BuildRequest, BuiltApp, BuiltPayload, LinuxApp, TargetPackager,
};
use pacor_core::platforms::{BuildArtifact, Platform};

mod appimage;
mod deb;
mod desktop;
mod formats;
mod icon;
mod icons;

/// Packages a built Linux application into AppImage and/or DEB artifacts.
pub struct LinuxBuilder<'a> {
    config: &'a PacorConfig,
    linux_config: LinuxConfig,
    project_root: PathBuf,
    output_dir: PathBuf,
    tools_dir: PathBuf,
    arch: Arch,
}

impl<'a> LinuxBuilder<'a> {
    /// Create the Linux packager from the configuration.
    pub fn new(config: &'a PacorConfig) -> Result<Self> {
        let linux_config = config.platforms.linux.clone().unwrap_or_default();
        if !linux_config.enabled() {
            return Err(anyhow!("Linux platform is not enabled in configuration"));
        }

        let project_root = config.project_root()?;
        let output_dir = config.output_dir()?;
        let arch = Arch::current()?;
        let tools_dir = pacor_core::tools::platform_cache_dir(Platform::Linux)
            .ok_or_else(|| anyhow!("failed to determine the user configuration directory"))?;

        Ok(Self {
            config,
            linux_config,
            project_root,
            output_dir,
            tools_dir,
            arch,
        })
    }

    fn payload<'b>(&self, app: &'b BuiltApp) -> Result<&'b LinuxApp> {
        match &app.payload {
            BuiltPayload::Linux(payload) => Ok(payload),
            _ => bail!("Linux packager received a non-Linux built app"),
        }
    }

    fn context<'b>(&'b self, app: &'b BuiltApp) -> Result<formats::LinuxBuildContext<'b>> {
        let payload = self.payload(app)?;
        Ok(formats::LinuxBuildContext {
            app_config: &self.config.app,
            linux_config: &self.linux_config,
            project: &app.info,
            project_root: &self.project_root,
            bundle_root: &payload.bundle_root,
            resources: &payload.resources,
            output_dir: &self.output_dir,
            tools_dir: &self.tools_dir,
            arch: &self.arch,
        })
    }
}

impl TargetPackager for LinuxBuilder<'_> {
    fn plan(
        &self,
        _source: &dyn pacor_core::core::source::ProjectSource,
        _request: &BuildRequest,
    ) -> Result<Vec<BuildGoal>> {
        if let Some(icon) = self.linux_config.icon.as_ref() {
            icons::resolve_configured_icons(icon, &self.project_root)?;
        }
        let formats = formats::sorted_formats(&self.linux_config);
        if formats.is_empty() {
            bail!("`platforms.linux.formats` is empty; configure at least one of: appimage, deb");
        }
        for format in &formats {
            if matches!(format, pacor_core::config::LinuxPackageFormat::Rpm) {
                bail!(
                    "RPM packaging is not implemented yet; `platforms.linux.formats` supports: appimage, deb"
                );
            }
        }
        Ok(formats.into_iter().map(BuildGoal::Linux).collect())
    }

    fn package(&self, app: &BuiltApp, request: &BuildRequest) -> Result<Vec<BuildArtifact>> {
        let format = match app.goal {
            BuildGoal::Linux(format) => format,
            _ => bail!("Linux packager received a non-Linux build goal"),
        };

        pacor_core::packaging::prepare_output_directory(&self.output_dir)?;
        let context = self.context(app)?;
        let output = formats::build_installer(&context, format, &request.command_output)?;
        Ok(vec![pacor_core::packaging::create_artifact_with_checksum(
            output,
        )?])
    }

    fn artifact_suffixes(&self) -> &'static [&'static str] {
        &[".AppImage", ".deb", ".rpm"]
    }
}
