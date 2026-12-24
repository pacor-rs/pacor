//! The contract between a project source and a target packager.
//!
//! A [`ProjectSource`] knows how one kind of project is built and what its
//! target-native build output is. A [`TargetPackager`] knows how one platform
//! turns that output into installers. Neither knows the other's concrete
//! implementation: the composition belongs in `pacor-packaging`.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use anyhow::{Context, Result, bail};

use crate::config::{AndroidPackageFormat, BuildMode, LinuxPackageFormat};
use crate::platforms::{BuildArtifact, Platform};
use crate::utils::command::CommandOutputMode;

/// The kind of project a source builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProjectKind {
    Flutter,
    Cargo,
}

impl ProjectKind {
    /// Every project kind, in a stable order.
    pub const ALL: [Self; 2] = [Self::Flutter, Self::Cargo];

    /// Canonical lowercase name used in configuration and diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Flutter => "flutter",
            Self::Cargo => "cargo",
        }
    }
}

impl fmt::Display for ProjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ProjectKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "flutter" => Ok(Self::Flutter),
            "cargo" => Ok(Self::Cargo),
            other => Err(format!(
                "invalid project kind `{other}` (expected one of: flutter, cargo)"
            )),
        }
    }
}

/// Project metadata read from the manifest that owns the app's name and version.
///
/// Display metadata (the localized application name, publisher and so on) lives
/// separately in [`crate::config::AppConfig`]; these values identify the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInfo {
    name: String,
    version: String,
    description: String,
}

impl ProjectInfo {
    /// Build the manifest-derived project metadata.
    pub fn new(name: String, version: String, description: String) -> Self {
        Self {
            name,
            version,
            description,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn description(&self) -> &str {
        &self.description
    }
}

/// One delivery format a target packager needs produced.
///
/// The format is part of the goal because Flutter's Linux build patches
/// different templates for AppImage and deb. A source that does not need a
/// per-format build may reuse its previous build, but the pipeline never
/// assumes that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildGoal {
    Linux(LinuxPackageFormat),
    MacOS,
    Windows,
    Android(AndroidPackageFormat),
}

impl BuildGoal {
    /// Target platform of this goal.
    pub fn platform(self) -> Platform {
        match self {
            Self::Linux(_) => Platform::Linux,
            Self::MacOS => Platform::MacOS,
            Self::Windows => Platform::Windows,
            Self::Android(_) => Platform::Android,
        }
    }
}

/// Per-invocation switches shared by every source and packager.
#[derive(Debug, Clone, Copy)]
pub struct BuildRequest {
    pub mode: BuildMode,
    pub use_existing_build: bool,
    pub command_output: CommandOutputMode,
}

/// A file or directory that must accompany the executable in every package.
///
/// `source` is a validated absolute path; `destination` is a normalised
/// relative path under the target's resource root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    source: PathBuf,
    destination: PathBuf,
}

impl Resource {
    pub fn new(source: PathBuf, destination: PathBuf) -> Self {
        Self {
            source,
            destination,
        }
    }

    pub fn source(&self) -> &std::path::Path {
        &self.source
    }

    pub fn destination(&self) -> &std::path::Path {
        &self.destination
    }
}

/// Copy one resource set under `root`, honoring each relative destination.
///
/// The caller has already validated the destinations; this is the single
/// implementation used by every target packager so no format can omit a
/// resource.
pub fn install_resources(resources: &[Resource], root: &std::path::Path) -> Result<()> {
    for resource in resources {
        let destination = root.join(resource.destination());
        if destination.exists() {
            bail!(
                "resource destination `{}` collides with a file already in {}",
                resource.destination().display(),
                root.display()
            );
        }

        if resource.source().is_dir() {
            crate::utils::fs::copy_dir(resource.source(), &destination).with_context(|| {
                format!(
                    "failed to copy resource directory {} to {}",
                    resource.source().display(),
                    destination.display()
                )
            })?;
        } else {
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create {}", parent.display()))?;
            }
            std::fs::copy(resource.source(), &destination).with_context(|| {
                format!(
                    "failed to copy resource {} to {}",
                    resource.source().display(),
                    destination.display()
                )
            })?;
        }
    }

    Ok(())
}

/// Reject a resource destination that is not a clean path below its root.
pub fn resource_destination_problem(destination: &std::path::Path) -> Option<&'static str> {
    use std::path::Component;

    if destination.as_os_str().is_empty() {
        return Some("is empty");
    }
    let mut has_normal = false;
    for component in destination.components() {
        match component {
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
            Component::ParentDir => return Some("must not contain `..`"),
            Component::RootDir | Component::Prefix(_) => return Some("must be relative"),
        }
    }
    if !has_normal {
        return Some("does not name a file or directory");
    }
    None
}

/// A built Linux application.
///
/// `bundle_root` is a directory whose root contains the executable. Flutter's
/// bundle tree also carries its runtime files there. A Cargo layer stages only
/// the executable; resources are carried separately.
#[derive(Debug, Clone)]
pub struct LinuxApp {
    pub bundle_root: PathBuf,
    pub executable: PathBuf,
    pub resources: Vec<Resource>,
}

