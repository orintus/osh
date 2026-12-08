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
    let PrimitiveInvocation::FsMove {
        source,
        destination,
        overwrite,
    } = invocation
    else {
        return Err(PrimitiveError::new(
            "invalid_primitive",
            "fs.move received a different primitive",
        ));
    };
    let source = resolve_write_path(context, source)?;
    let destination = resolve_write_path(context, destination)?;
    let source_metadata = match fs::metadata(&source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(PrimitiveError::new(
                "path_not_found",
                format!("`{}` does not exist", source.display()),
            ));
        }
        Err(error) => {
            return Err(PrimitiveError::new(
                "file_metadata_error",
                format!("failed to inspect `{}`: {error}", source.display()),
            ));
        }
    };
    if !source_metadata.is_file() {
        return Err(PrimitiveError::new(
            "not_a_file",
            format!("`{}` is not a regular file", source.display()),
        ));
    }
    if source == destination {
        return Ok(output(
            &source,
            &destination,
            source_metadata.len(),
            false,
            false,
        ));
    }

    let destination_exists = match fs::metadata(&destination) {
        Ok(metadata) if metadata.is_file() => true,
        Ok(_) => {
            return Err(PrimitiveError::new(
                "not_a_file",
                format!("`{}` is not a regular file", destination.display()),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(PrimitiveError::new(
                "file_metadata_error",
                format!("failed to inspect `{}`: {error}", destination.display()),
            ));
        }
    };
    if destination_exists && !overwrite {
        return Err(PrimitiveError::new(
            "destination_exists",
            format!("`{}` already exists", destination.display()),
        )
        .with_hint("set overwrite=true to replace the destination file"));
    }

    fs::rename(&source, &destination).map_err(|error| {
        PrimitiveError::new(
            "file_move_error",
            format!(
                "failed to move `{}` to `{}`: {error}",
                source.display(),
                destination.display()
            ),
        )
    })?;
    Ok(output(
        &source,
        &destination,
        source_metadata.len(),
        true,
        destination_exists,
    ))
}

fn output(
    source: &std::path::Path,
    destination: &std::path::Path,
    bytes: u64,
    changed: bool,
    overwritten: bool,
) -> PrimitiveOutput {
    let summary = if changed {
        format!(
            "moved {} to {} ({} bytes)\n",
            source.display(),
            destination.display(),
            bytes
        )
    } else {
        format!(
            "source and destination are the same: {}\n",
            source.display()
        )
    };
    PrimitiveOutput {
        data: json!({
            "source": source,
            "destination": destination,
            "changed": changed,
            "bytes": bytes,
            "overwritten": overwritten
        }),
        stdout: OutputCapture {
            bytes: summary.len() as u64,
            text: summary,
            truncated: false,
            artifact: None,
        },
        bytes: Vec::new(),
    }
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
    fn moves_a_regular_file_without_overwriting_by_default() {
        let directory = TempDirectory::new("move-file");
        fs::write(directory.path().join("source.txt"), "content\n").expect("source");
        fs::write(directory.path().join("target.txt"), "existing\n").expect("target");

        let conflict = execute(
            &context(&directory),
            &PrimitiveInvocation::FsMove {
                source: PathBuf::from("source.txt"),
                destination: PathBuf::from("target.txt"),
                overwrite: false,
            },
        )
        .expect_err("destination rejection");
        assert_eq!(conflict.code, "destination_exists");
        assert_eq!(
            fs::read_to_string(directory.path().join("target.txt")).expect("target content"),
            "existing\n"
        );

        let output = execute(
            &context(&directory),
            &PrimitiveInvocation::FsMove {
                source: PathBuf::from("source.txt"),
                destination: PathBuf::from("moved.txt"),
                overwrite: false,
            },
        )
        .expect("move succeeds");
        assert_eq!(output.data["changed"], true);
        assert!(!directory.path().join("source.txt").exists());
        assert_eq!(
            fs::read_to_string(directory.path().join("moved.txt")).expect("moved content"),
            "content\n"
        );
    }

    #[test]
    fn overwrites_and_treats_identical_paths_as_unchanged() {
        let directory = TempDirectory::new("move-overwrite");
        fs::write(directory.path().join("source.txt"), "content\n").expect("source");
        fs::write(directory.path().join("target.txt"), "existing\n").expect("target");

        let output = execute(
            &context(&directory),
            &PrimitiveInvocation::FsMove {
                source: PathBuf::from("source.txt"),
                destination: PathBuf::from("target.txt"),
                overwrite: true,
            },
        )
        .expect("overwrite move");
        assert_eq!(output.data["overwritten"], true);
        assert_eq!(
            fs::read_to_string(directory.path().join("target.txt")).expect("target content"),
            "content\n"
        );

        let unchanged = execute(
            &context(&directory),
            &PrimitiveInvocation::FsMove {
                source: PathBuf::from("target.txt"),
                destination: PathBuf::from("target.txt"),
                overwrite: false,
            },
        )
        .expect("identical move");
        assert_eq!(unchanged.data["changed"], false);
    }

    #[test]
    fn rejects_directories_missing_sources_and_missing_parents() {
        let directory = TempDirectory::new("move-invalid");
        fs::create_dir(directory.path().join("sub")).expect("subdirectory");

        let directory_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsMove {
                source: PathBuf::from("sub"),
                destination: PathBuf::from("other"),
                overwrite: false,
            },
        )
        .expect_err("directory rejection");
        assert_eq!(directory_error.code, "not_a_file");

        let missing_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsMove {
                source: PathBuf::from("missing.txt"),
                destination: PathBuf::from("other.txt"),
                overwrite: false,
            },
        )
        .expect_err("missing source rejection");
        assert_eq!(missing_error.code, "path_not_found");

        fs::write(directory.path().join("source.txt"), "content\n").expect("source");
        let parent_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsMove {
                source: PathBuf::from("source.txt"),
                destination: PathBuf::from("missing/child.txt"),
                overwrite: false,
            },
        )
        .expect_err("missing parent rejection");
        assert_eq!(parent_error.code, "path_not_found");
    }
}
