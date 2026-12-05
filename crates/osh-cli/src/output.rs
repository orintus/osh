use std::io::{self, IsTerminal, Write};

use osh_protocol::ExecutionResult;

use crate::{error::CliError, tty::color_enabled};

pub fn write_result(result: &ExecutionResult, json: bool) -> Result<(), CliError> {
    let stdout = io::stdout();
    let stderr = io::stderr();
    let terminal = stdout.is_terminal() && !json;
    let color = terminal && stderr.is_terminal() && color_enabled();
    let mut output = stdout.lock();
    let mut error_output = stderr.lock();
    write_result_with_mode(
        result,
        json,
        terminal,
        color,
        &mut output,
        &mut error_output,
    )
}

pub fn write_result_to(
    result: &ExecutionResult,
    json: bool,
    output: &mut dyn Write,
    error_output: &mut dyn Write,
) -> Result<(), CliError> {
    write_result_with_mode(result, json, false, false, output, error_output)
}

fn write_result_with_mode(
    result: &ExecutionResult,
    json: bool,
    human_terminal: bool,
    color: bool,
    output: &mut dyn Write,
    error_output: &mut dyn Write,
) -> Result<(), CliError> {
    if json {
        serde_json::to_writer(&mut *output, result)?;
        writeln!(output).map_err(CliError::Output)?;
        return Ok(());
    }

    if human_terminal && should_render_structurally(result) {
        return write_human_result(result, color, output, error_output);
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
        writeln!(error_output, "osh: {}: {}", failure.code, failure.message)
            .map_err(CliError::Output)?;
        if let Some(hint) = &failure.hint {
            writeln!(error_output, "hint: {hint}").map_err(CliError::Output)?;
        }
    }
    output.flush().map_err(CliError::Output)?;
    error_output.flush().map_err(CliError::Output)?;
    Ok(())
}

fn should_render_structurally(result: &ExecutionResult) -> bool {
    result.data.is_some()
        || result.failure.is_some()
        || result.stdout.truncated
        || result.stderr.truncated
        || result.stdout.artifact.is_some()
        || result.stderr.artifact.is_some()
}

fn write_human_result(
    result: &ExecutionResult,
    color: bool,
    output: &mut dyn Write,
    error_output: &mut dyn Write,
) -> Result<(), CliError> {
    let style = Style { color };
    let quiet_cwd_mutation = is_quiet_cwd_mutation(result);
    if quiet_cwd_mutation {
        return Ok(());
    }
    if result.ok {
        writeln!(
            output,
            "{} exit {} · {} ms",
            style.paint("✓", "\x1b[1;32m"),
            result.exit_code,
            result.duration_ms
        )
        .map_err(CliError::Output)?;
    } else {
        writeln!(
            error_output,
            "{} exit {} · {} ms",
            style.paint("✗", "\x1b[1;31m"),
            result.exit_code,
            result.duration_ms
        )
        .map_err(CliError::Output)?;
    }
    writeln!(
        output,
        "{}  {}",
        style.paint("cwd", "\x1b[2m"),
        result.cwd.display()
    )
    .map_err(CliError::Output)?;

    if !result.stdout.text.is_empty() {
        writeln!(output, "{}", style.paint("stdout", "\x1b[2m")).map_err(CliError::Output)?;
        write_block(output, &result.stdout.text)?;
    }
    if !result.stderr.text.is_empty() {
        writeln!(error_output, "{}", style.paint("stderr", "\x1b[2m")).map_err(CliError::Output)?;
        write_block(error_output, &result.stderr.text)?;
    }
    if let Some(data) = &result.data {
        writeln!(output, "{}", style.paint("data", "\x1b[2m")).map_err(CliError::Output)?;
        write_pretty_json(data, color, output)?;
    }

    write_capture_status(output, "stdout", &result.stdout, color)?;
    write_capture_status(error_output, "stderr", &result.stderr, color)?;

    if let Some(failure) = &result.failure {
        writeln!(
            error_output,
            "{} {}: {}",
            style.paint("error", "\x1b[1;31m"),
            failure.code,
            failure.message
        )
        .map_err(CliError::Output)?;
        if let Some(hint) = &failure.hint {
            writeln!(
                error_output,
                "{} {hint}",
                style.paint("hint:", "\x1b[1;33m")
            )
            .map_err(CliError::Output)?;
        }
    }

    output.flush().map_err(CliError::Output)?;
    error_output.flush().map_err(CliError::Output)?;
    Ok(())
}

