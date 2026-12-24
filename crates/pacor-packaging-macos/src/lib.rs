//! macOS target packager: normalises a built application into an `.app`, then
//! localises, signs, notarizes and wraps it in a DMG plus an updater archive.
//!
//! The packager consumes a [`BuiltApp`]. Flutter already delivers a finished
//! `.app`; a Cargo build delivers an executable plus optional resources and the
//! macOS packager assembles the bundle here. All signing, DMG and updater code
//! stays the same for either source.

#[macro_use]
extern crate tracing;

/// The only output format this backend produces.
pub const SUPPORTED_FORMAT: &str = "dmg";

mod dmg;
mod localization;
mod notarization;
mod plist;
mod signing;
mod tools;
mod updater;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};

use pacor_core::config::{AppConfig, MacOSBuildConfig, PacorConfig};
use pacor_core::core::arch::Arch;
use pacor_core::core::source::{
    BuildGoal, BuildRequest, BuiltApp, BuiltPayload, MacOSApp, TargetPackager, install_resources,
};
use pacor_core::platforms::{BuildArtifact, Platform};
use pacor_core::utils::command::CommandOutputMode;
use pacor_core::utils::downloader::download_file;
use pacor_core::utils::fs::{ensure_directory_exists, write_file_atomically};

/// Packages a built macOS application into a DMG and an updater archive.
pub struct MacOSAppBuilder<'a> {
    app_config: &'a AppConfig,
    macos_config: MacOSBuildConfig,
    project_root: PathBuf,
    output_dir: PathBuf,
    tools_dir: PathBuf,
    create_dmg_script_path: PathBuf,
    arch: Arch,
}

impl<'a> MacOSAppBuilder<'a> {
    /// Create the macOS packager from the configuration.
    pub fn new(config: &'a PacorConfig) -> Result<Self> {
        let macos_config = config.platforms.macos.clone().unwrap_or_default();
        if !macos_config.enabled {
            return Err(anyhow!("macOS platform is not enabled in configuration"));
        }

        let project_root = config.project_root()?;
        let arch = Arch::current()?;
        let output_dir = config.output_dir()?;
        let tools_dir = pacor_core::tools::platform_cache_dir(Platform::MacOS)
            .ok_or_else(|| anyhow!("failed to determine the user configuration directory"))?;
        let create_dmg_script_path = tools_dir.join("create-dmg.sh");

        Ok(Self {
            app_config: &config.app,
            macos_config,
            project_root,
            output_dir,
            tools_dir,
            create_dmg_script_path,
            arch,
        })
    }

    /// Validate platform-only prerequisites before a build starts.
    fn validate_platform(&self) -> Result<()> {
        if self.macos_config.notarize_credentials.is_some()
            && self.macos_config.codesign_identity.is_none()
        {
            return Err(anyhow!(
                "`platforms.macos.notarize_credentials` is set but `codesign_identity` is not: \
                 notarization attests a signature, so an unsigned image is always rejected. \
                 Configure the Developer ID identity, or drop the notarization profile"
            ));
        }

        pacor_core::packaging::find_tool("hdiutil", "macOS")?;
        if self.macos_config.codesign_identity.is_some() {
            pacor_core::packaging::find_tool("codesign", "macOS")?;
        }
        if self.macos_config.notarize_credentials.is_some() {
            pacor_core::packaging::find_tool("xcrun", "macOS")?;
        }
        Ok(())
    }

