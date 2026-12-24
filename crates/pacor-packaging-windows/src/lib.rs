//! Windows target packager: NSIS/MSI installers and a portable ZIP archive.
//!
//! This module implements the `TargetPackager` trait. It consumes a
//! [`BuiltApp`] from any project source and never runs a framework build
//! command. Every artifact gets a `.sha1` file next to it.
//!
//! Signing order is part of the format contract: the executable is signed
//! before NSIS embeds it, and every installer is signed before its checksum is
//! written.

#[macro_use]
extern crate tracing;

mod msi;
mod nsis;
mod signing;

#[cfg(test)]
pub(crate) mod test_support;

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};

use pacor_core::{
    config::{InstallerFormat, PacorConfig, WindowsConfig},
    core::{
        arch::Arch,
        source::{
            BuildGoal, BuildRequest, BuiltApp, BuiltPayload, TargetPackager, WindowsApp,
            install_resources,
        },
    },
    error::{ConfigurationError, PlatformError},
    platforms::{BuildArtifact, Platform},
    utils::{
        archive::create_zip_archive_under,
        command::CommandOutputMode,
        downloader::download_file,
        fs::{copy_dir, ensure_directory_exists, write_file_atomically},
    },
};

use crate::msi::MsiBuilder;
use crate::nsis::NsisBuilder;

/// packages a built Windows application.
pub struct WindowsBuilder<'a> {
    config: &'a PacorConfig,
    windows_config: &'a WindowsConfig,

    project_root: PathBuf,
    output_directory: PathBuf,
    tools_dir: PathBuf,
    target_arch: Arch,
}

impl<'a> WindowsBuilder<'a> {
    /// Create the packager from the configuration.
    pub fn new(config: &'a PacorConfig) -> Result<Self> {
        static DEFAULT_WINDOWS_CONFIG: std::sync::OnceLock<WindowsConfig> =
            std::sync::OnceLock::new();
        let windows_config = config
            .platforms
            .windows
            .as_ref()
            .unwrap_or_else(|| DEFAULT_WINDOWS_CONFIG.get_or_init(WindowsConfig::default));

        if !windows_config.is_enabled() {
            return Err(ConfigurationError::PlatformNotEnabled {
                platform: "Windows".to_string(),
            }
            .into());
        }

        let project_root = config.project_root()?;
        let output_directory = config.output_dir()?;
        let target_arch = Arch::current()?;
        let tools_dir = pacor_core::tools::platform_cache_dir(Platform::Windows).ok_or(
            PlatformError::BuildFailed {
                platform: "Windows".to_string(),
                reason: "Failed to get user config directory".to_string(),
            },
        )?;

        info!(
            arch = %target_arch,
            output_dir = %output_directory.display(),
            tools_dir = %tools_dir.display(),
            "Initializing Windows packager"
        );

        Ok(Self {
            config,
            windows_config,
            project_root,
            output_directory,
            tools_dir,
            target_arch,
        })
    }

    /// Validate platform-only prerequisites and return the one build goal.
    fn validate_platform(&self) -> Result<()> {
        // The WiX toolset is a sizeable download; say so instead of surprising
        // the user in the middle of a build.
        if matches!(self.windows_config.installer_format(), InstallerFormat::Msi)
            && !MsiBuilder::is_cached(&self.tools_dir)
        {
            info!(
                path = %MsiBuilder::cache_dir(&self.tools_dir).display(),
                "The pinned WiX toolset will be downloaded by the next MSI build"
            );
        }

        if self.should_sign_binaries() {
            signing::Signer::resolve(self.windows_config)?;
        }

        Ok(())
    }