fn is_quiet_cwd_mutation(result: &ExecutionResult) -> bool {
    if !result.ok
        || !result.stdout.text.is_empty()
        || !result.stderr.text.is_empty()
        || result.failure.is_some()
    {
        return false;
    }
    let Some(data) = result.data.as_ref().and_then(serde_json::Value::as_object) else {
        return false;
    };
    data.len() == 1
        && data
            .get("cwd")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|cwd| cwd == result.cwd.to_string_lossy())
}

fn write_block(output: &mut dyn Write, text: &str) -> Result<(), CliError> {
    for line in text.lines() {
        writeln!(output, "  {line}").map_err(CliError::Output)?;
    }
    Ok(())
}

fn write_capture_status(
    output: &mut dyn Write,
    label: &str,
    capture: &osh_protocol::OutputCapture,
    color: bool,
) -> Result<(), CliError> {
    if let Some(artifact) = &capture.artifact {
        writeln!(
            output,
            "{} {} · {} bytes{}",
            Style { color }.paint(&format!("{label} artifact"), "\x1b[2m"),
            artifact.id,
            artifact.bytes,
            if capture.truncated {
                " · truncated"
            } else {
                ""
            }
        )
        .map_err(CliError::Output)?;
    } else if capture.truncated {
        writeln!(
            output,
            "{} truncated",
            Style { color }.paint(label, "\x1b[2m")
        )
        .map_err(CliError::Output)?;
    }
    Ok(())
}

fn write_pretty_json(
    value: &serde_json::Value,
    color: bool,
    output: &mut dyn Write,
) -> Result<(), CliError> {
    let pretty = serde_json::to_string_pretty(value)?;
    if !color {
        writeln!(output, "{pretty}").map_err(CliError::Output)?;
        return Ok(());
    }
    let style = Style { color };
    let chars = pretty.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if character == '"' {
            let start = index;
            index += 1;
            let mut escaped = false;
            while index < chars.len() {
                let current = chars[index];
                if current == '"' && !escaped {
                    index += 1;
                    break;
                }
                escaped = current == '\\' && !escaped;
                if current != '\\' {
                    escaped = false;
                }
                index += 1;
            }
            let text = chars[start..index].iter().collect::<String>();
            let mut lookahead = index;
            while lookahead < chars.len() && chars[lookahead].is_whitespace() {
                lookahead += 1;
            }
            let code = if lookahead < chars.len() && chars[lookahead] == ':' {
                "\x1b[1;36m"
            } else {
                "\x1b[32m"
            };
            write!(output, "{}", style.paint(&text, code)).map_err(CliError::Output)?;
        } else if character == '-' || character.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < chars.len()
                && (chars[index].is_ascii_digit()
                    || matches!(chars[index], '.' | 'e' | 'E' | '+' | '-'))
            {
                index += 1;
            }
            let text = chars[start..index].iter().collect::<String>();
            write!(output, "{}", style.paint(&text, "\x1b[33m")).map_err(CliError::Output)?;
        } else if character.is_ascii_alphabetic() {
            let start = index;
            index += 1;
            while index < chars.len() && chars[index].is_ascii_alphanumeric() {
                index += 1;
            }
            let text = chars[start..index].iter().collect::<String>();
            let code = if matches!(text.as_str(), "true" | "false" | "null") {
                "\x1b[35m"
            } else {
                "\x1b[0m"
            };
            write!(output, "{}", style.paint(&text, code)).map_err(CliError::Output)?;
        } else {
            write!(output, "{character}").map_err(CliError::Output)?;
            index += 1;
        }
    }
    writeln!(output).map_err(CliError::Output)?;
    Ok(())
}

