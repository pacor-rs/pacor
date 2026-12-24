//! Flutter project source for pacor.
//!
//! Everything that is specific to Flutter lives here: reading `pubspec.yaml`,
//! mapping Flutter build modes and output directories, invoking `flutter build`
//! and temporarily replacing the Linux runner templates. The generic
//! `pacor-core` contracts and the platform packagers do not name Flutter.

#[macro_use]
extern crate tracing;

mod android;
mod commands;
mod linux;
mod macos;
mod project;
mod project_templates;
mod runner;
mod windows;

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};

use pacor_core::config::{AndroidConfig, AndroidPackageFormat, LinuxPackageFormat, PacorConfig};
use pacor_core::core::arch::Arch;
use pacor_core::core::source::{
    AndroidApp, BuildGoal, BuildRequest, BuiltApp, BuiltPayload, LinuxApp, MacOSApp, ProjectInfo,
    ProjectKind, ProjectSource, WindowsApp,
};
use pacor_core::platforms::Platform;
use pacor_core::utils::command::CommandOutputMode;

use crate::commands::execute_flutter_clean_command;
use crate::project::FlutterProject;
use crate::project_templates::{ProjectTemplate, TemplateApplier, TemplateSwap, TemplateVariables};

/// Flutter project source.
pub struct FlutterSource<'a> {
    config: &'a PacorConfig,
    project_root: PathBuf,
    project: FlutterProject,
    info: ProjectInfo,
    arch: Arch,
    mode: pacor_core::config::BuildMode,
}

const TARGETS: &[Platform] = &[
    Platform::Linux,
    Platform::MacOS,
    Platform::Windows,
    Platform::Android,
];

impl<'a> FlutterSource<'a> {
    /// Load the Flutter project and its metadata.
    pub fn new(config: &'a PacorConfig) -> Result<Self> {
        let project_root = config.project_root()?;
        let project = FlutterProject::load_from_pubspec(&project_root)?;
        let info = ProjectInfo::new(
            project.name().to_string(),
            project.version().to_string(),
            project.description().to_string(),
        );
        let arch = Arch::current()?;
        let mode = config.build.mode;

        info!(
            project = %info.name(),
            version = %info.version(),
            arch = %arch,
            mode = %mode,
            "Initializing Flutter source"
        );

        Ok(Self {
            config,
            project_root,
            project,
            info,
            arch,
            mode,
        })
    }

    fn linux_tools_dir(&self) -> Result<PathBuf> {
        pacor_core::tools::platform_cache_dir(Platform::Linux)
            .ok_or_else(|| anyhow!("failed to determine the user configuration directory"))
    }

    fn linux_template_swap(&self, format: LinuxPackageFormat) -> Result<TemplateSwap> {
        let tools_dir = self.linux_tools_dir()?;
        let name = self.info.name();
        let (format_dir, variables, templates): (&str, TemplateVariables, Vec<ProjectTemplate>) =
            match format {
                LinuxPackageFormat::AppImage => (
                    "appimage",
                    TemplateVariables {
                        executable_name: name.to_string(),
                        lib_dir: "lib".to_string(),
                        data_dir: "data".to_string(),
                        application_id: format!("com.example.{name}"),
                    },
                    vec![ProjectTemplate {
                        remote_filename: "my_application_template.cc".to_string(),
                        local_file_path: self.project_root.join("linux/runner/my_application.cc"),
                    }],
                ),
                LinuxPackageFormat::Deb => (
                    "deb",
                    TemplateVariables {
                        executable_name: name.to_string(),
                        lib_dir: format!("lib/{name}"),
                        data_dir: format!("share/{name}"),
                        application_id: linux_application_id(&self.config.app, name),
                    },
                    vec![
                        ProjectTemplate {
                            remote_filename: "my_application_template.cc".to_string(),
                            local_file_path: self
                                .project_root
                                .join("linux/runner/my_application.cc"),
                        },
                        ProjectTemplate {
                            remote_filename: "CMakeLists_template.txt".to_string(),
                            local_file_path: self.project_root.join("linux/CMakeLists.txt"),
                        },
                    ],
                ),
                LinuxPackageFormat::Rpm => {
                    bail!("RPM packaging is not implemented yet")
                }
            };

        let applier = TemplateApplier::new(&tools_dir, format_dir, variables)?;
        TemplateSwap::apply(applier, &templates)
    }

    fn flutter_build_path(&self, target: Platform) -> Result<PathBuf> {
        Ok(self.project.get_flutter_build_path_for_mode(
            &self.project_root,
            target,
            &self.arch,
            self.mode,
        ))
    }

    fn android_config(&self) -> AndroidConfig {
        self.config.platforms.android.clone().unwrap_or_default()
    }