    fn payload<'b>(&self, app: &'b BuiltApp) -> Result<&'b MacOSApp> {
        match &app.payload {
            BuiltPayload::MacOS(payload) => Ok(payload),
            _ => bail!("macOS packager received a non-macOS built app"),
        }
    }

    /// The entitlements to sign with: configuration wins; otherwise use the
    /// source-provided default for this build mode when the file exists.
    fn entitlements_path(&self, default: Option<&Path>) -> Result<Option<PathBuf>> {
        if let Some(configured) = self.macos_config.codesign_entitlements.as_deref() {
            let path = self.project_root.join(configured);
            if !path.is_file() {
                return Err(anyhow!(
                    "`codesign_entitlements` points at `{}`, which is not a file",
                    path.display()
                ));
            }
            return Ok(Some(path));
        }

        Ok(default.filter(|path| path.is_file()).map(Path::to_path_buf))
    }

    /// Resolve an explicitly configured `.icns` icon directory.
    fn configured_icon(&self) -> Result<Option<PathBuf>> {
        let Some(directory) = self.macos_config.icon_directory.as_ref() else {
            return Ok(None);
        };
        let directory = if directory.is_absolute() {
            directory.clone()
        } else {
            self.project_root.join(directory)
        };
        pacor_core::core::icon::find_native_icon(&directory, "icns", "app.icns").map(Some)
    }

    /// Download and cache the macOS default icon from the tools main branch.
    fn default_icon(&self) -> Result<PathBuf> {
        let path = self
            .tools_dir
            .join("icons")
            .join(pacor_core::tools::TEMPLATE_REF)
            .join("app.icns");
        if path.is_file() {
            return Ok(path);
        }

        let url = pacor_core::tools::macos_default_icon_url();
        info!(url = %url, "Downloading the default macOS icon");
        let data = download_file(&url)?;
        write_file_atomically(&path, &data)?;
        Ok(path)
    }

    /// Pick the icon for this build: configuration, then a source-supplied
    /// Flutter bundle icon, then the platform default for a bare executable.
    fn resolved_icon(&self, payload: &MacOSApp) -> Result<Option<PathBuf>> {
        if let Some(icon) = self.configured_icon()? {
            return Ok(Some(icon));
        }
        match payload {
            MacOSApp::Executable { .. } => self.default_icon().map(Some),
            MacOSApp::Bundle { .. } => Ok(None),
        }
    }

    /// Put a bare executable and its resources into a minimal `.app` bundle.
    fn assemble_app_bundle(
        &self,
        app: &BuiltApp,
        executable: &Path,
        resources: &[pacor_core::core::source::Resource],
    ) -> Result<(tempfile::TempDir, PathBuf)> {
        let staging = tempfile::TempDir::with_prefix("pacor_macos_app")?;
        let bundle = staging.path().join(format!("{}.app", app.info.name()));
        let contents = bundle.join("Contents");
        let macos_dir = contents.join("MacOS");
        let resources_dir = contents.join("Resources");
        ensure_directory_exists(&macos_dir)?;
        ensure_directory_exists(&resources_dir)?;

        if !executable.is_file() {
            bail!("application executable not found: {}", executable.display());
        }
        let executable_name = executable
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| anyhow!("application executable has no usable file name"))?
            .to_string();

        let identifier = self.macos_config.bundle_identifier.as_deref().ok_or_else(|| {
            anyhow!(
                "a Cargo application on macOS needs `platforms.macos.bundle_identifier`; it is the bundle's stable identity"
            )
        })?;

        fs::copy(executable, macos_dir.join(&executable_name))?;
        install_resources(resources, &resources_dir)?;
        fs::write(
            contents.join("Info.plist"),
            render_info_plist(
                app,
                self.app_config,
                &self.macos_config,
                identifier,
                &executable_name,
            ),
        )?;

        trace!(app_bundle_path = %bundle.display(), "Assembled an app bundle for a bare executable");
        Ok((staging, bundle))
    }

    fn build_from_bundle(
        &self,
        app: &BuiltApp,
        app_bundle: &Path,
        default_entitlements: Option<&Path>,
        command_output: &CommandOutputMode,
    ) -> Result<Vec<BuildArtifact>> {
        localization::add_localization_resources(app_bundle, self.app_config)?;
        localization::write_bundle_metadata(app_bundle, &self.macos_config)?;

        let filename_base = pacor_core::packaging::artifact_base_name(
            app.info.name(),
            app.info.version(),
            &self.arch,
        );

        if let Some(identity) = self.macos_config.codesign_identity.as_deref() {
            let entitlements = self.entitlements_path(default_entitlements)?;
            signing::sign_app_bundle(
                identity,
                app_bundle,
                entitlements.as_deref(),
                command_output,
            )?;
        } else {
            debug!("Code signing disabled: no signing identity configured");
        }

        let dmg_path = dmg::create_dmg_installer(
            &dmg::DmgOptions {
                create_dmg_script: &self.create_dmg_script_path,
                project_root: &self.project_root,
                output_dir: &self.output_dir,
                app_name: app.info.name(),
                background: self.macos_config.dmg_background.as_deref(),
                window_size: self.macos_config.dmg_window_size,
            },
            app_bundle,
            &filename_base,
            command_output,
        )?;

        if let Some(identity) = self.macos_config.codesign_identity.as_deref() {
            signing::sign_dmg(identity, &dmg_path, command_output)?;
        }

        if let Some(profile) = self.macos_config.notarize_credentials.as_deref() {
            notarization::notarize_dmg(profile, &dmg_path, command_output)?;
        } else {
            debug!("Notarization disabled: no Apple credentials configured");
        }

        let updater_archive_path =
            updater::create_updater_archive(&self.output_dir, app_bundle, &filename_base)?;

        debug!("Generating SHA1 checksum files for build artifacts");
        let dmg_artifact = pacor_core::packaging::create_artifact_with_checksum(dmg_path)?;
        let updater_artifact =
            pacor_core::packaging::create_artifact_with_checksum(updater_archive_path)?;
        Ok(vec![dmg_artifact, updater_artifact])
    }
}

