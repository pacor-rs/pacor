//! Flutter command invocation shared by every target build.
//!
//! These helpers used to live in `pacor-core`, making a framework toolchain part
//! of the generic command API. They now belong to the Flutter source only.

use std::ffi::OsString;
use std::path::Path;

use anyhow::Result;

use pacor_core::utils::command::{
    CommandOutputMode, execute_command,
    macros::{command_args, command_args_extend, command_args_push},
};

/// Determine the Flutter executable name based on the platform.
#[inline]
pub const fn flutter_executable() -> &'static str {
    if cfg!(target_os = "windows") {
        "flutter.bat"
    } else {
        "flutter"
    }
}

/// Execute a Flutter subcommand with optional extra arguments.
fn execute_flutter_subcommand(
    subcommand: &str,
    extra_args: &[OsString],
    working_dir: &Path,
    command_output_mode: &CommandOutputMode,
) -> Result<()> {
    let mut args = command_args!(capacity = extra_args.len() + 2, subcommand);
    command_args_extend!(args, extra_args);

    if matches!(command_output_mode, CommandOutputMode::Verbose) {
        command_args_push!(args, "--verbose");
    }

    execute_command(
        flutter_executable(),
        args,
        Some(working_dir),
        None::<&[(&str, &str)]>,
        command_output_mode,
    )
    .map_err(anyhow::Error::from)
}

/// Execute `flutter build` with the given arguments.
pub fn execute_flutter_build_command(
    build_args: &[OsString],
    working_dir: &Path,
    command_output_mode: &CommandOutputMode,
) -> Result<()> {
    execute_flutter_subcommand("build", build_args, working_dir, command_output_mode)
}

/// Execute `flutter clean` to remove build artifacts.
pub fn execute_flutter_clean_command(
    working_dir: &Path,
    command_output_mode: &CommandOutputMode,
) -> Result<()> {
    execute_flutter_subcommand("clean", &[], working_dir, command_output_mode)
}

/// Run `flutter build` and wrap a failure as a `BuildError::FlutterBuild`.
pub fn flutter_build(
    args: &[OsString],
    project_root: &Path,
    command_output: &CommandOutputMode,
    platform: &str,
) -> Result<()> {
    execute_flutter_build_command(args, project_root, command_output).map_err(|error| {
        pacor_core::error::Error::Build(pacor_core::error::BuildError::FlutterBuild {
            output: error.to_string(),
            platform: platform.to_string(),
        })
        .into()
    })
}