    fn build_linux(&self, goal: BuildGoal, request: &BuildRequest) -> Result<BuiltApp> {
        let format = match goal {
            BuildGoal::Linux(format) => format,
            other => bail!("Linux source received {other:?}"),
        };

        if request.use_existing_build {
            warn!("`--use-existing-build` is not supported on Linux; rebuilding");
        }

        let swap = self.linux_template_swap(format)?;
        let build_result = linux::build(&self.project_root, request.mode, &request.command_output);
        let restore_result = swap.restore();
        build_result?;
        restore_result?;

        let bundle_root = self.flutter_build_path(Platform::Linux)?;
        let executable = bundle_root.join(self.info.name());
        Ok(BuiltApp {
            info: self.info.clone(),
            goal,
            payload: BuiltPayload::Linux(LinuxApp {
                bundle_root,
                executable,
                resources: Vec::new(),
            }),
        })
    }

    fn build_macos(&self, goal: BuildGoal, request: &BuildRequest) -> Result<BuiltApp> {
        if !request.use_existing_build {
            macos::build_flutter_app(&self.project_root, request.mode, &request.command_output)?;
        } else {
            info!("Skipping Flutter build as requested");
        }

        let build_dir = self.flutter_build_path(Platform::MacOS)?;
        if !build_dir.exists() {
            bail!("Flutter build output directory does not exist");
        }
        let bundle = build_dir.join(format!("{}.app", self.info.name()));
        let default_entitlements = Some(self.default_entitlements());
        Ok(BuiltApp {
            info: self.info.clone(),
            goal,
            payload: BuiltPayload::MacOS(MacOSApp::Bundle {
                bundle,
                default_entitlements,
            }),
        })
    }

    fn default_entitlements(&self) -> PathBuf {
        let file_name = match self.mode {
            pacor_core::config::BuildMode::Release => "Release.entitlements",
            pacor_core::config::BuildMode::Debug | pacor_core::config::BuildMode::Profile => {
                "DebugProfile.entitlements"
            }
        };
        self.project_root.join("macos/Runner").join(file_name)
    }

    fn build_windows(&self, goal: BuildGoal, request: &BuildRequest) -> Result<BuiltApp> {
        if !request.use_existing_build {
            windows::build(&self.project_root, request.mode, &request.command_output)?;
        } else {
            info!("Skipping Flutter build as requested");
        }

        let root = self.flutter_build_path(Platform::Windows)?;
        let executable = self.windows_executable(&root)?;
        let installer_icon = self
            .project_root
            .join("windows/runner/resources/app_icon.ico");
        let copyright_fallback = self.windows_copyright();
        Ok(BuiltApp {
            info: self.info.clone(),
            goal,
            payload: BuiltPayload::Windows(WindowsApp {
                root,
                executable,
                resources: Vec::new(),
                installer_icon: Some(installer_icon),
                copyright_fallback,
            }),
        })
    }

    fn windows_executable(&self, root: &Path) -> Result<PathBuf> {
        let cmake_binary_name =
            runner::binary_name_from_cmake(&self.project_root.join("windows/CMakeLists.txt"));
        runner::find_main_executable(root, cmake_binary_name.as_deref(), self.info.name())
    }

    fn windows_copyright(&self) -> Option<String> {
        let runner_rc = self.project_root.join("windows/runner/Runner.rc");
        match runner::read_text_file(&runner_rc) {
            Ok(contents) => runner::parse_legal_copyright(&contents),
            Err(error) => {
                debug!(path = %runner_rc.display(), error = %error, "No default copyright available from Runner.rc");
                None
            }
        }
    }

    fn build_android(&self, goal: BuildGoal, request: &BuildRequest) -> Result<BuiltApp> {
        let android_config = self.android_config();
        if !request.use_existing_build {
            match goal {
                BuildGoal::Android(AndroidPackageFormat::Apk) => {
                    android::build_apk(
                        &self.project_root,
                        &android_config,
                        &request.command_output,
                    )?;
                }
                BuildGoal::Android(AndroidPackageFormat::Aab) => {
                    android::build_app_bundle(
                        &self.project_root,
                        &android_config,
                        &request.command_output,
                    )?;
                }
                other => bail!("Android source received {other:?}"),
            }
        }

        Ok(BuiltApp {
            info: self.info.clone(),
            goal,
            payload: BuiltPayload::Android(AndroidApp {
                apk_directory: FlutterProject::android_build_path(&self.project_root),
                bundle_directory: FlutterProject::android_bundle_path(&self.project_root),
            }),
        })
    }

    fn clean_path(&self, relative: &str) {
        let path = self.project_root.join(relative);
        if path.exists() {
            let _ = pacor_core::utils::fs::clean_dir(&path);
        }
    }
}

