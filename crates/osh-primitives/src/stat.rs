use std::{fs, time::UNIX_EPOCH};

use osh_protocol::{
    OutputCapture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
};
use serde_json::json;

use crate::resolve_read_path;

pub fn execute(
    context: &PrimitiveContext,
    invocation: &PrimitiveInvocation,
) -> Result<PrimitiveOutput, PrimitiveError> {
    let PrimitiveInvocation::FsStat { path } = invocation else {
        return Err(PrimitiveError::new(
            "invalid_primitive",
            "fs.stat received a different primitive",
        ));
    };
    let path = resolve_read_path(context, path)?;
    let metadata = fs::metadata(&path).map_err(|error| {
        PrimitiveError::new(
            if error.kind() == std::io::ErrorKind::NotFound {
                "path_not_found"
            } else {
                "file_metadata_error"
            },
            format!("failed to inspect `{}`: {error}", path.display()),
        )
    })?;
    let kind = node_kind(&metadata);
    let modified_unix_ms = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .and_then(|duration| u64::try_from(duration.as_millis()).ok());
    let readonly = metadata.permissions().readonly();
    let summary = format!(
        "{}: {kind}, {} bytes, readonly={readonly}\n",
        path.display(),
        metadata.len()
    );
    Ok(PrimitiveOutput {
        data: json!({
            "path": path,
            "kind": kind,
            "size": metadata.len(),
            "readonly": readonly,
            "modified_unix_ms": modified_unix_ms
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

fn node_kind(metadata: &fs::Metadata) -> &'static str {
    let file_type = metadata.file_type();
    if file_type.is_file() {
        "file"
    } else if file_type.is_dir() {
        "directory"
    } else if file_type.is_symlink() {
        "symlink"
    } else {
        "other"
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
    fn describes_files_and_directories() {
        let directory = TempDirectory::new("stat");
        fs::write(directory.path().join("file.txt"), "content\n").expect("file");
        fs::create_dir(directory.path().join("sub")).expect("subdirectory");

        let file = execute(
            &context(&directory),
            &PrimitiveInvocation::FsStat {
                path: PathBuf::from("file.txt"),
            },
        )
        .expect("file stat");
        assert_eq!(file.data["kind"], "file");
        assert_eq!(file.data["size"], 8);
        assert_eq!(file.data["readonly"], false);

        let subdirectory = execute(
            &context(&directory),
            &PrimitiveInvocation::FsStat {
                path: PathBuf::from("sub"),
            },
        )
        .expect("directory stat");
        assert_eq!(subdirectory.data["kind"], "directory");
    }

    #[test]
    fn rejects_missing_paths() {
        let directory = TempDirectory::new("stat-missing");
        let error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsStat {
                path: PathBuf::from("missing"),
            },
        )
        .expect_err("missing path");
        assert_eq!(error.code, "path_not_found");
    }
}
