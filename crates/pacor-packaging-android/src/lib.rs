//! Android target packager for APK and Android App Bundle artifacts.
//!
//! Android is still produced only by the Flutter source; the Cargo source does
//! not claim this target. This packager receives the built APK/App Bundle
//! directories and handles signing, artifact naming, checksums and reporting.
//! It no longer invokes a framework build command.
//!
//! Android always builds release: the build mode is part of the file name
//! rather than of the output directory, so `[build] mode` does not apply here.
//! `[app.i18n]` does not apply either — neither artifact has an installer UI.

#[macro_use]
extern crate tracing;

mod apk;
mod bundle;
mod certificate;
mod jarsigner;
mod jdk;
mod signing;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use pacor_core::{
    config::{AndroidConfig, AndroidPackageFormat, PacorConfig},
    core::source::{
        AndroidApp, BuildGoal, BuildRequest, BuiltApp, BuiltPayload, ProjectSource, TargetPackager,
    },
    error::ConfigurationError,
    platforms::BuildArtifact,
    utils::command::CommandOutputMode,
};

pub use pacor_core::core::abi::TargetAbi;

/// Packager for Android APKs and/or an App Bundle.
pub struct AndroidBuilder<'a> {
    android_config: AndroidConfig,
    project_root: PathBuf,
    output_directory: PathBuf,
    _config: std::marker::PhantomData<&'a PacorConfig>,
}

impl<'a> AndroidBuilder<'a> {
    pub fn new(config: &'a PacorConfig) -> Result<Self> {
        let android_config = config.platforms.android.clone().unwrap_or_default();
        if !android_config.enabled {
            return Err(ConfigurationError::PlatformNotEnabled {
                platform: "Android".to_string(),
            }
            .into());
        }

        let project_root = config.project_root()?;
        let output_directory = config.output_dir()?;
        Ok(Self {
            android_config,
            project_root,
            output_directory,
            _config: std::marker::PhantomData,
        })
    }

    /// Validate platform configuration and signing tools.
    fn validate_platform(&self) -> Result<()> {
        validate_formats(&self.android_config)?;
        validate_abis(&self.android_config)?;

        if self.android_config.should_sign_apk() {
            if self.android_config.builds_apk() {
                signing::ApkSigner::resolve(&self.android_config, &self.project_root)?;
            }
            if self.android_config.builds_bundle() {
                jarsigner::BundleSigner::resolve(&self.android_config, &self.project_root)?;
            }
        }
        Ok(())
    }

    /// Compatibility name used by the existing tests and diagnostics.
    pub fn validate(&self) -> Result<()> {
        self.validate_platform()
    }

    fn payload<'b>(&self, app: &'b BuiltApp) -> Result<&'b AndroidApp> {
        match &app.payload {
            BuiltPayload::Android(payload) => Ok(payload),
            _ => anyhow::bail!("Android packager received a non-Android built app"),
        }
    }

    /// Copies every configured ABI's APK into the output directory, signing each
    /// one and generating its checksum.
    fn package_apks(
        &self,
        app: &BuiltApp,
        payload: &AndroidApp,
        command_output: &CommandOutputMode,
    ) -> Result<Vec<BuildArtifact>> {
        let signer = if self.android_config.should_sign_apk() {
            Some(signing::ApkSigner::resolve(
                &self.android_config,
                &self.project_root,
            )?)
        } else {
            None
        };

        let mut artifacts = Vec::with_capacity(self.android_config.target_abi.len());
        for abi in &self.android_config.target_abi {
            let source = apk::find_apk(&payload.apk_directory, abi, self.android_config.flavor())?;
            let target = self.output_directory.join(apk::artifact_file_name(
                app.info.name(),
                app.info.version(),
                abi,
            ));

            std::fs::copy(&source, &target).with_context(|| {
                format!(
                    "failed to copy {} to {}",
                    source.display(),
                    target.display()
                )
            })?;
            debug!(from = %source.display(), to = %target.display(), "Collected the APK for {abi}");

            match signer.as_ref() {
                Some(signer) => signer.sign(&target, command_output)?,
                None => self.report_apk_signer(&target),
            }

            artifacts.push(pacor_core::packaging::create_artifact_with_checksum(
                target,
            )?);
        }
        Ok(artifacts)
    }

    /// Copies the Android App Bundle into the output directory, signing it and
    /// generating its checksum.
    fn package_bundle(
        &self,
        app: &BuiltApp,
        payload: &AndroidApp,
        command_output: &CommandOutputMode,
    ) -> Result<BuildArtifact> {
        let source = bundle::find_bundle(&payload.bundle_directory, self.android_config.flavor())?;
        let target = self.output_directory.join(bundle::artifact_file_name(
            app.info.name(),
            app.info.version(),
        ));

        std::fs::copy(&source, &target).with_context(|| {
            format!(
                "failed to copy {} to {}",
                source.display(),
                target.display()
            )
        })?;
        debug!(from = %source.display(), to = %target.display(), "Collected the Android App Bundle");

        if self.android_config.should_sign_apk() {
            jarsigner::BundleSigner::resolve(&self.android_config, &self.project_root)?
                .sign(&target, command_output)?;
        } else {
            self.report_bundle_signer(&target);
        }

        Ok(pacor_core::packaging::create_artifact_with_checksum(
            target,
        )?)
    }

    fn report_apk_signer(&self, apk: &Path) {
        match signing::inspect_apk(&self.android_config, &self.project_root, apk) {
            certificate::Signer::Debug(subject) => warn!(
                apk = %apk.display(),
                "APK carries the Android debug certificate ({subject}); Google Play rejects it and a \
                 properly signed release cannot upgrade over it. Set \
                 `platforms.android.keystore_file` and `platforms.android.key_alias` to sign with \
                 your own key"
            ),
            certificate::Signer::Named(subject) => {
                info!(apk = %apk.display(), "APK signer: {subject}")
            }
            certificate::Signer::Unverified(reason) => {
                warn!(apk = %apk.display(), "apksigner could not verify the APK: {reason}")
            }
            certificate::Signer::Unknown => {
                debug!(apk = %apk.display(), "APK signer could not be inspected")
            }
        }
    }

    fn report_bundle_signer(&self, bundle: &Path) {
        match jarsigner::inspect_bundle(&self.android_config, bundle) {
            certificate::Signer::Debug(subject) => warn!(
                bundle = %bundle.display(),
                "App Bundle carries the Android debug certificate ({subject}); Google Play rejects \
                 it. Set `platforms.android.keystore_file` and `platforms.android.key_alias` to sign \
                 with your upload key"
            ),
            certificate::Signer::Named(subject) => {
                info!(bundle = %bundle.display(), "App Bundle signer: {subject}")
            }
            certificate::Signer::Unverified(reason) => warn!(
                bundle = %bundle.display(),
                "the App Bundle does not verify ({reason}); Google Play requires an upload-key \
                 signature. Set `platforms.android.keystore_file` to have pacor sign it"
            ),
            certificate::Signer::Unknown => {
                debug!(bundle = %bundle.display(), "App Bundle signer could not be inspected")
            }
        }
    }
}