    /// Present a Windows payload or explain the contract mismatch.
    fn payload<'b>(&self, app: &'b BuiltApp) -> Result<&'b WindowsApp> {
        match &app.payload {
            BuiltPayload::Windows(payload) => Ok(payload),
            _ => bail!("Windows packager received a non-Windows built app"),
        }
    }

    /// Put the declared resources into an owned staging tree.
    ///
    /// Flutter's build tree is used directly when it has no configured resources.
    /// A Cargo output has resources, so both the executable and resources are
    /// staged before installers and the portable ZIP are built from it.
    fn stage_payload(&self, app: &WindowsApp) -> Result<(Option<tempfile::TempDir>, PathBuf)> {
        if app.resources.is_empty() {
            return Ok((None, app.root.clone()));
        }

        let staging = tempfile::TempDir::with_prefix("pacor_windows_payload")?;
        let root = staging.path().to_path_buf();
        copy_dir(&app.root, &root)?;
        install_resources(&app.resources, &root)?;
        Ok((Some(staging), root))
    }

    fn build_nsis_installer(
        &self,
        app: &BuiltApp,
        payload: &WindowsApp,
        root: &Path,
        executable_name: &str,
        command_output_mode: &CommandOutputMode,
    ) -> Result<BuildArtifact> {
        let nsis_install_dir = self
            .tools_dir
            .join("nsis")
            .join(pacor_core::tools::TEMPLATE_REF);
        let icon_path = self.required_icon(payload)?;
        let copyright = payload.copyright_fallback.clone().unwrap_or_default();

        let builder = NsisBuilder::new(
            &self.config.app,
            &self.project_root,
            &app.info,
            &nsis_install_dir,
            executable_name,
            &icon_path,
            &copyright,
        );
        builder.build(
            app.info.name(),
            app.info.version(),
            &self.target_arch,
            root,
            &self.output_directory,
            command_output_mode,
        )
    }

    fn build_msi_installer(
        &self,
        app: &BuiltApp,
        payload: &WindowsApp,
        root: &Path,
        executable_name: &str,
        command_output_mode: &CommandOutputMode,
    ) -> Result<Vec<BuildArtifact>> {
        let wix_dir = MsiBuilder::cache_dir(&self.tools_dir);
        let icon_path = self.required_icon(payload)?;

        let builder = MsiBuilder::new(
            &self.config.app,
            self.windows_config,
            &app.info,
            &self.target_arch,
            &wix_dir,
            &icon_path,
            executable_name,
        );

        builder.build(root, &self.output_directory, command_output_mode)
    }

    /// Download and cache the Windows default icon from the tools main branch.
    fn default_icon(&self) -> Result<PathBuf> {
        let path = self
            .tools_dir
            .join("icons")
            .join(pacor_core::tools::TEMPLATE_REF)
            .join("app.ico");
        if path.is_file() {
            return Ok(path);
        }

        let url = pacor_core::tools::windows_default_icon_url();
        info!(url = %url, "Downloading the default Windows icon");
        let data = download_file(&url)?;
        write_file_atomically(&path, &data)?;
        Ok(path)
    }

    fn required_icon(&self, payload: &WindowsApp) -> Result<PathBuf> {
        let configured = match self.windows_config.icon_directory.as_ref() {
            Some(directory) => {
                let directory = if directory.is_absolute() {
                    directory.clone()
                } else {
                    self.project_root.join(directory)
                };
                Some(pacor_core::core::icon::find_native_icon(
                    &directory, "ico", "app.ico",
                )?)
            }
            None => None,
        };
        let icon = match configured {
            Some(icon) => icon,
            None => match payload.installer_icon.as_ref() {
                Some(icon) if icon.is_file() => icon.clone(),
                _ => self.default_icon()?,
            },
        };
        if !icon.is_file() {
            bail!("Windows installer icon does not exist: {}", icon.display());
        }
        Ok(icon)
    }

    fn build_portable_archive(&self, app: &BuiltApp, root: &Path) -> Result<BuildArtifact> {
        info!("Creating portable ZIP archive...");

        let artifact_name = pacor_core::packaging::artifact_name(
            app.info.name(),
            app.info.version(),
            &self.target_arch,
            "portable",
            "zip",
        );
        let zip_path = self.output_directory.join(artifact_name);
        let archive_root = pacor_core::packaging::artifact_base_name(
            app.info.name(),
            app.info.version(),
            &self.target_arch,
        );

        create_zip_archive_under(root, Some(&archive_root), &zip_path)?;
        debug!(source = %root.display(), archive = %zip_path.display(), root = %archive_root, "ZIP archive created");

        let artifact = pacor_core::packaging::create_artifact_with_checksum(zip_path)?;
        info!(path = %artifact.file().display(), "Portable archive created");
        Ok(artifact)
    }

    fn build_installers(
        &self,
        app: &BuiltApp,
        payload: &WindowsApp,
        root: &Path,
        executable_name: &str,
        command_output_mode: &CommandOutputMode,
    ) -> Result<Vec<BuildArtifact>> {
        match self.windows_config.installer_format() {
            InstallerFormat::Nsis => Ok(vec![self.build_nsis_installer(
                app,
                payload,
                root,
                executable_name,
                command_output_mode,
            )?]),
            InstallerFormat::Msi => {
                self.build_msi_installer(app, payload, root, executable_name, command_output_mode)
            }
        }
    }

    fn should_sign_binaries(&self) -> bool {
        self.windows_config.signing_tool_path().is_some()
            || self.windows_config.certificate_path().is_some()
    }

    fn signer(&self) -> Result<Option<signing::Signer<'_>>> {
        if !self.should_sign_binaries() {
            debug!("Code signing disabled: no certificate or tool configured");
            return Ok(None);
        }
        Ok(Some(signing::Signer::resolve(self.windows_config)?))
    }
}

impl TargetPackager for WindowsBuilder<'_> {
    fn plan(
        &self,
        _source: &dyn pacor_core::core::source::ProjectSource,
        _request: &BuildRequest,
    ) -> Result<Vec<BuildGoal>> {
        self.validate_platform()?;
        Ok(vec![BuildGoal::Windows])
    }

    fn package(&self, app: &BuiltApp, request: &BuildRequest) -> Result<Vec<BuildArtifact>> {
        info!("Starting Windows bundle build...");

        let payload = self.payload(app)?;
        pacor_core::packaging::prepare_output_directory(&self.output_directory)?;
        ensure_directory_exists(&self.output_directory)?;

        let executable = payload.executable.as_path();
        if !executable.is_file() {
            bail!("application executable not found: {}", executable.display());
        }
        let executable_name = executable
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| anyhow!("application executable has no usable file name"))?
            .to_string();

        let (_staging, root) = self.stage_payload(payload)?;
        // Sign the staged copy, not the source: with configured resources the
        // source tree was copied, and the installers embed the staged bytes.
        let staged_executable = root.join(&executable_name);

        if let Some(signer) = self.signer()? {
            signer.sign(&staged_executable, &request.command_output)?;
        }

        let mut artifacts = self.build_installers(
            app,
            payload,
            &root,
            &executable_name,
            &request.command_output,
        )?;
        if let Some(signer) = self.signer()? {
            for artifact in &mut artifacts {
                signer.sign(artifact.file(), &request.command_output)?;
                *artifact =
                    pacor_core::packaging::create_artifact_with_checksum(artifact.file().clone())?;
            }
        }

        if self.windows_config.is_portable_build_enabled() {
            artifacts.push(self.build_portable_archive(app, &root)?);
        }

        info!("Windows bundle build completed successfully");
        Ok(artifacts)
    }

    fn artifact_suffixes(&self) -> &'static [&'static str] {
        &[".msi", ".exe", ".zip"]
    }
}
