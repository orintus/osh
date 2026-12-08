use std::fs;

use osh_protocol::{
    OutputCapture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
};
use serde_json::json;

use crate::resolve_write_path;

pub fn execute(
    context: &PrimitiveContext,
    invocation: &PrimitiveInvocation,
) -> Result<PrimitiveOutput, PrimitiveError> {
    let PrimitiveInvocation::FsMkdir { path } = invocation else {
        return Err(PrimitiveError::new(
            "invalid_primitive",
            "fs.mkdir received a different primitive",
        ));
    };
    let path = resolve_write_path(context, path)?;
    let changed = match fs::metadata(&path) {
        Ok(metadata) if metadata.is_dir() => false,
        Ok(_) => {
            return Err(PrimitiveError::new(
                "not_a_directory",
                format!("`{}` exists and is not a directory", path.display()),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&path).map_err(|error| {
                PrimitiveError::new(
                    "directory_create_error",
                    format!("failed to create `{}`: {error}", path.display()),
                )
            })?;
            true
        }
        Err(error) => {
            return Err(PrimitiveError::new(
                "file_metadata_error",
                format!("failed to inspect `{}`: {error}", path.display()),
            ));
        }
    };
    let summary = if changed {
        format!("created directory {}\n", path.display())
    } else {
        format!("directory already exists {}\n", path.display())
    };
    Ok(PrimitiveOutput {
        data: json!({
            "path": path,
            "changed": changed,
            "directory": true
        }),
        stdout: OutputCapture {
            bytes: summary.len() as u64,
            text: summary,
            truncated: false,
            artifact: None,
        },
        bytes: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use osh_protocol::{PrimitiveContext, PrimitiveInvocation};

    use super::execute;
    use crate::test_support::TempDirectory;

    fn context(directory: &TempDirectory) -> PrimitiveContext {
        PrimitiveContext {
            cwd: directory.path().to_path_buf(),
            workspace_root: None,
            artifact_dir: std::env::temp_dir(),
            output_limit_bytes: 1024,
        }
    }

    #[test]
    fn creates_a_directory_idempotently() {
        let directory = TempDirectory::new("mkdir");
        let invocation = PrimitiveInvocation::FsMkdir {
            path: PathBuf::from("new-dir"),
        };
        let output = execute(&context(&directory), &invocation).expect("mkdir succeeds");
        assert_eq!(output.data["changed"], true);
        assert!(directory.path().join("new-dir").is_dir());

        let output = execute(&context(&directory), &invocation).expect("mkdir is idempotent");
        assert_eq!(output.data["changed"], false);
    }

    #[test]
    fn rejects_files_and_missing_parents() {
        let directory = TempDirectory::new("mkdir-invalid");
        fs::write(directory.path().join("file.txt"), "file").expect("file");
        let file_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsMkdir {
                path: PathBuf::from("file.txt"),
            },
        )
        .expect_err("file rejection");
        assert_eq!(file_error.code, "not_a_directory");

        let parent_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsMkdir {
                path: PathBuf::from("missing/child"),
            },
        )
        .expect_err("missing parent rejection");
        assert_eq!(parent_error.code, "path_not_found");
    }
}
