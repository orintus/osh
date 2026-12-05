use std::path::PathBuf;

use clap::{Parser, Subcommand};
use oshell_protocol::{DEFAULT_OUTPUT_LIMIT_BYTES, DEFAULT_TIMEOUT_MS};

#[derive(Debug, Parser)]
#[command(
    name = "oshell",
    about = "AI-native shell execution engine",
    disable_version_flag = true
)]
pub struct Cli {
    /// Print detailed build information.
    #[arg(short = 'V', long, exclusive = true)]
    pub version: bool,

    /// Execute one POSIX-compatible command source.
    #[arg(short = 'c', long = "command", value_name = "SOURCE")]
    pub command: Option<String>,

    /// Emit the versioned structured result instead of human output.
    #[arg(long, global = true)]
    pub json: bool,

    /// Override the session working directory.
    #[arg(long, global = true, value_hint = clap::ValueHint::DirPath)]
    pub cwd: Option<PathBuf>,

    /// Require explicit capabilities and a workspace boundary.
    #[arg(long)]
    pub managed: bool,

    /// Managed workspace root. Required with `--managed`.
    #[arg(long, requires = "managed", value_hint = clap::ValueHint::DirPath)]
    pub workspace_root: Option<PathBuf>,

    /// Grant managed filesystem reads.
    #[arg(long, requires = "managed")]
    pub allow_read: bool,

    /// Grant managed filesystem writes.
    #[arg(long, requires = "managed")]
    pub allow_write: bool,

    /// Grant direct external process execution.
    #[arg(long, requires = "managed")]
    pub allow_exec: bool,

    /// Terminate the command after this many milliseconds.
    #[arg(long, default_value_t = DEFAULT_TIMEOUT_MS)]
    pub timeout_ms: u64,

    /// Maximum bytes captured for each output stream.
    #[arg(long, default_value_t = DEFAULT_OUTPUT_LIMIT_BYTES)]
    pub output_limit_bytes: usize,

    /// Run one external command in an interactive PTY.
    #[arg(long, requires = "command")]
    pub tty: bool,

    /// Maximum iterations allowed for one for/while statement.
    #[arg(long, default_value_t = 10_000)]
    pub max_loop_iterations: usize,

    /// Maximum number of requests executing across all stdio sessions.
    #[arg(long, global = true, default_value_t = 8)]
    pub max_concurrent_requests: usize,

    /// Serve MCP tools over stdio.
    #[arg(long, conflicts_with = "command")]
    pub mcp: bool,

    #[command(subcommand)]
    pub action: Option<Action>,
}

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Serve structured requests over standard input and output.
    Serve {
        /// Use newline-delimited JSON on stdin/stdout.
        #[arg(long)]
        stdio: bool,
    },
    /// Inspect the local Oshell environment and PTY support.
    Doctor,
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::Cli;

    #[test]
    fn parses_short_command_flag() {
        let cli = Cli::try_parse_from(["oshell", "-c", "printf hello", "--json"])
            .expect("command should parse");

        assert_eq!(cli.command.as_deref(), Some("printf hello"));
        assert!(cli.json);
    }

    #[test]
    fn parses_stdio_server_mode() {
        let cli = Cli::try_parse_from(["oshell", "serve", "--stdio"]).expect("serve should parse");

        assert!(matches!(
            cli.action,
            Some(super::Action::Serve { stdio: true })
        ));
    }

    #[test]
    fn parses_doctor_and_tty_modes() {
        let doctor = Cli::try_parse_from(["oshell", "doctor"]).expect("doctor should parse");
        assert!(matches!(doctor.action, Some(super::Action::Doctor)));

        let tty = Cli::try_parse_from(["oshell", "--tty", "-c", "vim"]).expect("tty should parse");
        assert!(tty.tty);
    }
}
