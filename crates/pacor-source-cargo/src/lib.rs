//! Cargo desktop project source for pacor.
//!
//! This is deliberately not an iced-specific adapter. Any project whose complete
//! application build is `cargo build` and whose payload is one executable plus
//! optional resources uses it. Tauri and other framework-owned bundlers do not
//! fit and need their own source.

#[macro_use]
extern crate tracing;

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use pacor_core::config::ResourceSpec;
use pacor_core::config::{BuildMode, PacorConfig};
use pacor_core::core::source::{
    BuildGoal, BuildRequest, BuiltApp, BuiltPayload, LinuxApp, MacOSApp, ProjectInfo, ProjectKind,
    ProjectSource, Resource, WindowsApp, resource_destination_problem,
};
use pacor_core::platforms::Platform;
use pacor_core::utils::command::execute_command_capture_stdout;

const TARGETS: &[Platform] = &[Platform::Linux, Platform::MacOS, Platform::Windows];

/// A Cargo project source.
pub struct CargoSource<'a> {
    config: &'a PacorConfig,
    project_root: PathBuf,
    manifest_path: PathBuf,
    package_id: String,
    package_name: String,
    binary_name: String,
    info: ProjectInfo,
    features: Vec<String>,
    resources: Vec<Resource>,
    staging: RefCell<Vec<tempfile::TempDir>>,
}

impl<'a> CargoSource<'a> {
    /// Resolve the manifest, package and binary through Cargo itself.
    pub fn new(config: &'a PacorConfig) -> Result<Self> {
        let project_root = config.project_root()?;
        let manifest_path = project_root.join("Cargo.toml");
        if !manifest_path.is_file() {
            bail!(
                "Cargo project manifest not found: {} (run pacor in a Cargo project or set [project].kind explicitly)",
                manifest_path.display()
            );
        }

        let metadata = cargo_metadata(&manifest_path)?;
        let package = select_package(&metadata, config, &project_root)?;
        let package_id = string_field(package, "id")?.to_string();
        let package_name = string_field(package, "name")?.to_string();
        let version = string_field(package, "version")?.to_string();
        let description = package
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let binary_name = select_binary(package, config)?;
        let staging = RefCell::new(Vec::new());

        let mut source = Self {
            config,
            project_root,
            manifest_path,
            package_id,
            package_name,
            binary_name: binary_name.clone(),
            info: ProjectInfo::new(binary_name, version, description),
            features: config.project.cargo.features.clone(),
            resources: Vec::new(),
            staging,
        };
        source.resources =
            resolve_resources(&config.project.cargo.resources, &source.project_root)?;
        Ok(source)
    }

    fn stage_executable(&self, executable: &Path) -> Result<(PathBuf, PathBuf)> {
        let staging = tempfile::TempDir::with_prefix("pacor_cargo_payload")?;
        let root = staging.path().to_path_buf();
        let file_name = executable
            .file_name()
            .ok_or_else(|| anyhow!("Cargo reported an executable without a file name"))?;
        let staged = root.join(file_name);
        fs::copy(executable, &staged).with_context(|| {
            format!(
                "failed to stage Cargo executable {} to {}",
                executable.display(),
                staged.display()
            )
        })?;
        self.staging.borrow_mut().push(staging);
        Ok((root, staged))
    }

    fn cargo_build(&self, request: &BuildRequest) -> Result<PathBuf> {
        if request.use_existing_build {
            bail!(
                "`--use-existing-build` is not supported for a Cargo source: the executable path can only be resolved from the build's own artifact message"
            );
        }
        if request.mode == BuildMode::Profile {
            bail!(
                "the Cargo source does not support the `profile` build mode; use release or debug"
            );
        }

        let args = cargo_build_arguments(
            &self.manifest_path,
            &self.package_name,
            &self.binary_name,
            &self.features,
            request.mode,
        );

        info!(binary = %self.binary_name, "Running cargo build");
        let stdout = execute_command_capture_stdout(
            "cargo",
            &args,
            Some(&self.project_root),
            None::<&[(&str, &str)]>,
        )
        .map_err(|error| {
            anyhow!(
                "failed to run cargo build for {}: {error}",
                self.binary_name
            )
        })?;

        let executable = executable_from_messages(&stdout, &self.package_id, &self.binary_name)
            .ok_or_else(|| {
                anyhow!(
                    "Cargo built {} but its JSON messages named no executable; expected a compiler-artifact message for binary `{}`",
                    self.package_name, self.binary_name
                )
            })?;
        if !executable.is_file() {
            bail!(
                "Cargo reported executable {} but it does not exist",
                executable.display()
            );
        }
        Ok(executable)
    }

