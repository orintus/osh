use std::io::{self, Write};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CliError {
    #[error("no command supplied; use `osh -c '<SOURCE>'`")]
    MissingCommand,
    #[error("`-c` and a subcommand cannot be used together")]
    ConflictingModes,
    #[error("`--managed` requires `--workspace-root <PATH>`")]
    ManagedWorkspaceRootRequired,
    #[error("serve requires `--stdio`")]
    ServeRequiresStdio,
    #[error("script arguments are not implemented yet")]
    ScriptArgumentsUnsupported,
    #[error("failed to determine current directory: {0}")]
    CurrentDirectory(#[source] io::Error),
    #[error(transparent)]
    Session(#[from] osh_engine::session::SessionError),
    #[error("session service error: {0}")]
    SessionManager(#[from] osh_engine::SessionManagerError),
    #[error("MCP service error: {0}")]
    Mcp(#[from] osh_mcp::McpError),
    #[error("failed to write result: {0}")]
    Output(#[source] io::Error),
    #[error("failed to read request: {0}")]
    Input(#[source] io::Error),
    #[error("REPL error: {0}")]
    Repl(String),
    #[error("failed to serialize JSON result: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    InvalidArguments(String),
}

impl CliError {
    #[must_use]
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::MissingCommand
            | Self::ConflictingModes
            | Self::ManagedWorkspaceRootRequired
            | Self::ServeRequiresStdio
            | Self::ScriptArgumentsUnsupported
            | Self::InvalidArguments(_) => 2,
            Self::CurrentDirectory(_)
            | Self::Session(_)
            | Self::SessionManager(_)
            | Self::Mcp(_)
            | Self::Output(_)
            | Self::Json(_) => 1,
            Self::Input(_) | Self::Repl(_) => 1,
        }
    }

    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::MissingCommand => "missing_command",
            Self::ConflictingModes => "conflicting_modes",
            Self::ManagedWorkspaceRootRequired => "managed_workspace_required",
            Self::ServeRequiresStdio => "serve_requires_stdio",
            Self::ScriptArgumentsUnsupported => "script_arguments_unsupported",
            Self::CurrentDirectory(_) => "current_directory_unavailable",
            Self::Session(_) => "session_error",
            Self::SessionManager(_) => "session_service_error",
            Self::Mcp(_) => "mcp_error",
            Self::Output(_) => "output_error",
            Self::Input(_) => "input_error",
            Self::Repl(_) => "repl_error",
            Self::Json(_) => "json_error",
            Self::InvalidArguments(_) => "invalid_cli_arguments",
        }
    }

    #[must_use]
    pub const fn hint(&self) -> &'static str {
        match self {
            Self::MissingCommand => "pass `-c '<SOURCE>'` or run `osh` for the REPL",
            Self::ConflictingModes => "use either `-c` or a subcommand, not both",
            Self::ManagedWorkspaceRootRequired => {
                "add `--workspace-root <PATH>` and explicit capability flags"
            }
            Self::ServeRequiresStdio => "run `osh serve --stdio`",
            Self::ScriptArgumentsUnsupported => {
                "run the script without positional arguments until parameter support lands"
            }
            Self::CurrentDirectory(_) => "run from an accessible directory or pass `--cwd`",
            Self::Session(_) => "verify the workspace, cwd, and requested capabilities",
            Self::SessionManager(_) => "refresh the session list or create a new session",
            Self::Mcp(_) => "run `osh doctor` and verify MCP stdio framing",
            Self::Output(_) | Self::Input(_) => "check terminal and pipe availability",
            Self::Repl(_) => "run `osh doctor` and verify terminal support",
            Self::Json(_) => "retry without `--json` to inspect the human-readable error",
            Self::InvalidArguments(_) => "run `osh --help` and correct the arguments",
        }
    }
}

pub fn write_error(error: &CliError, json: bool) -> io::Result<()> {
    write_failure(error.code(), &error.to_string(), error.hint(), json)
}

pub fn write_failure(code: &str, message: &str, hint: &str, json: bool) -> io::Result<()> {
    if json {
        let mut stdout = io::stdout().lock();
        serde_json::to_writer(
            &mut stdout,
            &serde_json::json!({
                "error": {
                    "code": code,
                    "message": message,
                    "hint": hint
                }
            }),
        )
        .map_err(io::Error::other)?;
        writeln!(stdout)?;
        stdout.flush()
    } else {
        let mut stderr = io::stderr().lock();
        writeln!(stderr, "osh: {code}: {message}")?;
        writeln!(stderr, "hint: {hint}")?;
        stderr.flush()
    }
}