impl ProjectSource for FlutterSource<'_> {
    fn kind(&self) -> ProjectKind {
        ProjectKind::Flutter
    }

    fn info(&self) -> &ProjectInfo {
        &self.info
    }

    fn targets(&self) -> &'static [Platform] {
        TARGETS
    }

    fn validate(&self, target: Platform) -> Result<()> {
        let output_dir = self.config.output_dir()?;
        match target {
            Platform::Linux => {
                let linux_dir = self.project_root.join("linux");
                let required = [self.project_root.join("pubspec.yaml"), linux_dir];
                let files: Vec<&Path> = required.iter().map(PathBuf::as_path).collect();
                pacor_core::packaging::validate_build_environment(
                    "Linux",
                    &["flutter"],
                    &files,
                    &output_dir,
                )?;
            }
            Platform::MacOS => {
                let macos_dir = self.project_root.join("macos");
                let required = [self.project_root.join("pubspec.yaml"), macos_dir];
                let files: Vec<&Path> = required.iter().map(PathBuf::as_path).collect();
                let macos_config = self.config.platforms.macos.as_ref();
                let mut tools = vec!["flutter", "xcodebuild", "hdiutil"];
                if macos_config
                    .and_then(|c| c.codesign_identity.as_ref())
                    .is_some()
                {
                    tools.push("codesign");
                }
                if macos_config
                    .and_then(|c| c.notarize_credentials.as_ref())
                    .is_some()
                {
                    tools.push("xcrun");
                }
                pacor_core::packaging::validate_build_environment(
                    "macOS",
                    &tools,
                    &files,
                    &output_dir,
                )?;
            }
            Platform::Windows => {
                let windows_dir = self.project_root.join("windows");
                let required = [self.project_root.join("pubspec.yaml"), windows_dir];
                let files: Vec<&Path> = required.iter().map(PathBuf::as_path).collect();
                pacor_core::packaging::validate_build_environment(
                    "Windows",
                    &["flutter"],
                    &files,
                    &output_dir,
                )?;
                let configured = self
                    .config
                    .platforms
                    .windows
                    .as_ref()
                    .and_then(|config| config.icon_directory.as_ref());
                let icon = match configured {
                    Some(directory) => {
                        let directory = if directory.is_absolute() {
                            directory.clone()
                        } else {
                            self.project_root.join(directory)
                        };
                        pacor_core::core::icon::find_native_icon(&directory, "ico", "app.ico")?
                    }
                    None => self
                        .project_root
                        .join("windows/runner/resources/app_icon.ico"),
                };
                if !icon.is_file() {
                    bail!(
                        "the Windows installer icon does not exist: {}; restore windows/runner/resources/app_icon.ico or set `platforms.windows.icon_directory`",
                        icon.display()
                    );
                }
            }
            Platform::Android => {
                let android_dir = self.project_root.join("android");
                let required = [self.project_root.join("pubspec.yaml"), android_dir];
                let files: Vec<&Path> = required.iter().map(PathBuf::as_path).collect();
                pacor_core::packaging::validate_build_environment(
                    "Android",
                    &["flutter"],
                    &files,
                    &output_dir,
                )?;
            }
        }
        Ok(())
    }

    fn build(&self, goal: BuildGoal, request: &BuildRequest) -> Result<BuiltApp> {
        match goal {
            BuildGoal::Linux(_) => self.build_linux(goal, request),
            BuildGoal::MacOS => self.build_macos(goal, request),
            BuildGoal::Windows => self.build_windows(goal, request),
            BuildGoal::Android(_) => self.build_android(goal, request),
        }
    }

    fn after_build(&self, target: Platform) -> Result<()> {
        execute_flutter_clean_command(&self.project_root, &CommandOutputMode::None)
            .map_err(|error| anyhow!("`flutter clean` failed: {error}"))?;

        match target {
            Platform::Linux => {
                if let Ok(path) = self.flutter_build_path(Platform::Linux)
                    && path.exists()
                {
                    pacor_core::packaging::clean_directory_contents(&path)?;
                }
                self.clean_path("tmp");
            }
            Platform::MacOS => self.clean_path("tmp"),
            Platform::Windows => {
                if let Ok(path) = self.flutter_build_path(Platform::Windows)
                    && path.exists()
                {
                    pacor_core::packaging::clean_directory_contents(&path)?;
                }
                self.clean_path("tmp");
            }
            Platform::Android => self.clean_path("tmp"),
        }
        Ok(())
    }

    fn clean(&self, target: Option<Platform>) -> Result<()> {
        match target {
            None => self.clean_path("build"),
            Some(Platform::Linux) => self.clean_path("build/linux"),
            Some(Platform::MacOS) => self.clean_path("build/macos"),
            Some(Platform::Windows) => self.clean_path("build/windows"),
            Some(Platform::Android) => self.clean_path("build/app"),
        }
        Ok(())
    }
}

/// Reverse-DNS GTK application id for the Debian runner template.
fn linux_application_id(
    app_config: &pacor_core::config::AppConfig,
    executable_name: &str,
) -> String {
    let normalized = executable_name.replace('_', "-");
    let domain = app_config
        .url()
        .split("://")
        .nth(1)
        .unwrap_or(app_config.url())
        .split('/')
        .next()
        .unwrap_or_default()
        .trim_start_matches("www.");

    let mut parts: Vec<String> = domain
        .split('.')
        .filter(|part| !part.is_empty())
        .map(|part| part.to_ascii_lowercase())
        .collect();
    parts.reverse();

    if parts.is_empty() {
        return format!("com.example.{normalized}");
    }

    parts.push(normalized);
    parts.join(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flutter_source_owns_the_platform_targets() {
        assert_eq!(TARGETS.len(), 4);
    }
}
