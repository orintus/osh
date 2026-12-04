use std::io::{self, Write};

use oshell_protocol::ExecutionResult;

use crate::error::CliError;

pub fn write_result(result: &ExecutionResult, json: bool) -> Result<(), CliError> {
    let stdout = io::stdout();
    let stderr = io::stderr();
    let mut output = stdout.lock();
    let mut error_output = stderr.lock();
    write_result_to(result, json, &mut output, &mut error_output)
}

pub fn write_result_to(
    result: &ExecutionResult,
    json: bool,
    output: &mut dyn Write,
    error_output: &mut dyn Write,
) -> Result<(), CliError> {
    if json {
        serde_json::to_writer(&mut *output, result)?;
        writeln!(output).map_err(CliError::Output)?;
        return Ok(());
    }

    if !result.stdout.text.is_empty() {
        output
            .write_all(result.stdout.text.as_bytes())
            .map_err(CliError::Output)?;
    }
    if !result.stderr.text.is_empty() {
        error_output
            .write_all(result.stderr.text.as_bytes())
            .map_err(CliError::Output)?;
    }
    if let Some(failure) = &result.failure {
        writeln!(
            error_output,
            "oshell: {}: {}",
            failure.code, failure.message
        )
        .map_err(CliError::Output)?;
        if let Some(hint) = &failure.hint {
            writeln!(error_output, "hint: {hint}").map_err(CliError::Output)?;
        }
    }
    output.flush().map_err(CliError::Output)?;
    error_output.flush().map_err(CliError::Output)?;
    Ok(())
}
