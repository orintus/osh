use std::{fmt::Write as _, fs};

use osh_protocol::{
    OutputCapture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::resolve_write_path;

const MAX_WRITE_FILE_BYTES: usize = 16 * 1024 * 1024;

pub fn execute(
    context: &PrimitiveContext,
    invocation: &PrimitiveInvocation,
) -> Result<PrimitiveOutput, PrimitiveError> {
    let PrimitiveInvocation::FsWrite {
        path,
        content,
        expected_sha256,
        create_only,
    } = invocation
    else {
        return Err(PrimitiveError::new(
            "invalid_primitive",
            "fs.write received a different primitive",
        ));
    };
    if content.len() > MAX_WRITE_FILE_BYTES {
        return Err(PrimitiveError::new(
            "file_too_large",
            format!(
                "content is {} bytes; fs.write currently limits files to {} bytes",
                content.len(),
                MAX_WRITE_FILE_BYTES
            ),
        ));
    }
    let path = resolve_write_path(context, path)?;
    let existing = fs::metadata(&path);
    let (before_sha256, permissions) = match existing {
        Ok(metadata) => {
            if *create_only {
                return Err(PrimitiveError::new(
                    "file_exists",
                    format!("`{}` already exists", path.display()),
                ));
            }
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
            if bytes[..bytes.len().min(8192)].contains(&0) {
                return Err(PrimitiveError::new(
                    "binary_file",
                    format!("`{}` appears to be a binary file", path.display()),
                ));
            }
            let current = sha256(&bytes);
            if let Some(expected) = expected_sha256
                && expected.trim().to_ascii_lowercase() != current
            {
                return Err(PrimitiveError::new(
                    "content_changed",
                    format!(
                        "`{}` hash does not match the expected content",
                        path.display()
                    ),
                )
                .with_hint(format!("read the file again; current sha256 is {current}")));
            }
            (Some(current), Some(metadata.permissions()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if expected_sha256.is_some() {
                return Err(PrimitiveError::new(
                    "content_changed",
                    format!("`{}` does not exist", path.display()),
                )
                .with_hint("omit expected_sha256 when creating a new file"));
            }
            (None, None)
        }
        Err(error) => {
            return Err(PrimitiveError::new(
                "file_metadata_error",
                format!("failed to inspect `{}`: {error}", path.display()),
            ));
        }
    };

    let after_sha256 = sha256(content.as_bytes());
    let changed = before_sha256.as_deref() != Some(after_sha256.as_str());
    if changed {
        crate::patch::atomic_replace(&path, content.as_bytes(), permissions)?;
    }
    let summary = if changed {
        format!(
            "wrote {} ({} bytes, sha256 {after_sha256})\n",
            path.display(),
            content.len()
        )
    } else {
        format!("unchanged {}\n", path.display())
    };
    Ok(PrimitiveOutput {
        data: json!({
            "path": path,
            "changed": changed,
            "bytes": content.len(),
            "before_sha256": before_sha256,
            "after_sha256": after_sha256
        }),
        stdout: OutputCapture {
            bytes: summary.len() as u64,
            text: summary,
            truncated: false,
            artifact: None,
        },
        bytes: content.as_bytes().to_vec(),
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

    use super::{execute, sha256};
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
    fn creates_a_new_utf8_file() {
        let directory = TempDirectory::new("write-new");
        let output = execute(
            &context(&directory),
            &PrimitiveInvocation::FsWrite {
                path: PathBuf::from("new.txt"),
                content: "hello\n".to_owned(),
                expected_sha256: None,
                create_only: true,
            },
        )
        .expect("write succeeds");
        assert_eq!(output.data["changed"], true);
        assert_eq!(
            fs::read_to_string(directory.path().join("new.txt")).expect("new file"),
            "hello\n"
        );
    }

    #[test]
    fn overwrites_with_hash_check() {
        let directory = TempDirectory::new("write-existing");
        let path = directory.path().join("file.txt");
        fs::write(&path, "before").expect("initial file");
        let output = execute(
            &context(&directory),
            &PrimitiveInvocation::FsWrite {
                path: PathBuf::from("file.txt"),
                content: "after".to_owned(),
                expected_sha256: Some(sha256(b"before")),
                create_only: false,
            },
        )
        .expect("overwrite succeeds");
        assert_eq!(output.data["changed"], true);
        assert_eq!(fs::read_to_string(path).expect("updated file"), "after");
    }

    #[test]
    fn rejects_stale_or_create_only_conflicts() {
        let directory = TempDirectory::new("write-conflict");
        let path = directory.path().join("file.txt");
        fs::write(&path, "current").expect("initial file");
        let stale = execute(
            &context(&directory),
            &PrimitiveInvocation::FsWrite {
                path: PathBuf::from("file.txt"),
                content: "replacement".to_owned(),
                expected_sha256: Some(sha256(b"stale")),
                create_only: false,
            },
        )
        .expect_err("stale hash");
        assert_eq!(stale.code, "content_changed");

        let create_only = execute(
            &context(&directory),
            &PrimitiveInvocation::FsWrite {
                path: PathBuf::from("file.txt"),
                content: "replacement".to_owned(),
                expected_sha256: None,
                create_only: true,
            },
        )
        .expect_err("create only conflict");
        assert_eq!(create_only.code, "file_exists");
        assert_eq!(fs::read_to_string(path).expect("unchanged file"), "current");
    }
}