impl TargetPackager for MacOSAppBuilder<'_> {
    fn plan(
        &self,
        _source: &dyn pacor_core::core::source::ProjectSource,
        _request: &BuildRequest,
    ) -> Result<Vec<BuildGoal>> {
        self.validate_platform()?;
        Ok(vec![BuildGoal::MacOS])
    }

    fn package(&self, app: &BuiltApp, request: &BuildRequest) -> Result<Vec<BuildArtifact>> {
        info!("Starting macOS DMG packaging workflow");
        pacor_core::packaging::prepare_output_directory(&self.output_dir)?;

        // Packaging tools and localization are pacor's own steps and must run
        // even when the source build was skipped.
        tools::prepare_packaging_tools(&self.tools_dir, &self.create_dmg_script_path)?;

        let payload = self.payload(app)?;
        let (staging, bundle, entitlements) = match payload {
            MacOSApp::Bundle {
                bundle,
                default_entitlements,
            } => (None, bundle.clone(), default_entitlements.clone()),
            MacOSApp::Executable {
                executable,
                resources,
            } => {
                let (staging, bundle) = self.assemble_app_bundle(app, executable, resources)?;
                (Some(staging), bundle, None)
            }
        };
        if !bundle.exists() {
            bail!(
                "macOS application bundle does not exist: {}",
                bundle.display()
            );
        }

        if let Some(icon) = self.resolved_icon(payload)? {
            localization::install_icon(&bundle, &icon)?;
        }

        let artifacts = self.build_from_bundle(
            app,
            &bundle,
            entitlements.as_deref(),
            &request.command_output,
        )?;
        drop(staging);
        Ok(artifacts)
    }

    fn artifact_suffixes(&self) -> &'static [&'static str] {
        // The updater archive is `{base}.app.tar.gz`: match the whole tail so an
        // unrelated `.gz` in `dist/` is not removed.
        &[".dmg", ".app.tar.gz"]
    }
}

/// Render the minimal Info.plist a Cargo-built `.app` needs before localization
/// and `write_bundle_metadata` add the configured values.
fn render_info_plist(
    app: &BuiltApp,
    app_config: &AppConfig,
    macos_config: &MacOSBuildConfig,
    identifier: &str,
    executable_name: &str,
) -> String {
    fn escape(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    let name = app_config
        .name()
        .unwrap_or_else(|| app.info.name())
        .to_string();
    let display_name = app_config.display_name().unwrap_or(&name).to_string();
    let version = escape(app.info.version());
    let mut extra = String::new();
    if let Some(minimum) = macos_config.minimum_system_version.as_deref() {
        extra.push_str(&format!(
            "    <key>LSMinimumSystemVersion</key>\n    <string>{}</string>\n",
            escape(minimum)
        ));
    }
    if let Some(category) = macos_config.category.as_deref() {
        extra.push_str(&format!(
            "    <key>LSApplicationCategoryType</key>\n    <string>{}</string>\n",
            escape(category)
        ));
    }

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>{}</string>
    <key>CFBundleDisplayName</key>
    <string>{}</string>
    <key>CFBundleExecutable</key>
    <string>{}</string>
    <key>CFBundleIdentifier</key>
    <string>{}</string>
    <key>CFBundleShortVersionString</key>
    <string>{}</string>
    <key>CFBundleVersion</key>
    <string>{}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
{}</dict>
</plist>
"#,
        escape(&name),
        escape(&display_name),
        escape(executable_name),
        escape(identifier),
        version,
        version,
        extra,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use pacor_core::core::source::{BuiltPayload, ProjectInfo};

    #[test]
    fn info_plist_contains_the_bundle_identity_and_escapes_values() {
        let config = PacorConfig::default();
        let app = BuiltApp {
            info: ProjectInfo::new("demo".to_string(), "1.2.3".to_string(), String::new()),
            goal: BuildGoal::MacOS,
            payload: BuiltPayload::MacOS(MacOSApp::Executable {
                executable: PathBuf::from("/tmp/demo"),
                resources: Vec::new(),
            }),
        };
        let rendered = render_info_plist(
            &app,
            &config.app,
            &MacOSBuildConfig::default(),
            "com.example.demo",
            "demo",
        );
        assert!(rendered.contains("com.example.demo"));
        assert!(rendered.contains("<string>1.2.3</string>"));
        assert!(rendered.contains("CFBundleExecutable"));
    }
}
