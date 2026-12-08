use std::{fmt::Write as _, fs, path::Path};

use osh_protocol::{
    OutputCapture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
};
use serde_json::{Value, json};

use crate::resolve_read_path;

const DEFAULT_MAX_ENTRIES: usize = 200;
const MAX_ENTRY_LIMIT: usize = 1000;

pub fn execute(
    context: &PrimitiveContext,
    invocation: &PrimitiveInvocation,
) -> Result<PrimitiveOutput, PrimitiveError> {
    let PrimitiveInvocation::FsList {
        path,
        recursive,
        include_hidden,
        max_entries,
    } = invocation
    else {
        return Err(PrimitiveError::new(
            "invalid_primitive",
            "fs.list received a different primitive",
        ));
    };
    let max_entries = max_entries.unwrap_or(DEFAULT_MAX_ENTRIES);
    if max_entries == 0 || max_entries > MAX_ENTRY_LIMIT {
        return Err(PrimitiveError::new(
            "invalid_limit",
            format!("max_entries must be between 1 and {MAX_ENTRY_LIMIT}"),
        ));
    }
    let root = resolve_read_path(context, path.as_deref().unwrap_or_else(|| Path::new(".")))?;
    let metadata = fs::metadata(&root).map_err(|error| {
        PrimitiveError::new(
            "file_metadata_error",
            format!("failed to inspect `{}`: {error}", root.display()),
        )
    })?;
    if !metadata.is_dir() {
        return Err(PrimitiveError::new(
            "not_a_directory",
            format!("`{}` is not a directory", root.display()),
        ));
    }

    let mut entries = Vec::new();
    let mut truncated = false;
    walk(
        &root,
        &root,
        *recursive,
        *include_hidden,
        max_entries,
        &mut entries,
        &mut truncated,
    )?;
    let mut summary = String::new();
    for entry in &entries {
        let _ = writeln!(
            summary,
            "{}\t{}\t{} bytes",
            entry["kind"].as_str().unwrap_or("other"),
            entry["path"].as_str().unwrap_or_default(),
            entry["size"].as_u64().unwrap_or_default()
        );
    }
    if entries.is_empty() {
        summary.push_str("(empty)\n");
    }
    if truncated {
        summary.push_str("(truncated)\n");
    }

    Ok(PrimitiveOutput {
        data: json!({
            "path": root,
            "recursive": recursive,
            "include_hidden": include_hidden,
            "entries": entries,
            "truncated": truncated
        }),
        stdout: OutputCapture {
            bytes: summary.len() as u64,
            text: summary,
            truncated,
            artifact: None,
        },
        bytes: Vec::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn walk(
    root: &Path,
    directory: &Path,
    recursive: bool,
    include_hidden: bool,
    max_entries: usize,
    entries: &mut Vec<Value>,
    truncated: &mut bool,
) -> Result<(), PrimitiveError> {
    let mut children = fs::read_dir(directory)
        .map_err(|error| {
            PrimitiveError::new(
                "directory_read_error",
                format!("failed to list `{}`: {error}", directory.display()),
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            PrimitiveError::new(
                "directory_read_error",
                format!(
                    "failed to read an entry under `{}`: {error}",
                    directory.display()
                ),
            )
        })?;
    children.sort_by_key(|entry| entry.file_name());

    for child in children {
        let name = child.file_name();
        if !include_hidden && name.to_string_lossy().starts_with('.') {
            continue;
        }
        if entries.len() >= max_entries {
            *truncated = true;
            return Ok(());
        }
        let child_path = child.path();
        let metadata = fs::symlink_metadata(&child_path).map_err(|error| {
            PrimitiveError::new(
                "file_metadata_error",
                format!("failed to inspect `{}`: {error}", child_path.display()),
            )
        })?;
        let kind = node_kind(&metadata);
        let relative = child_path.strip_prefix(root).map_err(|error| {
            PrimitiveError::new(
                "path_resolution_failed",
                format!("failed to relativize `{}`: {error}", child_path.display()),
            )
        })?;
        entries.push(json!({
            "path": relative.to_string_lossy(),
            "kind": kind,
            "size": metadata.len()
        }));
        if recursive && metadata.is_dir() {
            walk(
                root,
                &child_path,
                recursive,
                include_hidden,
                max_entries,
                entries,
                truncated,
            )?;
            if *truncated {
                return Ok(());
            }
        }
    }
    Ok(())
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
    fn lists_visible_entries_in_deterministic_order() {
        let directory = TempDirectory::new("list");
        fs::write(directory.path().join("b.txt"), "b").expect("b");
        fs::write(directory.path().join("a.txt"), "a").expect("a");
        fs::write(directory.path().join(".hidden"), "hidden").expect("hidden");
        fs::create_dir(directory.path().join("sub")).expect("subdirectory");
        fs::write(directory.path().join("sub/nested.txt"), "nested").expect("nested");

        let output = execute(
            &context(&directory),
            &PrimitiveInvocation::FsList {
                path: None,
                recursive: false,
                include_hidden: false,
                max_entries: None,
            },
        )
        .expect("list succeeds");
        let entries = output.data["entries"].as_array().expect("entries");
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry["path"].as_str().expect("path"))
                .collect::<Vec<_>>(),
            ["a.txt", "b.txt", "sub"]
        );
        assert_eq!(output.data["truncated"], false);
    }

    #[test]
    fn lists_recursively_and_bounds_results() {
        let directory = TempDirectory::new("list-recursive");
        fs::create_dir(directory.path().join("sub")).expect("subdirectory");
        fs::write(directory.path().join(".hidden"), "hidden").expect("hidden");
        fs::write(directory.path().join("sub/nested.txt"), "nested").expect("nested");

        let output = execute(
            &context(&directory),
            &PrimitiveInvocation::FsList {
                path: Some(PathBuf::from(".")),
                recursive: true,
                include_hidden: true,
                max_entries: Some(2),
            },
        )
        .expect("recursive list succeeds");
        assert_eq!(output.data["entries"].as_array().expect("entries").len(), 2);
        assert_eq!(output.data["truncated"], true);
    }

    #[test]
    fn rejects_files_and_invalid_limits() {
        let directory = TempDirectory::new("list-invalid");
        fs::write(directory.path().join("file.txt"), "file").expect("file");
        let file_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsList {
                path: Some(PathBuf::from("file.txt")),
                recursive: false,
                include_hidden: false,
                max_entries: None,
            },
        )
        .expect_err("file rejection");
        assert_eq!(file_error.code, "not_a_directory");

        let limit_error = execute(
            &context(&directory),
            &PrimitiveInvocation::FsList {
                path: None,
                recursive: false,
                include_hidden: false,
                max_entries: Some(0),
            },
        )
        .expect_err("limit rejection");
        assert_eq!(limit_error.code, "invalid_limit");
    }
}
