//! Configuration model and loader for `pacor`.
//!
//! A single `pacor.toml` file describes every supported platform. All platform
//! sections are always compiled and parsed, regardless of the host, so the same
//! file can be used on macOS, Linux and Windows; `pacor build --target <os>`
//! selects which section is consumed.

pub mod android;
pub mod app;
pub mod build;
pub mod linux;
pub mod macos;
pub mod project;
pub mod windows;

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use android::{AndroidConfig, AndroidPackageFormat};
pub use app::{AppConfig, AppMetadata};
pub use build::{BuildMode, BuildOptions};
pub use linux::{DebianConfig, LinuxConfig, LinuxIcon, LinuxPackageFormat};
pub use macos::MacOSBuildConfig;
pub use project::{CargoConfig, ProjectConfig, ProjectKindSetting, ResourceSpec};
pub use windows::{InstallerFormat, NsisInstallMode, WindowsConfig};

use crate::core::freedesktop::CategoryProblem;
use crate::error::{ConfigurationError, Error, Result};
use crate::utils::fs::package_relative_path;

/// The default configuration file name looked up from the working directory upward.
pub const CONFIG_FILE_NAME: &str = "pacor.toml";

/// Commented template written by `pacor init`.
pub const CONFIG_TEMPLATE: &str = include_str!("template.toml");

/// Serde default used by platform sections that are implicitly enabled.
pub(crate) fn default_enabled() -> bool {
    true
}

/// Platform-specific configuration sections.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macos: Option<MacOSBuildConfig>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<WindowsConfig>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android: Option<AndroidConfig>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux: Option<LinuxConfig>,
}

/// Find the nearest directory containing `pacor.toml`, walking upward from the
/// current directory. Project discovery no longer depends on a framework marker.
fn project_root() -> Result<PathBuf> {
    let start = std::env::current_dir().map_err(|error| {
        Error::Configuration(ConfigurationError::ValidationFailed {
            field: "project_root".to_string(),
            reason: format!("failed to get the current directory: {error}"),
        })
    })?;
    let mut current = Some(start.as_path());
    while let Some(directory) = current {
        if directory.join(CONFIG_FILE_NAME).is_file() {
            return Ok(directory.to_path_buf());
        }
        current = directory.parent();
    }

    Err(Error::Configuration(ConfigurationError::ValidationFailed {
        field: "project_root".to_string(),
        reason: format!(
            "no `{CONFIG_FILE_NAME}` found from {} upward; run `pacor init` in the project root",
            start.display()
        ),
    }))
}

/// Directory a configuration file describes: the one it lives in.
///
/// `--config` may name a file anywhere, and every relative path in it
/// (`build.output_dir`, `platforms.linux.deb.files`, `keystore_file`, …) belongs to
/// that project. Resolving them against the process working directory instead made
/// `pacor clean --config ../other/pacor.toml` run against the project the shell
/// happened to be in.
fn configuration_root(config_path: &Path) -> Result<PathBuf> {
    let directory = match config_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };

    std::path::absolute(directory).map_err(|error| {
        Error::Configuration(ConfigurationError::ValidationFailed {
            field: "config_path".to_string(),
            reason: format!("failed to resolve {}: {error}", directory.display()),
        })
    })
}

/// Root configuration.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PacorConfig {
    pub app: AppConfig,
    #[serde(default)]
    pub project: ProjectConfig,
    #[serde(default)]
    pub build: BuildOptions,
    #[serde(default)]
    pub platforms: PlatformsConfig,
    /// Directory every relative path in this configuration is resolved against.
    ///
    /// Not part of the file: it is the directory the file was read from (or the
    /// discovered Flutter project root when none was named). Keeping it here is what
    /// lets an explicit `--config` describe a project other than the one the shell is
    /// in.
    #[serde(skip)]
    root: PathBuf,
}

