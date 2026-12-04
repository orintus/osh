use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CliError {
    #[error("no command supplied; use `oshell -c '<SOURCE>'`")]
    MissingCommand,
    #[error("`-c` and a subcommand cannot be used together")]
    ConflictingModes,
    #[error("`--managed` requires `--workspace-root <PATH>`")]
    ManagedWorkspaceRootRequired,
    #[error("serve requires `--stdio`")]
    ServeRequiresStdio,
    #[error("failed to determine current directory: {0}")]
    CurrentDirectory(#[source] io::Error),
    #[error(transparent)]
    Session(#[from] oshell_engine::session::SessionError),
    #[error("failed to write result: {0}")]
    Output(#[source] io::Error),
    #[error("failed to read request: {0}")]
    Input(#[source] io::Error),
    #[error("REPL error: {0}")]
    Repl(String),
    #[error("failed to serialize JSON result: {0}")]
    Json(#[from] serde_json::Error),
}

impl CliError {
    #[must_use]
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::MissingCommand
            | Self::ConflictingModes
            | Self::ManagedWorkspaceRootRequired
            | Self::ServeRequiresStdio => 2,
            Self::CurrentDirectory(_) | Self::Session(_) | Self::Output(_) | Self::Json(_) => 1,
            Self::Input(_) | Self::Repl(_) => 1,
        }
    }
}