    fn windows_icon(&self) -> Result<Option<PathBuf>> {
        let Some(icon) = self
            .config
            .platforms
            .windows
            .as_ref()
            .and_then(|config| config.icon.as_ref())
        else {
            return Ok(None);
        };
        let path = self.resolve_project_path(icon);
        if !path.is_file() {
            bail!(
                "`platforms.windows.icon` points at {} which is not a file",
                path.display()
            );
        }
        Ok(Some(path))
    }

    fn resolve_project_path(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.project_root.join(path)
        }
    }
}

impl ProjectSource for CargoSource<'_> {
    fn kind(&self) -> ProjectKind {
        ProjectKind::Cargo
    }

    fn info(&self) -> &ProjectInfo {
        &self.info
    }

    fn targets(&self) -> &'static [Platform] {
        TARGETS
    }

    fn validate(&self, target: Platform) -> Result<()> {
        if !TARGETS.contains(&target) {
            bail!(
                "Cargo projects do not support target `{target}`; supported targets: linux, macos, windows"
            );
        }
        pacor_core::packaging::find_tool("cargo", "Cargo")?;

        if target == Platform::MacOS
            && self
                .config
                .platforms
                .macos
                .as_ref()
                .and_then(|config| config.bundle_identifier.as_ref())
                .is_none()
        {
            bail!("a Cargo application on macOS needs `platforms.macos.bundle_identifier`");
        }
        if target == Platform::Windows && self.windows_icon()?.is_none() {
            bail!(
                "a Cargo application on Windows needs `platforms.windows.icon` (an .ico file); there is no framework default"
            );
        }
        Ok(())
    }

    fn build(&self, goal: BuildGoal, request: &BuildRequest) -> Result<BuiltApp> {
        if !TARGETS.contains(&goal.platform()) {
            bail!("Cargo projects do not support target `{}`", goal.platform());
        }
        let executable = self.cargo_build(request)?;
        let resources = self.resources.clone();

        let payload = match goal {
            BuildGoal::Linux(_) => {
                let (root, staged) = self.stage_executable(&executable)?;
                BuiltPayload::Linux(LinuxApp {
                    bundle_root: root,
                    executable: staged,
                    resources,
                })
            }
            BuildGoal::Windows => {
                let (root, staged) = self.stage_executable(&executable)?;
                BuiltPayload::Windows(WindowsApp {
                    root,
                    executable: staged,
                    resources,
                    installer_icon: self.windows_icon()?,
                    copyright_fallback: self.config.app.copyright().map(str::to_string),
                })
            }
            BuildGoal::MacOS => BuiltPayload::MacOS(MacOSApp::Executable {
                executable,
                resources,
            }),
            BuildGoal::Android(_) => unreachable!("validated above"),
        };

        Ok(BuiltApp {
            info: self.info.clone(),
            goal,
            payload,
        })
    }

    fn after_build(&self, _target: Platform) -> Result<()> {
        self.staging.borrow_mut().clear();
        Ok(())
    }

    fn clean(&self, _target: Option<Platform>) -> Result<()> {
        // Cargo's target directory is shared by every profile and target; pacor
        // must not delete it. Only its own staging is source-owned.
        self.staging.borrow_mut().clear();
        Ok(())
    }
}

fn cargo_build_arguments(
    manifest_path: &Path,
    package: &str,
    binary: &str,
    features: &[String],
    mode: BuildMode,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "build".into(),
        "--message-format=json-render-diagnostics".into(),
        "--manifest-path".into(),
        manifest_path.to_path_buf().into_os_string(),
        "--package".into(),
        package.into(),
        "--bin".into(),
        binary.into(),
    ];
    if mode == BuildMode::Release {
        args.push("--release".into());
    }
    if !features.is_empty() {
        args.push("--features".into());
        args.push(features.join(",").into());
    }
    args
}