impl PacorConfig {
    /// Load the configuration from an explicit path, or from the project root.
    ///
    /// Both locations must contain a file. An explicit path was always required
    /// because falling back to the defaults hid a mistyped `--config`; the
    /// default location is required for the same reason, and because the
    /// built-in defaults are demo values. A build that silently used them
    /// packaged the wrong application identity.
    pub fn load_from(explicit_path: Option<&Path>) -> Result<Self> {
        match explicit_path {
            Some(path) => {
                let config = Self::from_file(path)?;
                Self::finish(config, configuration_root(path)?)
            }
            None => {
                let root = project_root()?;
                Self::load_from_project_root(&root)
            }
        }
    }

    /// Read and validate the default configuration in `root`.
    ///
    /// Split from [`Self::load_from`] so the missing-file error can be tested
    /// without changing the process working directory.
    fn load_from_project_root(root: &Path) -> Result<Self> {
        let path = root.join(CONFIG_FILE_NAME);
        let config = Self::from_file(&path).map_err(|error| match error {
            Error::Configuration(ConfigurationError::FileNotFound { .. }) => {
                Error::Configuration(ConfigurationError::DefaultConfigNotFound {
                    path: path.clone(),
                })
            }
            other => other,
        })?;

        Self::finish(config, root.to_path_buf())
    }

    /// Apply the environment overrides, record the project root and validate.
    fn finish(mut config: Self, root: PathBuf) -> Result<Self> {
        config.root = root;
        let config = config.apply_environment()?;
        config.validate()?;
        Ok(config)
    }

