use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use osh_protocol::{
    OutputCapture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
};
use serde_json::json;

use crate::resolve_write_path;

pub fn execute(
    context: &PrimitiveContext,
    invocation: &PrimitiveInvocation,
) -> Result<PrimitiveOutput, PrimitiveError> {
    let PrimitiveInvocation::FsCopy {
        source,
        destination,
        overwrite,
    } = invocation
    else {
        return Err(PrimitiveError::new(
            "invalid_primitive",
            "fs.copy received a different primitive",
        ));
    };
    let source = resolve_write_path(context, source)?;
    let destination = resolve_write_path(context, destination)?;
    let source_metadata = match fs::metadata(&source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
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
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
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

    let temporary = temporary_path(&destination)?;
    let copy_result = (|| {
        let mut input = File::open(&source).map_err(|error| {
            PrimitiveError::new(
                "file_copy_error",
                format!("failed to open `{}`: {error}", source.display()),
            )
        })?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| {
                PrimitiveError::new(
                    "file_copy_error",
                    format!(
                        "failed to create temporary file `{}`: {error}",
                        temporary.display()
                    ),
                )
            })?;
        io::copy(&mut input, &mut output).map_err(|error| {
            PrimitiveError::new(
                "file_copy_error",
                format!("failed to copy `{}`: {error}", source.display()),
            )
        })?;
        output
            .set_permissions(source_metadata.permissions())
            .map_err(|error| {
                PrimitiveError::new(
                    "file_copy_error",
                    format!("failed to preserve file permissions: {error}"),
                )
            })?;
        output.sync_all().map_err(|error| {
            PrimitiveError::new(
                "file_copy_error",
                format!("failed to sync copied file: {error}"),
            )
        })?;
        publish(&temporary, &destination, *overwrite)
    })();
    if copy_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    copy_result?;

    Ok(output(
        &source,
        &destination,
        source_metadata.len(),
        true,
        destination_exists,
    ))
}

fn temporary_path(destination: &Path) -> Result<PathBuf, PrimitiveError> {
    let parent = destination.parent().ok_or_else(|| {
        PrimitiveError::new(
            "file_copy_error",
            format!("`{}` has no parent directory", destination.display()),
        )
    })?;
    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| PrimitiveError::new("file_copy_error", error.to_string()))?
        .as_nanos();
    Ok(parent.join(format!(
        ".osh-copy-{file_name}-{}-{nonce}.tmp",
        std::process::id()
    )))
}

fn publish(temporary: &Path, destination: &Path, overwrite: bool) -> Result<(), PrimitiveError> {
    if overwrite {
        return fs::rename(temporary, destination).map_err(|error| {
            PrimitiveError::new(
                "file_copy_error",
                format!(
                    "failed to replace `{}` atomically: {error}",
                    destination.display()
                ),
            )
        });
    }
    fs::hard_link(temporary, destination).map_err(|error| {
        PrimitiveError::new(
            "file_copy_error",
            format!(
                "failed to publish `{}` without overwriting: {error}",
                destination.display()
            ),
        )
    })?;
    fs::remove_file(temporary).map_err(|error| {
        PrimitiveError::new(
            "file_copy_error",
            format!(
                "copied `{}` but failed to remove temporary file `{}`: {error}",
                destination.display(),
                temporary.display()
            ),
        )
    })
}

fn output(
    source: &Path,
    destination: &Path,
    bytes: u64,
    changed: bool,
    overwritten: bool,
) -> PrimitiveOutput {
    let summary = if changed {
        format!(
            "copied {} to {} ({} bytes)\n",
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
    fn copies_a_regular_file_without_overwriting_by_default() {
        let directory = TempDirectory::new("copy-file");
        fs::write(directory.path().join("source.txt"), "content\n").expect("source");
        fs::write(directory.path().join("target.txt"), "existing\n").expect("target");

        let conflict = execute(
            &context(&directory),
            &PrimitiveInvocation::FsCopy {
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
            &PrimitiveInvocation::FsCopy {
                source: PathBuf::from("source.txt"),
                destination: PathBuf::from("copied.txt"),
                overwrite: false,
            },
        )
        .expect("copy succeeds");
        assert_eq!(output.data["changed"], true);
        assert_eq!(
            fs::read_to_string(directory.path().join("source.txt")).expect("source content"),
            "content\n"
        );
        assert_eq!(
            fs::read_to_string(directory.path().join("copied.txt")).expect("copied content"),
            "content\n"
        );
    }

    #[test]
    fn overwrites_and_treats_identical_paths_as_unchanged() {
        let directory = TempDirectory::new("copy-overwrite");
        fs::write(directory.path().join("source.txt"), "content\n").expect("source");
        fs::write(directory.path().join("target.txt"), "existing\n").expect("target");

        let output = execute(
            &context(&directory),
            &PrimitiveInvocation::FsCopy {
                source: PathBuf::from("source.txt"),
                destination: PathBuf::from("target.txt"),
                overwrite: true,
            },
        )
        .expect("overwrite copy");
        assert_eq!(output.data["overwritten"], true);
        assert_eq!(
            fs::read_to_string(directory.path().join("target.txt")).expect("target content"),
            "content\n"
        );

        let unchanged = execute(
            &context(&directory),
            &PrimitiveInvocation::FsCopy {
                source: PathBuf::from("target.txt"),
                destination: PathBuf::from("target.txt"),
                overwrite: false,
            },
        )
        .expect("identical copy");
        assert_eq!(unchanged.data["changed"], false);
    }

    #[test]
    fn rejects_directories_missing_sources_and_missing_parents() {
        let directory = TempDirectory::new("copy-invalid");
        fs::create_dir(directory.path().join("sub")).expect("subdirectory");

        let directory_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsCopy {
                source: PathBuf::from("sub"),
                destination: PathBuf::from("other"),
                overwrite: false,
            },
        )
        .expect_err("directory rejection");
        assert_eq!(directory_error.code, "not_a_file");

        let missing_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsCopy {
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
            &PrimitiveInvocation::FsCopy {
                source: PathBuf::from("source.txt"),
                destination: PathBuf::from("missing/child.txt"),
                overwrite: false,
            },
        )
        .expect_err("missing parent rejection");
        assert_eq!(parent_error.code, "path_not_found");
    }
}