fn executable_from_messages(stdout: &str, package_id: &str, binary: &str) -> Option<PathBuf> {
    let mut found = None;
    for line in stdout.lines() {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if message.get("reason").and_then(Value::as_str) != Some("compiler-artifact") {
            continue;
        }
        if message.get("package_id").and_then(Value::as_str) != Some(package_id) {
            continue;
        }
        let target_name = message
            .get("target")
            .and_then(|target| target.get("name"))
            .and_then(Value::as_str);
        if target_name != Some(binary) {
            continue;
        }
        if let Some(executable) = message.get("executable").and_then(Value::as_str) {
            found = Some(PathBuf::from(executable));
        }
    }
    found
}

/// Run `cargo metadata --no-deps` for `manifest_path` and parse its JSON.
fn cargo_metadata(manifest_path: &Path) -> Result<Value> {
    let args: Vec<OsString> = vec![
        "metadata".into(),
        "--no-deps".into(),
        "--format-version".into(),
        "1".into(),
        "--manifest-path".into(),
        manifest_path.as_os_str().to_os_string(),
    ];
    let stdout = execute_command_capture_stdout("cargo", &args, None, None::<&[(&str, &str)]>)
        .map_err(|error| {
            anyhow!(
                "failed to read Cargo metadata from {}: {error}",
                manifest_path.display()
            )
        })?;
    serde_json::from_str(&stdout).context("cargo metadata returned invalid JSON")
}

fn string_field<'a>(object: &'a Value, field: &str) -> Result<&'a str> {
    object
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("cargo metadata is missing the string field `{field}`"))
}

