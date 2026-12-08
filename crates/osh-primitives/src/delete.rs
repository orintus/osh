use std::{fmt::Write as _, fs};

use osh_protocol::{
    OutputCapture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::resolve_write_path;

pub fn execute(
    context: &PrimitiveContext,
    invocation: &PrimitiveInvocation,
) -> Result<PrimitiveOutput, PrimitiveError> {
    let PrimitiveInvocation::FsDelete { path } = invocation else {
        return Err(PrimitiveError::new(
            "invalid_primitive",
            "fs.delete received a different primitive",
        ));
    };
    let path = resolve_write_path(context, path)?;
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(PrimitiveError::new(
                "path_not_found",
                format!("`{}` does not exist", path.display()),
            ));
        }
        Err(error) => {
            return Err(PrimitiveError::new(
                "file_metadata_error",
                format!("failed to inspect `{}`: {error}", path.display()),
            ));
        }
    };
    if !metadata.is_file() {
        return Err(PrimitiveError::new(
            "not_a_file",
            format!("`{}` is not a regular file", path.display()),
        ));
    }
    let bytes = fs::read(&path).map_err(|error| {
        PrimitiveError::new(
            "file_read_error",
            format!("failed to read `{}`: {error}", path.display()),
        )
    })?;
    let digest = sha256(&bytes);
    fs::remove_file(&path).map_err(|error| {
        PrimitiveError::new(
            "file_delete_error",
            format!("failed to delete `{}`: {error}", path.display()),
        )
    })?;
    let summary = format!(
        "deleted {} ({} bytes, sha256 {digest})\n",
        path.display(),
        bytes.len()
    );
    Ok(PrimitiveOutput {
        data: json!({
            "path": path,
            "deleted": true,
            "bytes": bytes.len(),
            "before_sha256": digest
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

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    encoded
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
    fn deletes_a_regular_file() {
        let directory = TempDirectory::new("delete-file");
        let path = directory.path().join("file.txt");
        fs::write(&path, "delete me").expect("initial file");
        let output = execute(
            &context(&directory),
            &PrimitiveInvocation::FsDelete {
                path: PathBuf::from("file.txt"),
            },
        )
        .expect("delete succeeds");
        assert_eq!(output.data["deleted"], true);
        assert!(!path.exists());
    }

    #[test]
    fn rejects_directories_and_missing_files() {
        let directory = TempDirectory::new("delete-invalid");
        fs::create_dir(directory.path().join("sub")).expect("subdirectory");
        let directory_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsDelete {
                path: PathBuf::from("sub"),
            },
        )
        .expect_err("directory rejection");
        assert_eq!(directory_error.code, "not_a_file");

        let missing_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsDelete {
                path: PathBuf::from("missing.txt"),
            },
        )
        .expect_err("missing file rejection");
        assert_eq!(missing_error.code, "path_not_found");
    }
}