impl TargetPackager for AndroidBuilder<'_> {
    fn plan(&self, _source: &dyn ProjectSource, _request: &BuildRequest) -> Result<Vec<BuildGoal>> {
        self.validate_platform()?;
        let mut goals = Vec::new();
        if self.android_config.builds_apk() {
            goals.push(BuildGoal::Android(AndroidPackageFormat::Apk));
        }
        if self.android_config.builds_bundle() {
            goals.push(BuildGoal::Android(AndroidPackageFormat::Aab));
        }
        Ok(goals)
    }

    fn package(&self, app: &BuiltApp, request: &BuildRequest) -> Result<Vec<BuildArtifact>> {
        self.validate_platform()?;
        pacor_core::packaging::prepare_output_directory(&self.output_directory)?;
        let payload = self.payload(app)?;

        match app.goal {
            BuildGoal::Android(AndroidPackageFormat::Apk) => {
                self.package_apks(app, payload, &request.command_output)
            }
            BuildGoal::Android(AndroidPackageFormat::Aab) => Ok(vec![self.package_bundle(
                app,
                payload,
                &request.command_output,
            )?]),
            _ => anyhow::bail!("Android packager received a non-Android build goal"),
        }
    }

    fn artifact_suffixes(&self) -> &'static [&'static str] {
        &[".apk", ".aab"]
    }
}

/// Rejects a configuration that would build nothing at all.
fn validate_formats(config: &AndroidConfig) -> std::result::Result<(), ConfigurationError> {
    if config.formats().is_empty() {
        return Err(ConfigurationError::ValidationFailed {
            field: "platforms.android.formats".to_string(),
            reason: "list at least one format, for example `formats = [\"apk\"]` (or \
                     `[\"apk\", \"aab\"]` to also publish on Google Play)"
                .to_string(),
        });
    }
    Ok(())
}

/// Rejects an ABI list that would make pacor package nothing.
fn validate_abis(config: &AndroidConfig) -> std::result::Result<(), ConfigurationError> {
    if config.target_abi.is_empty() {
        return Err(ConfigurationError::ValidationFailed {
            field: "platforms.android.target_abi".to_string(),
            reason: "list at least one ABI, for example `target_abi = [\"arm64-v8a\"]`".to_string(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_format_list_is_a_configuration_error() {
        let config: AndroidConfig = toml::from_str("formats = []").unwrap();
        let error = validate_formats(&config).unwrap_err().to_string();
        assert!(error.contains("platforms.android.formats"), "{error}");
        assert!(error.contains("at least one format"), "{error}");
    }

    #[test]
    fn an_empty_abi_list_is_a_configuration_error() {
        let config: AndroidConfig = toml::from_str("target_abi = []").unwrap();
        let error = validate_abis(&config).unwrap_err().to_string();
        assert!(error.contains("platforms.android.target_abi"), "{error}");
    }

    #[test]
    fn the_default_configuration_is_valid() {
        validate_formats(&AndroidConfig::default()).unwrap();
        validate_abis(&AndroidConfig::default()).unwrap();
    }
}
