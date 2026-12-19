use std::ffi::OsString;

#[derive(thiserror::Error, Debug)]
pub enum CommandError {
    #[error("Failed to execute {}: {error}",command.display())]
    Execute {
        command: OsString,
        error: std::io::Error,
    },

    /// The command ran and exited non-zero.
    ///
    /// `output` is the tail of the command's standard error when it could be captured,
    /// already formatted as a suffix (`\n--- output ---\n…`) or empty. Without it the
    /// message named the program and an exit code, which is not something a user can act
    /// on: the default `--command-output none` discards both streams.
    #[error("Command {} failed: {exit_info}{output}", command.display())]
    Failed {
        command: OsString,
        exit_info: String,
        output: String,
    },
}