/// A built Windows application ready for its installers.
#[derive(Debug, Clone)]
pub struct WindowsApp {
    pub root: PathBuf,
    pub executable: PathBuf,
    pub resources: Vec<Resource>,
    /// Source-provided installer icon; a platform config value, when present,
    /// takes precedence.
    pub installer_icon: Option<PathBuf>,
    /// Source-provided fallback copyright for installers that document it.
    pub copyright_fallback: Option<String>,
}

/// A built macOS application.
#[derive(Debug, Clone)]
pub enum MacOSApp {
    /// The source completed a normal `.app` bundle.
    Bundle {
        bundle: PathBuf,
        default_entitlements: Option<PathBuf>,
    },
    /// A Cargo-like output: the packager must assemble the bundle itself.
    Executable {
        executable: PathBuf,
        resources: Vec<Resource>,
    },
}

/// Android is still produced only by the Flutter source.
#[derive(Debug, Clone)]
pub struct AndroidApp {
    pub apk_directory: PathBuf,
    pub bundle_directory: PathBuf,
}

/// The target-native result of a successful build.
#[derive(Debug, Clone)]
pub enum BuiltPayload {
    Linux(LinuxApp),
    MacOS(MacOSApp),
    Windows(WindowsApp),
    Android(AndroidApp),
}

/// A successfully built application, in the shape its target packager expects.
#[derive(Debug, Clone)]
pub struct BuiltApp {
    pub info: ProjectInfo,
    pub goal: BuildGoal,
    pub payload: BuiltPayload,
}

/// Produces target-native applications for one project kind.
pub trait ProjectSource {
    fn kind(&self) -> ProjectKind;

    fn info(&self) -> &ProjectInfo;

    /// Platforms this source can build for.
    fn targets(&self) -> &'static [Platform];

    /// Check source-owned tools and project files before any expensive work.
    fn validate(&self, target: Platform) -> Result<()>;

    /// Build for `goal`. The source never writes into the configured output
    /// directory and never names an artifact.
    fn build(&self, goal: BuildGoal, request: &BuildRequest) -> Result<BuiltApp>;

    /// Source-owned cleanup after a successful build, unless cleanup is skipped.
    fn after_build(&self, target: Platform) -> Result<()>;

    /// Remove source-owned build state. `None` means the whole project.
    fn clean(&self, target: Option<Platform>) -> Result<()>;
}

/// Turns a built application into the installers of one platform.
pub trait TargetPackager {
    /// Validate platform configuration and describe every build this target
    /// needs. This is called before the first build command runs.
    fn plan(&self, source: &dyn ProjectSource, request: &BuildRequest) -> Result<Vec<BuildGoal>>;

    /// Turn one built application into artifacts in the output directory.
    /// Multiple goals may share one build; each call returns its artifacts.
    fn package(&self, app: &BuiltApp, request: &BuildRequest) -> Result<Vec<BuildArtifact>>;

    /// File-name suffixes of the artifacts, including checksum files.
    fn artifact_suffixes(&self) -> &'static [&'static str];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_kinds_round_trip_their_configuration_names() {
        for kind in ProjectKind::ALL {
            assert_eq!(kind.as_str().parse::<ProjectKind>().unwrap(), kind);
        }
        assert!("iced".parse::<ProjectKind>().is_err());
        assert!("flutter".parse::<ProjectKind>().is_ok());
    }

    #[test]
    fn every_goal_names_its_platform() {
        assert_eq!(
            BuildGoal::Linux(LinuxPackageFormat::Deb).platform(),
            Platform::Linux
        );
        assert_eq!(BuildGoal::MacOS.platform(), Platform::MacOS);
        assert_eq!(BuildGoal::Windows.platform(), Platform::Windows);
    }

    #[test]
    fn resources_copy_files_and_directories_under_their_destinations() {
        let temp = tempfile::tempdir().unwrap();
        let source_file = temp.path().join("source-file.json");
        std::fs::write(&source_file, b"file").unwrap();
        let source_dir = temp.path().join("source-assets");
        std::fs::create_dir_all(source_dir.join("nested")).unwrap();
        std::fs::write(source_dir.join("nested/icon.png"), b"icon").unwrap();
        let root = temp.path().join("root");
        std::fs::create_dir_all(&root).unwrap();

        install_resources(
            &[
                Resource::new(source_file, PathBuf::from("config/app.json")),
                Resource::new(source_dir, PathBuf::from("assets")),
            ],
            &root,
        )
        .unwrap();

        assert_eq!(
            std::fs::read(root.join("config/app.json")).unwrap(),
            b"file"
        );
        assert_eq!(
            std::fs::read(root.join("assets/nested/icon.png")).unwrap(),
            b"icon"
        );
    }

    #[test]
    fn a_resource_destination_cannot_replace_an_existing_file() {
        let temp = tempfile::tempdir().unwrap();
        let source_file = temp.path().join("source");
        std::fs::write(&source_file, b"new").unwrap();
        let root = temp.path().join("root");
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/icon.png"), b"old").unwrap();

        let error = install_resources(
            &[Resource::new(source_file, PathBuf::from("assets/icon.png"))],
            &root,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("collides"), "{error}");
        assert_eq!(std::fs::read(root.join("assets/icon.png")).unwrap(), b"old");
    }
}
