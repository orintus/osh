use std::{fmt::Write as _, fs};

use oshell_protocol::{
    OutputCapture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
};
use serde_json::json;

use crate::resolve_read_path;

const DEFAULT_MAX_LINES: usize = 400;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

pub fn execute(
    context: &PrimitiveContext,
    invocation: &PrimitiveInvocation,
) -> Result<PrimitiveOutput, PrimitiveError> {
    let PrimitiveInvocation::FsRead {
        path,
        start_line,
        end_line,
        max_lines,
        max_bytes,
    } = invocation
    else {
        return Err(PrimitiveError::new(
            "invalid_primitive",
            "fs.read received a different primitive",
        ));
    };
    let path = resolve_read_path(context, path)?;
    let metadata = fs::metadata(&path).map_err(|error| {
        PrimitiveError::new(
            if error.kind() == std::io::ErrorKind::NotFound {
                "file_not_found"
            } else {
                "file_metadata_error"
            },
            format!("failed to read metadata for `{}`: {error}", path.display()),
        )
    })?;
    if !metadata.is_file() {
        return Err(PrimitiveError::new(
            "not_a_file",
            format!("`{}` is not a regular file", path.display()),
        ));
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(PrimitiveError::new(
            "file_too_large",
            format!(
                "`{}` is {} bytes; fs.read currently limits files to {} bytes",
                path.display(),
                metadata.len(),
                MAX_FILE_BYTES
            ),
        )
        .with_hint("request a narrower input or use an external streaming command"));
    }

    let bytes = fs::read(&path).map_err(|error| {
        PrimitiveError::new(
            "file_read_error",
            format!("failed to read `{}`: {error}", path.display()),
        )
    })?;
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Err(PrimitiveError::new(
            "binary_file",
            format!("`{}` appears to be a binary file", path.display()),
        ));
    }
    let text = String::from_utf8(bytes).map_err(|error| {
        PrimitiveError::new(
            "invalid_utf8",
            format!("`{}` is not valid UTF-8: {error}", path.display()),
        )
    })?;

    let lines = if text.is_empty() {
        Vec::new()
    } else {
        text.split_inclusive('\n').collect::<Vec<_>>()
    };
    let total_lines = lines.len();
    let requested_start = start_line.unwrap_or(1);
    if requested_start == 0 {
        return Err(PrimitiveError::new(
            "invalid_range",
            "start_line must be greater than zero",
        ));
    }
    if let Some(end) = end_line
        && *end < requested_start
    {
        return Err(PrimitiveError::new(
            "invalid_range",
            "end_line must be greater than or equal to start_line",
        ));
    }
    let requested_max_lines = max_lines.unwrap_or(DEFAULT_MAX_LINES);
    if requested_max_lines == 0 {
        return Err(PrimitiveError::new(
            "invalid_limit",
            "max_lines must be greater than zero",
        ));
    }
    let byte_limit = max_bytes
        .unwrap_or(context.output_limit_bytes)
        .min(context.output_limit_bytes);
    if byte_limit == 0 {
        return Err(PrimitiveError::new(
            "invalid_limit",
            "max_bytes must be greater than zero",
        ));
    }

    let effective_end = end_line
        .unwrap_or(total_lines)
        .min(total_lines)
        .max(requested_start.saturating_sub(1));
    let available = if requested_start > total_lines {
        0
    } else {
        effective_end.saturating_sub(requested_start) + 1
    };
    let selected_count = available.min(requested_max_lines);
    let selected = if selected_count == 0 {
        String::new()
    } else {
        lines[requested_start - 1..requested_start - 1 + selected_count].concat()
    };
    let (selected, byte_truncated) = truncate_utf8(&selected, byte_limit);
    let line_truncated = selected_count < available;
    let mut numbered = String::new();
    for (offset, line) in selected.split_inclusive('\n').enumerate() {
        let number = requested_start + offset;
        let _ = write!(numbered, "{number:>6}\t{line}");
        if !line.ends_with('\n') && offset + 1 < selected.split_inclusive('\n').count() {
            numbered.push('\n');
        }
    }
    let (numbered, numbered_truncated) = truncate_utf8(&numbered, byte_limit);
    let selected_end = selected_count
        .checked_sub(1)
        .map_or(0, |offset| requested_start + offset);
    let truncated = line_truncated || byte_truncated || numbered_truncated;
    let pipe_bytes = selected.as_bytes().to_vec();

    Ok(PrimitiveOutput {
        data: json!({
            "path": path,
            "text": selected,
            "start_line": requested_start,
            "end_line": selected_end,
            "total_lines": total_lines,
            "truncated": truncated
        }),
        stdout: OutputCapture {
            bytes: numbered.len() as u64,
            text: numbered,
            truncated,
            artifact: None,
        },
        bytes: pipe_bytes,
    })
}

fn truncate_utf8(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let mut end = 0;
    for (index, character) in text.char_indices() {
        let next = index + character.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    (text[..end].to_owned(), true)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use oshell_protocol::{PrimitiveContext, PrimitiveInvocation};

    use super::execute;
    use crate::test_support::TempDirectory;

    #[test]
    fn reads_a_line_range_with_numbered_stdout() {
        let directory = TempDirectory::new("read");
        fs::write(directory.path().join("file.txt"), "one\ntwo\nthree\n").expect("write file");
        let output = execute(
            &PrimitiveContext {
                cwd: directory.path().to_path_buf(),
                workspace_root: None,
                artifact_dir: std::env::temp_dir(),
                output_limit_bytes: 1024,
            },
            &PrimitiveInvocation::FsRead {
                path: PathBuf::from("file.txt"),
                start_line: Some(2),
                end_line: None,
                max_lines: Some(1),
                max_bytes: None,
            },
        )
        .expect("read succeeds");

        assert_eq!(output.data["text"], "two\n");
        assert_eq!(output.data["start_line"], 2);
        assert_eq!(output.data["end_line"], 2);
        assert_eq!(output.data["total_lines"], 3);
        assert!(output.stdout.text.contains("     2\ttwo\n"));
    }

    #[test]
    fn rejects_binary_files() {
        let directory = TempDirectory::new("read-binary");
        fs::write(directory.path().join("file.bin"), [0, 1, 2]).expect("write file");
        let error = execute(
            &PrimitiveContext {
                cwd: directory.path().to_path_buf(),
                workspace_root: None,
                artifact_dir: std::env::temp_dir(),
                output_limit_bytes: 1024,
            },
            &PrimitiveInvocation::FsRead {
                path: PathBuf::from("file.bin"),
                start_line: None,
                end_line: None,
                max_lines: None,
                max_bytes: None,
            },
        )
        .expect_err("binary file should fail");

        assert_eq!(error.code, "binary_file");
    }

    #[test]
    fn truncates_read_output_to_the_byte_budget() {
        let directory = TempDirectory::new("read-truncate");
        fs::write(directory.path().join("file.txt"), "1234567890").expect("write file");
        let output = execute(
            &PrimitiveContext {
                cwd: directory.path().to_path_buf(),
                workspace_root: None,
                artifact_dir: std::env::temp_dir(),
                output_limit_bytes: 5,
            },
            &PrimitiveInvocation::FsRead {
                path: PathBuf::from("file.txt"),
                start_line: None,
                end_line: None,
                max_lines: None,
                max_bytes: None,
            },
        )
        .expect("read succeeds");

        assert_eq!(output.data["text"], "12345");
        assert_eq!(output.data["truncated"], true);
        assert!(output.stdout.truncated);
    }
}
