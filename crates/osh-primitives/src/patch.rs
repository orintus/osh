use std::{
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use osh_protocol::{
    OutputCapture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::resolve_write_path;

const MAX_PATCH_FILE_BYTES: u64 = 16 * 1024 * 1024;

pub fn execute(
    context: &PrimitiveContext,
    invocation: &PrimitiveInvocation,
) -> Result<PrimitiveOutput, PrimitiveError> {
    let PrimitiveInvocation::FsPatch {
        path,
        expected_sha256,
        edits,
    } = invocation
    else {
        return Err(PrimitiveError::new(
            "invalid_primitive",
            "fs.patch received a different primitive",
        ));
    };
    if edits.is_empty() {
        return Err(PrimitiveError::new(
            "invalid_patch",
            "fs.patch requires at least one edit",
        ));
    }
    let path = resolve_write_path(context, path)?;
    let metadata = fs::metadata(&path).map_err(|error| {
        PrimitiveError::new(
            "file_metadata_error",
            format!("failed to inspect `{}`: {error}", path.display()),
        )
    })?;
    if !metadata.is_file() {
        return Err(PrimitiveError::new(
            "not_a_file",
            format!("`{}` is not a regular file", path.display()),
        ));
    }
    if metadata.len() > MAX_PATCH_FILE_BYTES {
        return Err(PrimitiveError::new(
            "file_too_large",
            format!(
                "`{}` is {} bytes; fs.patch currently limits files to {} bytes",
                path.display(),
                metadata.len(),
                MAX_PATCH_FILE_BYTES
            ),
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
    let original = String::from_utf8(bytes).map_err(|error| {
        PrimitiveError::new(
            "invalid_utf8",
            format!("`{}` is not valid UTF-8: {error}", path.display()),
        )
    })?;
    let original_hash = sha256(original.as_bytes());
    if let Some(expected) = expected_sha256
        && expected.trim().to_ascii_lowercase() != original_hash
    {
        return Err(PrimitiveError::new(
            "content_changed",
            format!(
                "`{}` hash does not match the expected content",
                path.display()
            ),
        )
        .with_hint(format!(
            "read the file again; current sha256 is {original_hash}"
        )));
    }

    let mut patched = original.clone();
    for (index, edit) in edits.iter().enumerate() {
        if edit.old_text.is_empty() {
            return Err(PrimitiveError::new(
                "invalid_patch",
                format!("edit {} has an empty old_text", index + 1),
            ));
        }
        let occurrence_count = patched.match_indices(&edit.old_text).count();
        match occurrence_count {
            0 => {
                return Err(PrimitiveError::new(
                    "patch_no_match",
                    format!("edit {} did not match the current file", index + 1),
                )
                .with_hint("read the latest file content and retry with exact context"));
            }
            1 => {}
            count => {
                return Err(PrimitiveError::new(
                    "patch_ambiguous",
                    format!(
                        "edit {} matched {count} locations; provide more surrounding context",
                        index + 1
                    ),
                ));
            }
        }
        let start = patched
            .find(&edit.old_text)
            .ok_or_else(|| PrimitiveError::new("patch_no_match", "patch target disappeared"))?;
        patched.replace_range(start..start + edit.old_text.len(), &edit.new_text);
    }

    let patched_hash = sha256(patched.as_bytes());
    let changed = patched != original;
    if changed {
        atomic_replace(&path, patched.as_bytes(), Some(metadata.permissions()))?;
    }
    let summary = if changed {
        format!(
            "patched {} ({} edits, sha256 {patched_hash})\n",
            path.display(),
            edits.len()
        )
    } else {
        format!("unchanged {}\n", path.display())
    };
    let pipe_bytes = summary.as_bytes().to_vec();

    Ok(PrimitiveOutput {
        data: json!({
            "path": path,
            "changed": changed,
            "edits": edits.len(),
            "before_sha256": original_hash,
            "after_sha256": patched_hash
        }),
        stdout: OutputCapture {
            bytes: summary.len() as u64,
            text: summary,
            truncated: false,
            artifact: None,
        },
        bytes: pipe_bytes,
    })
}

pub(crate) fn atomic_replace(
    path: &Path,
    contents: &[u8],
    permissions: Option<fs::Permissions>,
) -> Result<(), PrimitiveError> {
    let parent = path.parent().ok_or_else(|| {
        PrimitiveError::new(
            "file_write_error",
            format!("`{}` has no parent directory", path.display()),
        )
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| PrimitiveError::new("file_write_error", error.to_string()))?
        .as_nanos();
    let temporary = parent.join(format!(
        ".osh-{file_name}-{}-{nonce}.tmp",
        std::process::id()
    ));

    let write_result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| {
                PrimitiveError::new(
                    "file_write_error",
                    format!("failed to create temporary file: {error}"),
                )
            })?;
        file.write_all(contents).map_err(|error| {
            PrimitiveError::new(
                "file_write_error",
                format!("failed to write temporary file: {error}"),
            )
        })?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions).map_err(|error| {
                PrimitiveError::new(
                    "file_write_error",
                    format!("failed to preserve file permissions: {error}"),
                )
            })?;
        }
        file.sync_all().map_err(|error| {
            PrimitiveError::new(
                "file_write_error",
                format!("failed to sync temporary file: {error}"),
            )
        })?;
        fs::rename(&temporary, path).map_err(|error| {
            PrimitiveError::new(
                "file_write_error",
                format!("failed to atomically replace `{}`: {error}", path.display()),
            )
        })
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    write_result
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

    use osh_protocol::{PatchEdit, PrimitiveContext, PrimitiveInvocation};

    use super::{execute, sha256};
    use crate::test_support::TempDirectory;

    #[test]
    fn applies_unique_exact_replacements_atomically() {
        let directory = TempDirectory::new("patch");
        let path = directory.path().join("file.txt");
        fs::write(&path, "before\nold value\nafter\n").expect("write file");
        let output = execute(
            &PrimitiveContext {
                cwd: directory.path().to_path_buf(),
                workspace_root: None,
                artifact_dir: std::env::temp_dir(),
                output_limit_bytes: 1024,
            },
            &PrimitiveInvocation::FsPatch {
                path: PathBuf::from("file.txt"),
                expected_sha256: Some(sha256(b"before\nold value\nafter\n")),
                edits: vec![PatchEdit {
                    old_text: "old value".to_owned(),
                    new_text: "new value".to_owned(),
                }],
            },
        )
        .expect("patch succeeds");

        assert_eq!(output.data["changed"], true);
        assert_eq!(
            fs::read_to_string(&path).expect("read patched file"),
            "before\nnew value\nafter\n"
        );
        assert!(
            fs::read_dir(directory.path())
                .expect("read directory")
                .all(|entry| !entry
                    .expect("directory entry")
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".osh-"))
        );
    }

    #[test]
    fn rejects_ambiguous_or_changed_content() {
        let directory = TempDirectory::new("patch-reject");
        let path = directory.path().join("file.txt");
        fs::write(&path, "same same\n").expect("write file");
        let ambiguous = execute(
            &PrimitiveContext {
                cwd: directory.path().to_path_buf(),
                workspace_root: None,
                artifact_dir: std::env::temp_dir(),
                output_limit_bytes: 1024,
            },
            &PrimitiveInvocation::FsPatch {
                path: PathBuf::from("file.txt"),
                expected_sha256: None,
                edits: vec![PatchEdit {
                    old_text: "same".to_owned(),
                    new_text: "changed".to_owned(),
                }],
            },
        )
        .expect_err("ambiguous edit should fail");
        assert_eq!(ambiguous.code, "patch_ambiguous");

        let changed = execute(
            &PrimitiveContext {
                cwd: directory.path().to_path_buf(),
                workspace_root: None,
                artifact_dir: std::env::temp_dir(),
                output_limit_bytes: 1024,
            },
            &PrimitiveInvocation::FsPatch {
                path: PathBuf::from("file.txt"),
                expected_sha256: Some("incorrect".to_owned()),
                edits: vec![PatchEdit {
                    old_text: "same same\n".to_owned(),
                    new_text: "changed\n".to_owned(),
                }],
            },
        )
        .expect_err("hash mismatch should fail");
        assert_eq!(changed.code, "content_changed");
    }
}
