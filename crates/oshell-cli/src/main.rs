use std::process::ExitCode;

use clap::{Parser, error::ErrorKind};
use oshell_cli::{Cli, error::write_error, run};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let arguments = std::env::args_os().collect::<Vec<_>>();
    let json_requested = arguments
        .iter()
        .any(|argument| argument == std::ffi::OsStr::new("--json"));
    let cli = match Cli::try_parse_from(arguments) {
        Ok(cli) => cli,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            let _ = error.print();
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            let failure = oshell_cli::error::CliError::InvalidArguments(error.to_string());
            let _ = write_error(&failure, json_requested);
            return ExitCode::from(failure.exit_code());
        }
    };
    let json = cli.json;
    match run(cli).await {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            let _ = write_error(&error, json);
            ExitCode::from(error.exit_code())
        }
    }
}
