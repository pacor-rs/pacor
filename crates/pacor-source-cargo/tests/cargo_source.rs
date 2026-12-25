//! Cargo source wiring tests against a stub cargo executable.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Mutex;

use pacor_core::config::{BuildMode, LinuxPackageFormat, PacorConfig};
use pacor_core::core::source::{BuildGoal, BuildRequest, BuiltPayload, ProjectKind, ProjectSource};
use pacor_core::platforms::Platform;
use pacor_core::utils::command::CommandOutputMode;
use pacor_source_cargo::CargoSource;

static FIXTURE: Mutex<()> = Mutex::new(());

#[test]
fn a_cargo_project_builds_through_the_source_contract() {
    let _guard = FIXTURE.lock().unwrap_or_else(|poison| poison.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(root.join("assets/icon.png"), b"icon").unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"demo-pkg\"\nversion = \"0.2.0\"\n",
    )
    .unwrap();
    fs::write(
        root.join("pacor.toml"),
        r#"
        [project]
        kind = "cargo"

        [project.cargo]
        binary = "demo-gui"
        features = ["wayland"]
        resources = ["assets"]

        [app]
        default_locale = "en-US"
        url = "https://example.com"
        [app.i18n.en-US]
        publisher = "publisher"
        "#,
    )
    .unwrap();

    let bin = root.join("stub-bin");
    fs::create_dir_all(&bin).unwrap();
    let log = root.join("cargo.log");
    let metadata_path = root.join("metadata.json");
    let executable = root.join("target/debug/demo-gui");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();

    let metadata = serde_json::json!({
        "packages": [{
            "id": "demo-id",
            "name": "demo-pkg",
            "version": "0.2.0",
            "description": "demo description",
            "manifest_path": root.join("Cargo.toml").display().to_string(),
            "targets": [
                {"name": "demo-gui", "kind": ["bin"]},
                {"name": "demo-pkg", "kind": ["lib"]}
            ]
        }],
        "workspace_default_members": ["demo-id"]
    });
    fs::write(&metadata_path, metadata.to_string()).unwrap();

    let json = serde_json::json!({
        "reason": "compiler-artifact",
        "package_id": "demo-id",
        "target": {"name": "demo-gui", "kind": ["bin"]},
        "executable": executable.display().to_string(),
    });
    let script = format!(
        "#!/bin/sh\n\
         printf '%s\\n' \"$*\" >> \"{}\"\n\
         case \"$1\" in\n\
           metadata) cat \"{}\" ;;\n\
           build)\n\
             printf '#!/bin/sh\\nexit 0\\n' > \"{}\"\n\
             chmod +x \"{}\"\n\
             printf '%s\\n' '{}'\n\
             ;;\n\
         esac\n",
        log.display(),
        metadata_path.display(),
        executable.display(),
        executable.display(),
        json.to_string().replace('\'', "'\\''"),
    );
    let cargo = bin.join("cargo");
    fs::write(&cargo, script).unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();

    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    temp_env::with_vars([("PATH", Some(path.as_str()))], || {
        let config = PacorConfig::load_from(Some(&root.join("pacor.toml"))).unwrap();
        let source = CargoSource::new(&config).unwrap();
        assert_eq!(source.kind(), ProjectKind::Cargo);
        assert_eq!(source.info().name(), "demo-gui");
        assert_eq!(source.info().version(), "0.2.0");
        assert!(source.targets().contains(&Platform::Linux));
        assert!(!source.targets().contains(&Platform::Android));
        source.validate(Platform::Linux).unwrap();
        assert!(source.validate(Platform::Android).is_err());

        let request = BuildRequest {
            mode: BuildMode::Release,
            use_existing_build: false,
            command_output: CommandOutputMode::None,
        };
        let app = source
            .build(BuildGoal::Linux(LinuxPackageFormat::AppImage), &request)
            .unwrap();
        let BuiltPayload::Linux(payload) = &app.payload else {
            panic!("expected a Linux payload");
        };
        assert!(payload.executable.is_file());
        assert_eq!(payload.resources.len(), 1);
        assert_eq!(payload.resources[0].destination(), Path::new("assets"));
        assert_eq!(app.info.name(), "demo-gui");

        let calls = fs::read_to_string(&log).unwrap();
        let build_line = calls
            .lines()
            .find(|line| line.starts_with("build "))
            .expect("a cargo build call");
        for expected in [
            "--message-format=json-render-diagnostics",
            "--bin demo-gui",
            "--release",
            "--features wayland",
        ] {
            assert!(
                build_line.contains(expected),
                "{expected} missing from {build_line}"
            );
        }
        let metadata_line = calls
            .lines()
            .find(|line| line.starts_with("metadata "))
            .expect("a cargo metadata call");
        assert!(metadata_line.contains("--no-deps"));

        let _ = fs::remove_dir_all(root.join("target"));
    });
}