struct Style {
    color: bool,
}

impl Style {
    fn paint(&self, text: &str, code: &str) -> String {
        if self.color {
            format!("{code}{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::write_result_with_mode;
    use osh_protocol::{ExecutionFailure, ExecutionResult, OutputCapture, PROTOCOL_VERSION};
    use serde_json::json;
    use std::path::PathBuf;

    #[test]
    fn json_mode_remains_ansi_free() {
        let result = structured_result();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        write_result_with_mode(&result, true, true, true, &mut stdout, &mut stderr)
            .expect("write JSON");
        assert!(!String::from_utf8(stdout).expect("UTF-8").contains('\x1b'));
    }

    #[test]
    fn human_mode_renders_structured_sections_without_mutating_json() {
        let result = structured_result();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        write_result_with_mode(&result, false, true, true, &mut stdout, &mut stderr)
            .expect("write human");
        let stdout = String::from_utf8(stdout).expect("UTF-8");
        assert!(stdout.contains('✓'));
        assert!(stdout.contains("\x1b[2mdata\x1b[0m"));
        assert!(stdout.contains("\"answer\""));
        assert!(stdout.contains('\x1b'));
    }

    #[test]
    fn human_mode_without_color_has_no_ansi() {
        let result = structured_result();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        write_result_with_mode(&result, false, true, false, &mut stdout, &mut stderr)
            .expect("write human");
        let stdout = String::from_utf8(stdout).expect("UTF-8");
        assert!(stdout.contains('✓'));
        assert!(!stdout.contains('\x1b'));
    }

    #[test]
    fn quiet_cwd_mutation_is_silent() {
        let mut result = structured_result();
        result.cwd = PathBuf::from("/tmp");
        result.stdout = OutputCapture::empty();
        result.data = Some(json!({"cwd": "/tmp"}));
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        write_result_with_mode(&result, false, true, false, &mut stdout, &mut stderr)
            .expect("write cd result");
        let stdout = String::from_utf8(stdout).expect("UTF-8");
        assert!(stdout.is_empty());
        assert!(stderr.is_empty());
    }

    #[test]
    fn non_tty_human_mode_keeps_raw_command_output() {
        let result = structured_result();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        write_result_with_mode(&result, false, false, false, &mut stdout, &mut stderr)
            .expect("write piped result");
        assert_eq!(String::from_utf8(stdout).expect("UTF-8"), "hello\n");
        assert!(stderr.is_empty());
    }

    fn structured_result() -> ExecutionResult {
        ExecutionResult {
            protocol_version: PROTOCOL_VERSION,
            session_id: None,
            request_id: None,
            ok: true,
            exit_code: 0,
            cwd: PathBuf::from("/tmp"),
            duration_ms: 4,
            stdout: OutputCapture::message("hello\n"),
            stderr: OutputCapture::empty(),
            data: Some(json!({"answer": 42})),
            failure: None,
            hint: None,
        }
    }

    #[test]
    fn failure_rendering_contains_code_and_hint() {
        let mut result = structured_result();
        result.ok = false;
        result.exit_code = 1;
        result.data = None;
        result.failure = Some(
            ExecutionFailure::new("patch_ambiguous", "matches twice")
                .with_hint("read the latest file"),
        );
        result.hint = result
            .failure
            .as_ref()
            .and_then(|failure| failure.hint.clone());
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        write_result_with_mode(&result, false, true, false, &mut stdout, &mut stderr)
            .expect("write failure");
        let stderr = String::from_utf8(stderr).expect("UTF-8");
        assert!(stderr.contains("patch_ambiguous"));
        assert!(stderr.contains("read the latest file"));
    }
}