    /// Read and parse one configuration file.
    fn from_file(path: &Path) -> Result<Self> {
        let content = std::fs::read_to_string(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Error::Configuration(ConfigurationError::FileNotFound {
                    path: path.to_path_buf(),
                })
            } else {
                Error::Configuration(ConfigurationError::InvalidFormat {
                    file: path.to_path_buf(),
                    reason: format!("failed to read file: {error}"),
                })
            }
        })?;

        toml::from_str(&content).map_err(|error| {
            Error::Configuration(ConfigurationError::InvalidFormat {
                file: path.to_path_buf(),
                reason: format!("invalid TOML: {error}"),
            })
        })
    }

    /// Apply the small, explicit set of environment overrides.
    ///
    /// Secrets are intentionally *not* handled here: they are resolved lazily by
    /// the platform accessors so they never end up in a serialized config.
    pub fn apply_environment(mut self) -> Result<Self> {
        if let Ok(output_dir) = std::env::var("PACOR_OUTPUT_DIR") {
            self.build.output_dir = output_dir;
        }

        if let Ok(mode) = std::env::var("PACOR_BUILD_MODE") {
            self.build.mode = mode.parse().map_err(|reason| {
                Error::Configuration(ConfigurationError::ValidationFailed {
                    field: "PACOR_BUILD_MODE".to_string(),
                    reason,
                })
            })?;
        }

        Ok(self)
    }

    /// Validate the configuration for consistency and completeness.
    pub fn validate(&self) -> Result<()> {
        self.app.validate()?;

        if self.build.output_dir.trim().is_empty() {
            return Err(Error::Configuration(ConfigurationError::MissingRequired {
                field: "build.output_dir".to_string(),
            }));
        }

        if let Some(reason) = Self::output_dir_problem(&self.build.output_dir) {
            return Err(Error::Configuration(ConfigurationError::ValidationFailed {
                field: "build.output_dir".to_string(),
                reason: format!("`{}` {reason}", self.build.output_dir),
            }));
        }

        self.validate_desktop_entry()?;
        self.validate_debian_files()?;

        Ok(())
    }

    /// Validate `[platforms.linux.deb].files`.
    ///
    /// The targets are paths inside the package root, so a `..` component would
    /// write to wherever the build happens to run — outside the package being
    /// assembled and, for a project that came from somewhere else, into the
    /// packager's own files. Rejecting it here names the offending entry before any
    /// of the build has run.
    fn validate_debian_files(&self) -> Result<()> {
        let Some(deb) = self
            .platforms
            .linux
            .as_ref()
            .and_then(|linux| linux.deb.as_ref())
        else {
            return Ok(());
        };

        for target in deb.files().values() {
            if let Err(problem) = package_relative_path(target) {
                return Err(Error::Configuration(ConfigurationError::ValidationFailed {
                    field: "platforms.linux.deb.files".to_string(),
                    reason: format!("`{}` {problem}", target.display()),
                }));
            }
        }

        Ok(())
    }

    /// Validate `[platforms.linux.desktop]`.
    ///
    /// A desktop entry without a main category cannot be placed in any menu, so
    /// that is fatal. Missing *related* categories are only deviations from the
    /// registry's suggestions, so they are reported as warnings.
    fn validate_desktop_entry(&self) -> Result<()> {
        let Some(desktop) = self
            .platforms
            .linux
            .as_ref()
            .and_then(|linux| linux.desktop.as_ref())
        else {
            return Ok(());
        };

        for problem in desktop.category_problems() {
            match problem {
                CategoryProblem::MissingMainCategory { .. } => {
                    return Err(Error::Configuration(ConfigurationError::ValidationFailed {
                        field: "platforms.linux.desktop.categories".to_string(),
                        reason: problem.to_string(),
                    }));
                }
                CategoryProblem::UnrelatedAdditional { .. } => {
                    warn!("`platforms.linux.desktop.categories`: {problem}");
                }
            }
        }

        Ok(())
    }

    /// Directory the configuration describes: the directory of `pacor.toml`.
    ///
    /// For `--config` that is the file's own directory; without one it is the
    /// nearest directory from the working directory upward that holds `pacor.toml`.
    /// Every source and packager resolves its paths against this one.
    pub fn project_root(&self) -> Result<PathBuf> {
        if self.root.as_os_str().is_empty() {
            project_root()
        } else {
            Ok(self.root.clone())
        }
    }

    /// Why `output_dir` cannot be the artifact directory, if it cannot be.
    ///
    /// The directory is removed wholesale by `pacor clean`, so it has to stay
    /// inside the project: an absolute path could point at the home directory,
    /// `..` could leave the project, and `.` is the project itself.
    fn output_dir_problem(output_dir: &str) -> Option<&'static str> {
        if output_dir.trim().is_empty() {
            return Some("must not be empty");
        }

        let path = Path::new(output_dir);
        if path.is_absolute() {
            return Some("must be relative to the project root");
        }

        let mut first_component: Option<&std::ffi::OsStr> = None;
        for component in path.components() {
            match component {
                Component::Prefix(_) | Component::RootDir => {
                    return Some("must be relative to the project root");
                }
                Component::ParentDir => return Some("must not contain `..`"),
                Component::CurDir => {}
                Component::Normal(name) => {
                    first_component.get_or_insert(name);
                }
            }
        }

        let Some(first_component) = first_component else {
            return Some("must not be the project root itself");
        };

        // The artifacts have to survive the run that produced them. Two directories below the
        // project root are deleted wholesale afterwards: `build/` by the `flutter clean` that
        // follows every build, and `tmp/` by the backends' own cleanup step, which is where
        // `--split-debug-info` writes. An output directory inside either one is deleted after
        // the artifacts are written, and the build then prints success with paths that no
        // longer exist - measured with `output_dir = "tmp"`: exit code 0, "Build Completed
        // Successfully", and both listed files gone.
        if first_component == std::ffi::OsStr::new("build") {
            return Some(
                "must not be inside Flutter's `build/` directory, which `flutter clean` removes \
                 after every build",
            );
        }

        if first_component == std::ffi::OsStr::new("tmp") {
            return Some(
                "must not be inside the project's `tmp/` directory, which the cleanup step \
                 removes after every build (it holds the split debug symbols)",
            );
        }

        None
    }

    /// Absolute output directory for produced artifacts.
    pub fn output_dir(&self) -> Result<PathBuf> {
        if let Some(reason) = Self::output_dir_problem(&self.build.output_dir) {
            return Err(Error::Configuration(ConfigurationError::ValidationFailed {
                field: "build.output_dir".to_string(),
                reason: format!("`{}` {reason}", self.build.output_dir),
            }));
        }

        Ok(self.project_root()?.join(&self.build.output_dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_template_parses_and_validates() {
        let config: PacorConfig =
            toml::from_str(CONFIG_TEMPLATE).expect("pacor.toml template must be valid TOML");
        config
            .validate()
            .expect("pacor.toml template must be valid");
    }

    #[test]
    fn shipped_template_round_trips() {
        let config: PacorConfig = toml::from_str(CONFIG_TEMPLATE).unwrap();
        let serialized =
            toml::to_string_pretty(&config).expect("effective config must be serializable");
        let reparsed: PacorConfig = toml::from_str(&serialized).unwrap();
        assert_eq!(
            reparsed.app.default_locale, config.app.default_locale,
            "round-trip must preserve the default locale"
        );
    }

    #[test]
    fn minimal_config_uses_defaults() {
        let config: PacorConfig = toml::from_str(
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            [app.i18n.en-US]
            publisher = "p"
            "#,
        )
        .expect("minimal config must parse");
        config.validate().expect("minimal config must be valid");
        assert!(config.platforms.linux.is_none());
    }

    #[test]
    fn a_desktop_entry_without_a_main_category_fails_validation() {
        let config: PacorConfig = toml::from_str(
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            [app.i18n.en-US]
            publisher = "p"
            [platforms.linux.desktop]
            categories = [{ Additional = "FileTools" }]
            "#,
        )
        .unwrap();

        let error = config.validate().unwrap_err().to_string();
        assert!(
            error.contains("platforms.linux.desktop.categories"),
            "{error}"
        );
        assert!(error.contains("main category"), "{error}");
    }

    /// `categories = []` is the same defect as a list of additional categories only: no
    /// main category means no menu the entry can appear in. It used to validate, and the
    /// installed package then carried a desktop file no menu lists.
    #[test]
    fn an_empty_category_list_fails_validation() {
        let config: PacorConfig = toml::from_str(
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            [app.i18n.en-US]
            publisher = "p"
            [platforms.linux.desktop]
            categories = []
            "#,
        )
        .unwrap();

        let error = config.validate().unwrap_err().to_string();
        assert!(
            error.contains("platforms.linux.desktop.categories"),
            "{error}"
        );
        assert!(error.contains("`Categories` is empty"), "{error}");
    }

    #[test]
    fn a_paired_desktop_entry_passes_validation() {
        let config: PacorConfig = toml::from_str(
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            [app.i18n.en-US]
            publisher = "p"
            [platforms.linux.desktop]
            categories = [{ Main = "Utility" }, { Additional = "FileTools" }]
            "#,
        )
        .unwrap();

        config.validate().unwrap();
    }

    /// `files` copies into the directory that becomes the package, so a target that
    /// walks back out of it writes wherever the build happens to run instead.
    #[test]
    fn a_deb_files_target_may_not_leave_the_package_root() {
        for target in ["../etc/passwd", "/usr/../../etc/passwd", "usr/./../../x"] {
            let config: PacorConfig = toml::from_str(&format!(
                r#"
                [app]
                default_locale = "en-US"
                url = "https://example.com"
                [app.i18n.en-US]
                publisher = "p"
                [platforms.linux.deb]
                files = {{ "LICENSE" = "{target}" }}
                "#
            ))
            .unwrap();

            let error = config.validate().unwrap_err().to_string();
            assert!(
                error.contains("platforms.linux.deb.files"),
                "{target}: {error}"
            );
            assert!(error.contains(target), "{target}: {error}");
        }
    }

    #[test]
    fn a_deb_files_target_inside_the_package_passes_validation() {
        for target in [
            "/usr/share/doc/demo/LICENSE",
            "usr/share/demo/data.json",
            "./usr/bin/tool",
        ] {
            let config: PacorConfig = toml::from_str(&format!(
                r#"
                [app]
                default_locale = "en-US"
                url = "https://example.com"
                [app.i18n.en-US]
                publisher = "p"
                [platforms.linux.deb]
                files = {{ "LICENSE" = "{target}" }}
                "#
            ))
            .unwrap();

            config
                .validate()
                .unwrap_or_else(|error| panic!("{target} must be accepted: {error}"));
        }
    }
    #[test]
    fn all_platform_sections_parse_on_any_host() {
        let config: PacorConfig = toml::from_str(
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            [app.i18n.en-US]
            publisher = "p"
            [platforms.linux]
            formats = ["deb"]
            [platforms.windows]
            installer_format = { nsis = "user" }
            [platforms.macos]
            minimum_system_version = "10.14"
            [platforms.android]
            target_abi = ["arm64-v8a"]
            "#,
        )
        .expect("every platform section must be parseable on any host");
        assert!(config.platforms.linux.is_some());
        assert!(config.platforms.windows.is_some());
        assert!(config.platforms.macos.is_some());
        assert!(config.platforms.android.is_some());
    }

    /// A key serde does not know is a configuration error, not a silent default.
    ///
    /// Nothing used to reject them: `installer = "msi"` (instead of `installer_format`)
    /// produced an NSIS installer, `output_dirr = "out"` wrote to `dist`, and the
    /// `upgrade_code` the template used to document was dropped, so the MSI fell back to a
    /// derived `UpgradeCode`. A build succeeded in every one of those cases.
    #[test]
    fn an_unknown_key_in_any_section_is_an_error() {
        for document in [
            "[app]\ntypo = 1",
            "[app.i18n.en-US]\ntypo = 1",
            "[build]\ntypo = 1",
            "[platforms]\ntypo = 1",
            "[platforms.linux]\ntypo = 1",
            "[platforms.linux.deb]\ntypo = 1",
            "[platforms.linux.desktop]\ntypo = 1",
            "[platforms.windows]\ntypo = 1",
            "[platforms.macos]\ntypo = 1",
            "[platforms.android]\ntypo = 1",
        ] {
            let error = toml::from_str::<PacorConfig>(document)
                .expect_err(&format!("{document} must be rejected"))
                .to_string();

            assert!(error.contains("unknown field"), "{document}: {error}");
            assert!(error.contains("typo"), "{document}: {error}");
        }
    }
    #[test]
    fn an_absolute_output_directory_is_rejected() {
        let config = config_with_output_dir("/tmp/pacor-artifacts");

        let error = config.validate().unwrap_err().to_string();
        assert!(error.contains("build.output_dir"), "{error}");
        assert!(error.contains("relative to the project root"), "{error}");
    }

    #[test]
    fn an_output_directory_that_leaves_the_project_is_rejected() {
        for output_dir in ["..", "../dist", "artifacts/../../dist"] {
            let config = config_with_output_dir(output_dir);

            let error = config.validate().unwrap_err().to_string();
            assert!(
                error.contains("must not contain `..`"),
                "{output_dir}: {error}"
            );
        }
    }

    #[test]
    fn the_project_root_is_not_a_valid_output_directory() {
        for output_dir in [".", "./", ""] {
            let config = config_with_output_dir(output_dir);

            let error = config.validate().unwrap_err().to_string();
            assert!(error.contains("build.output_dir"), "{output_dir}: {error}");
        }
    }

    /// The build runs `flutter clean` after packaging, which deletes `build/`. An output
    /// directory inside it is therefore gone by the time the paths are printed.
    #[test]
    fn an_output_directory_inside_flutters_build_directory_is_rejected() {
        for output_dir in [
            "build",
            "build/dist",
            "./build/artifacts",
            "build/nested/out",
        ] {
            let error = config_with_output_dir(output_dir)
                .validate()
                .unwrap_err()
                .to_string();

            assert!(error.contains("build.output_dir"), "{output_dir}: {error}");
            assert!(error.contains("flutter clean"), "{output_dir}: {error}");
        }
    }

    /// `tmp/` holds the `--split-debug-info` output and the cleanup step deletes the
    /// directory wholesale, so an output directory inside it is removed after the artifacts
    /// are written. Measured before this guard existed: exit code 0, "Build Completed
    /// Successfully", and both printed paths gone.
    #[test]
    fn an_output_directory_inside_the_symbols_directory_is_rejected() {
        for output_dir in ["tmp", "tmp/dist", "./tmp/artifacts", "tmp/nested/out"] {
            let error = config_with_output_dir(output_dir)
                .validate()
                .unwrap_err()
                .to_string();

            assert!(error.contains("build.output_dir"), "{output_dir}: {error}");
            assert!(error.contains("`tmp/`"), "{output_dir}: {error}");
        }
    }
    #[test]
    fn a_plain_relative_output_directory_is_accepted() {
        for output_dir in ["dist", "./dist", "artifacts/linux"] {
            config_with_output_dir(output_dir)
                .validate()
                .unwrap_or_else(|error| panic!("{output_dir} must be accepted: {error}"));
        }
    }

    #[test]
    fn output_dir_refuses_an_escaping_path_before_resolving_the_project() {
        let error = config_with_output_dir("../dist")
            .output_dir()
            .unwrap_err()
            .to_string();

        assert!(error.contains("must not contain `..`"), "{error}");
    }

    fn config_with_output_dir(output_dir: &str) -> PacorConfig {
        let mut config: PacorConfig = toml::from_str(
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            [app.i18n.en-US]
            publisher = "p"
            "#,
        )
        .expect("minimal config must parse");
        config.build.output_dir = output_dir.to_string();
        config
    }

    #[test]
    fn an_explicit_configuration_path_that_does_not_exist_is_an_error() {
        let temp = tempfile::TempDir::new().unwrap();
        let missing = temp.path().join("absent").join(CONFIG_FILE_NAME);

        let error = PacorConfig::load_from(Some(&missing))
            .unwrap_err()
            .to_string();

        assert!(error.contains("Configuration file not found"), "{error}");
        assert!(error.contains(&missing.display().to_string()), "{error}");
    }

    #[test]
    fn a_missing_configuration_in_the_project_root_is_an_error() {
        let temp = tempfile::TempDir::new().unwrap();
        let expected = temp.path().join(CONFIG_FILE_NAME);

        let error = PacorConfig::load_from_project_root(temp.path())
            .unwrap_err()
            .to_string();

        assert!(error.contains("Configuration file not found"), "{error}");
        assert!(error.contains(&expected.display().to_string()), "{error}");
        assert!(error.contains("pacor init"), "{error}");
    }

    #[test]
    fn a_configuration_in_the_project_root_is_read() {
        let temp = tempfile::TempDir::new().unwrap();
        std::fs::write(
            temp.path().join(CONFIG_FILE_NAME),
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            [app.i18n.en-US]
            publisher = "p"
            "#,
        )
        .unwrap();

        let config = PacorConfig::load_from_project_root(temp.path()).unwrap();

        assert_eq!(config.app.url(), "https://example.com");
    }

    #[test]
    fn an_explicit_configuration_path_is_read_without_a_flutter_project() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join(CONFIG_FILE_NAME);
        std::fs::write(
            &path,
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            [app.i18n.en-US]
            publisher = "p"
            [build]
            output_dir = "artifacts"
            "#,
        )
        .unwrap();

        let config = PacorConfig::load_from(Some(&path)).unwrap();

        assert_eq!(config.build.output_dir, "artifacts");
    }

    /// `--config` may name a file outside the working directory's project, and every
    /// relative path in it belongs to that file's directory. It used to apply the file to
    /// whichever project the shell was in, so `pacor clean --config ../other/pacor.toml`
    /// removed the *current* project's build directory.
    #[test]
    fn the_configuration_file_directory_is_the_project_root() {
        let temp = tempfile::TempDir::new().unwrap();
        let project = temp.path().join("other-project");
        std::fs::create_dir_all(&project).unwrap();
        let path = project.join(CONFIG_FILE_NAME);
        std::fs::write(
            &path,
            r#"
            [app]
            default_locale = "en-US"
            url = "https://example.com"
            [app.i18n.en-US]
            publisher = "p"
            "#,
        )
        .unwrap();

        let config = PacorConfig::load_from(Some(&path)).unwrap();
        let expected_root = std::path::absolute(&project).unwrap();

        assert_eq!(config.project_root().unwrap(), expected_root);
        assert_eq!(
            config.output_dir().unwrap(),
            expected_root.join("dist"),
            "`build.output_dir` is relative to the directory the configuration was read from"
        );
    }
    #[test]
    fn a_directory_named_like_a_configuration_file_is_an_error() {
        let temp = tempfile::TempDir::new().unwrap();

        let error = PacorConfig::load_from(Some(temp.path()))
            .unwrap_err()
            .to_string();

        assert!(error.contains("Invalid configuration format"), "{error}");
        assert!(
            error.contains(&temp.path().display().to_string()),
            "{error}"
        );
    }
}
