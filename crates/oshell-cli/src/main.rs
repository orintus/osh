use std::process::ExitCode;

use clap::Parser;
use oshell_cli::{Cli, run};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("oshell: {error}");
            ExitCode::from(error.exit_code())
        }
    }
}