fn select_package<'a>(metadata: &'a Value, config: &PacorConfig, root: &Path) -> Result<&'a Value> {
    let packages = metadata
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("cargo metadata contains no package list"))?;
    let selected = config.project.cargo.package.as_deref();
    let candidates: Vec<&Value> = if let Some(name) = selected {
        packages
            .iter()
            .filter(|package| package.get("name").and_then(Value::as_str) == Some(name))
            .collect()
    } else {
        let defaults = metadata
            .get("workspace_default_members")
            .and_then(Value::as_array);
        if let Some(defaults) = defaults {
            let ids: std::collections::HashSet<&str> =
                defaults.iter().filter_map(Value::as_str).collect();
            packages
                .iter()
                .filter(|package| {
                    package
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| ids.contains(id))
                })
                .collect()
        } else {
            let root_manifest = root.join("Cargo.toml");
            packages
                .iter()
                .filter(|package| {
                    package
                        .get("manifest_path")
                        .and_then(Value::as_str)
                        .is_some_and(|path| Path::new(path) == root_manifest)
                })
                .collect()
        }
    };

    match candidates.as_slice() {
        [package] => Ok(package),
        [] => {
            let available = packages
                .iter()
                .filter_map(|package| package.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(", ");
            match selected {
                Some(name) => bail!(
                    "no Cargo package named `{name}`; packages in this workspace: {available}"
                ),
                None => bail!(
                    "no Cargo package is a default workspace member; set `[project.cargo].package` (available: {available})"
                ),
            }
        }
        many => bail!(
            "several Cargo packages are available ({}); set `[project.cargo].package`",
            many.iter()
                .filter_map(|package| package.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn select_binary(package: &Value, config: &PacorConfig) -> Result<String> {
    let binaries: Vec<&str> = package
        .get("targets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|target| {
            target
                .get("kind")
                .and_then(Value::as_array)
                .is_some_and(|kinds| kinds.iter().any(|kind| kind.as_str() == Some("bin")))
        })
        .filter_map(|target| target.get("name").and_then(Value::as_str))
        .collect();

    if let Some(selected) = config.project.cargo.binary.as_deref() {
        if binaries.contains(&selected) {
            return Ok(selected.to_string());
        }
        bail!(
            "`[project.cargo].binary` names `{selected}`, but the package has no such binary target (available: {})",
            binaries.join(", ")
        );
    }

    match binaries.as_slice() {
        [only] => Ok((*only).to_string()),
        [] => bail!("the Cargo package has no binary target"),
        many => bail!(
            "the Cargo package has several binary targets ({}); set `[project.cargo].binary`",
            many.join(", ")
        ),
    }
}

fn resolve_resources(specs: &[ResourceSpec], project_root: &Path) -> Result<Vec<Resource>> {
    let canonical_root = fs::canonicalize(project_root)
        .with_context(|| format!("failed to resolve project root {}", project_root.display()))?;
    let mut resources = Vec::with_capacity(specs.len());

    for spec in specs {
        let source = spec.source();
        if source.is_absolute() {
            bail!(
                "resource source `{}` must be relative to the project root",
                source.display()
            );
        }
        let absolute = project_root.join(source);
        if !absolute.exists() {
            bail!("resource source does not exist: {}", absolute.display());
        }
        let canonical = fs::canonicalize(&absolute)
            .with_context(|| format!("failed to resolve resource source {}", absolute.display()))?;
        ensure_inside(&canonical, &canonical_root, &absolute)?;
        ensure_symlinks_stay_inside(&canonical, &canonical_root)?;

        let destination = normalise_destination(spec.destination())?;
        resources.push(Resource::new(canonical, destination));
    }

    check_resource_collisions(&resources)?;
    resources.sort_by(|left, right| left.destination().cmp(right.destination()));
    Ok(resources)
}

fn ensure_inside(path: &Path, root: &Path, original: &Path) -> Result<()> {
    if !path.starts_with(root) {
        bail!(
            "resource source {} resolves outside the project root",
            original.display()
        );
    }
    Ok(())
}

fn ensure_symlinks_stay_inside(path: &Path, root: &Path) -> Result<()> {
    for entry in walkdir::WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if entry.path_is_symlink() {
            let target = fs::canonicalize(entry.path())
                .with_context(|| format!("failed to resolve symlink {}", entry.path().display()))?;
            if !target.starts_with(root) {
                bail!(
                    "resource symlink {} points outside the project root",
                    entry.path().display()
                );
            }
        }
    }
    Ok(())
}

fn normalise_destination(destination: &Path) -> Result<PathBuf> {
    if let Some(problem) = resource_destination_problem(destination) {
        bail!("resource destination `{}` {problem}", destination.display());
    }
    let normalised: PathBuf = destination
        .components()
        .filter(|component| !matches!(component, Component::CurDir))
        .collect();
    if normalised.as_os_str().is_empty() {
        bail!("resource destination must not be empty");
    }
    Ok(normalised)
}

fn check_resource_collisions(resources: &[Resource]) -> Result<()> {
    let mut seen: Vec<String> = Vec::new();
    for resource in resources {
        let destination = resource
            .destination()
            .to_string_lossy()
            .to_ascii_lowercase();
        if seen.contains(&destination) {
            bail!(
                "duplicate resource destination: {}",
                resource.destination().display()
            );
        }
        seen.push(destination);
    }

    for (index, left) in resources.iter().enumerate() {
        for right in &resources[index + 1..] {
            let left = left.destination().to_string_lossy().to_ascii_lowercase();
            let right = right.destination().to_string_lossy().to_ascii_lowercase();
            let left_prefix = format!("{left}/");
            let right_prefix = format!("{right}/");
            if left.starts_with(&right_prefix) || right.starts_with(&left_prefix) {
                bail!("resource destinations overlap: `{}` and `{}`", left, right);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_resource_destinations_are_rejected() {
        let resources = vec![
            Resource::new(PathBuf::from("a"), PathBuf::from("x")),
            Resource::new(PathBuf::from("b"), PathBuf::from("X")),
        ];
        assert!(check_resource_collisions(&resources).is_err());
    }

    #[test]
    fn overlapping_resource_destinations_are_rejected() {
        let resources = vec![
            Resource::new(PathBuf::from("a"), PathBuf::from("assets")),
            Resource::new(PathBuf::from("b"), PathBuf::from("assets/icon.png")),
        ];
        assert!(check_resource_collisions(&resources).is_err());
    }

    #[test]
    fn cargo_build_arguments_name_the_manifest_package_binary_and_features() {
        let args = cargo_build_arguments(
            Path::new("/project/Cargo.toml"),
            "demo",
            "demo-gui",
            &["wayland".to_string(), "assets".to_string()],
            BuildMode::Release,
        );
        let rendered: Vec<String> = args
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        assert_eq!(rendered[0], "build");
        assert!(rendered.contains(&"--release".to_string()));
        assert!(rendered.contains(&"--manifest-path".to_string()));
        assert!(rendered.contains(&"--package".to_string()));
        assert!(rendered.contains(&"demo".to_string()));
        assert!(rendered.contains(&"--bin".to_string()));
        assert!(rendered.contains(&"demo-gui".to_string()));
        assert!(rendered.contains(&"wayland,assets".to_string()));
    }

    #[test]
    fn debug_cargo_builds_do_not_get_the_release_flag() {
        let args = cargo_build_arguments(
            Path::new("/project/Cargo.toml"),
            "demo",
            "demo",
            &[],
            BuildMode::Debug,
        );
        assert!(!args.iter().any(|argument| argument == "--release"));
    }

    #[test]
    fn the_executable_comes_only_from_the_matching_package_and_binary() {
        let lines = [
            r#"{"reason":"compiler-message","message":"noise"}"#,
            r#"{"reason":"compiler-artifact","package_id":"other","target":{"name":"demo"},"executable":"/wrong"}"#,
            r#"{"reason":"compiler-artifact","package_id":"app-id","target":{"name":"lib"},"executable":null}"#,
            r#"{"reason":"compiler-artifact","package_id":"app-id","target":{"name":"demo"},"executable":"/right/demo"}"#,
        ]
        .join("\n");
        assert_eq!(
            executable_from_messages(&lines, "app-id", "demo"),
            Some(PathBuf::from("/right/demo"))
        );
        assert_eq!(executable_from_messages("not json", "app-id", "demo"), None);
    }

    fn metadata() -> Value {
        serde_json::json!({
            "packages": [
                {
                    "id": "app-id",
                    "name": "demo",
                    "version": "0.2.0",
                    "description": "A demo",
                    "manifest_path": "/project/Cargo.toml",
                    "targets": [
                        {"name": "demo", "kind": ["bin"]},
                        {"name": "demo-lib", "kind": ["lib"]}
                    ]
                },
                {
                    "id": "other-id",
                    "name": "other",
                    "version": "1.0.0",
                    "manifest_path": "/project/other/Cargo.toml",
                    "targets": [{"name": "other", "kind": ["bin"]}]
                }
            ],
            "workspace_default_members": ["app-id"]
        })
    }

    #[test]
    fn the_default_workspace_member_is_selected_without_configuration() {
        let config = PacorConfig::default();
        let metadata = metadata();
        let package = select_package(&metadata, &config, Path::new("/project")).unwrap();
        assert_eq!(package.get("name").and_then(Value::as_str), Some("demo"));
        assert_eq!(select_binary(package, &config).unwrap(), "demo");
    }

    #[test]
    fn several_binaries_need_an_explicit_choice() {
        let mut metadata = metadata();
        metadata["packages"][0]["targets"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"name": "demo-helper", "kind": ["bin"]}));
        let config = PacorConfig::default();
        let package = select_package(&metadata, &config, Path::new("/project")).unwrap();
        let error = select_binary(package, &config).unwrap_err().to_string();
        assert!(error.contains("demo-helper"), "{error}");

        let mut configured = config.clone();
        configured.project.cargo.binary = Some("demo-helper".to_string());
        assert_eq!(select_binary(package, &configured).unwrap(), "demo-helper");
    }

    #[test]
    fn resources_are_resolved_against_the_project_root_and_validated() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("assets")).unwrap();
        std::fs::write(temp.path().join("assets/icon.png"), b"icon").unwrap();
        let specs = vec![ResourceSpec::Path(PathBuf::from("assets"))];
        let resources = resolve_resources(&specs, temp.path()).unwrap();
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0].destination(), Path::new("assets"));

        let traversal = vec![ResourceSpec::Mapping {
            source: PathBuf::from("assets"),
            destination: Some(PathBuf::from("../escape")),
        }];
        assert!(resolve_resources(&traversal, temp.path()).is_err());
        assert!(
            resolve_resources(&[ResourceSpec::Path(PathBuf::from("missing"))], temp.path())
                .is_err()
        );
    }
}
