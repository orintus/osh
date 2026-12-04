use std::{fs, path::Path};

use globset::Glob;
use ignore::WalkBuilder;
use oshell_protocol::{
    OutputCapture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
};
use regex::Regex;
use serde_json::json;

use crate::resolve_read_path;

const DEFAULT_CONTEXT_LINES: usize = 2;
const DEFAULT_MAX_RESULTS: usize = 100;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

pub fn execute(
    context: &PrimitiveContext,
    invocation: &PrimitiveInvocation,
) -> Result<PrimitiveOutput, PrimitiveError> {
    let PrimitiveInvocation::CodeSearch {
        pattern,
        path,
        glob,
        context_lines,
        max_results,
    } = invocation
    else {
        return Err(PrimitiveError::new(
            "invalid_primitive",
            "code.search received a different primitive",
        ));
    };
    if pattern.is_empty() {
        return Err(PrimitiveError::new(
            "invalid_pattern",
            "search pattern must not be empty",
        ));
    }
    let regex = Regex::new(pattern).map_err(|error| {
        PrimitiveError::new("invalid_pattern", format!("invalid regex pattern: {error}"))
    })?;
    let context_lines = context_lines.unwrap_or(DEFAULT_CONTEXT_LINES);
    if context_lines > 100 {
        return Err(PrimitiveError::new(
            "invalid_limit",
            "context_lines must not exceed 100",
        ));
    }
    let max_results = max_results.unwrap_or(DEFAULT_MAX_RESULTS);
    if max_results == 0 || max_results > 1000 {
        return Err(PrimitiveError::new(
            "invalid_limit",
            "max_results must be between 1 and 1000",
        ));
    }

    let root = resolve_read_path(context, path.as_deref().unwrap_or_else(|| Path::new(".")))?;
    let metadata = fs::metadata(&root).map_err(|error| {
        PrimitiveError::new(
            if error.kind() == std::io::ErrorKind::NotFound {
                "search_path_not_found"
            } else {
                "search_path_error"
            },
            format!(
                "failed to inspect search path `{}`: {error}",
                root.display()
            ),
        )
    })?;
    let direct_glob = glob
        .as_deref()
        .map(Glob::new)
        .transpose()
        .map_err(|error| {
            PrimitiveError::new("invalid_glob", format!("invalid glob pattern: {error}"))
        })?
        .map(|glob| glob.compile_matcher());

    let mut files = Vec::new();
    let mut skipped_files = 0_u64;
    if metadata.is_file() {
        if direct_glob
            .as_ref()
            .is_none_or(|matcher| matcher.is_match(root.file_name().unwrap_or(root.as_os_str())))
        {
            files.push(root.clone());
        }
    } else if metadata.is_dir() {
        let mut builder = WalkBuilder::new(&root);
        builder
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .parents(true);
        if let Some(matcher) = direct_glob.clone() {
            builder.filter_entry(move |entry| {
                entry.file_type().is_none_or(|kind| {
                    !kind.is_file()
                        || matcher.is_match(entry.path())
                        || matcher.is_match(
                            entry
                                .path()
                                .file_name()
                                .unwrap_or_else(|| entry.path().as_os_str()),
                        )
                })
            });
        }
        for entry in builder.build() {
            match entry {
                Ok(entry) if entry.file_type().is_some_and(|kind| kind.is_file()) => {
                    files.push(entry.into_path());
                }
                Ok(_) => {}
                Err(_) => skipped_files = skipped_files.saturating_add(1),
            }
        }
    } else {
        return Err(PrimitiveError::new(
            "invalid_search_path",
            format!("`{}` is not a file or directory", root.display()),
        ));
    }
    files.sort();

    let mut matches = Vec::new();
    let mut searched_files = 0_u64;
    let mut truncated = false;
    'files: for file in files {
        let metadata = match fs::metadata(&file) {
            Ok(metadata) => metadata,
            Err(_) => {
                skipped_files = skipped_files.saturating_add(1);
                continue;
            }
        };
        if metadata.len() > MAX_FILE_BYTES {
            skipped_files = skipped_files.saturating_add(1);
            continue;
        }
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => {
                skipped_files = skipped_files.saturating_add(1);
                continue;
            }
        };
        if bytes[..bytes.len().min(8192)].contains(&0) {
            skipped_files = skipped_files.saturating_add(1);
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            skipped_files = skipped_files.saturating_add(1);
            continue;
        };
        searched_files = searched_files.saturating_add(1);
        let lines = text.lines().collect::<Vec<_>>();
        for (line_index, line) in lines.iter().enumerate() {
            for matched in regex.find_iter(line) {
                if matches.len() == max_results {
                    truncated = true;
                    break 'files;
                }
                let before_start = line_index.saturating_sub(context_lines);
                let after_end = (line_index + 1 + context_lines).min(lines.len());
                matches.push(json!({
                    "path": display_path(&root, &file),
                    "line": line_index + 1,
                    "column": line[..matched.start()].chars().count() + 1,
                    "match": matched.as_str(),
                    "text": line,
                    "before": &lines[before_start..line_index],
                    "after": &lines[line_index + 1..after_end]
                }));
            }
        }
    }

    let full_stdout_text = matches
        .iter()
        .filter_map(|entry| {
            Some(format!(
                "{}:{}:{}: {}\n",
                entry.get("path")?.as_str()?,
                entry.get("line")?.as_u64()?,
                entry.get("column")?.as_u64()?,
                entry.get("text")?.as_str()?
            ))
        })
        .collect::<String>();
    let pipe_bytes = full_stdout_text.as_bytes().to_vec();
    let (stdout_text, stdout_truncated) =
        truncate_utf8(&full_stdout_text, context.output_limit_bytes);

    Ok(PrimitiveOutput {
        data: json!({
            "matches": matches,
            "searched_files": searched_files,
            "skipped_files": skipped_files,
            "truncated": truncated || stdout_truncated
        }),
        stdout: OutputCapture {
            bytes: stdout_text.len() as u64,
            text: stdout_text,
            truncated: truncated || stdout_truncated,
            artifact: None,
        },
        bytes: pipe_bytes,
    })
}

fn display_path(cwd: &Path, path: &Path) -> String {
    path.strip_prefix(cwd)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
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
    use serde_json::json;

    use super::execute;
    use crate::test_support::TempDirectory;

    #[test]
    fn searches_gitignore_aware_files_with_context_and_glob() {
        let directory = TempDirectory::new("search");
        fs::create_dir(directory.path().join(".git")).expect("create git marker");
        fs::write(directory.path().join(".gitignore"), "ignored*\n").expect("write ignore");
        fs::write(
            directory.path().join("keep.rs"),
            "before\nneedle here\nafter\n",
        )
        .expect("write keep");
        fs::write(directory.path().join("ignored.rs"), "needle ignored\n").expect("write ignored");

        let output = execute(
            &PrimitiveContext {
                cwd: directory.path().to_path_buf(),
                workspace_root: None,
                artifact_dir: std::env::temp_dir(),
                output_limit_bytes: 4096,
            },
            &PrimitiveInvocation::CodeSearch {
                pattern: "needle".to_owned(),
                path: Some(PathBuf::from(".")),
                glob: Some("*.rs".to_owned()),
                context_lines: Some(1),
                max_results: Some(10),
            },
        )
        .expect("search succeeds");

        let matches = output.data["matches"].as_array().expect("matches");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["path"], "keep.rs");
        assert_eq!(matches[0]["line"], 2);
        assert_eq!(matches[0]["before"], json!(["before"]));
        assert_eq!(matches[0]["after"], json!(["after"]));
    }

    #[test]
    fn marks_results_truncated_when_the_match_limit_is_reached() {
        let directory = TempDirectory::new("search-limit");
        fs::write(directory.path().join("file.rs"), "needle\nneedle\n").expect("write file");
        let output = execute(
            &PrimitiveContext {
                cwd: directory.path().to_path_buf(),
                workspace_root: None,
                artifact_dir: std::env::temp_dir(),
                output_limit_bytes: 4096,
            },
            &PrimitiveInvocation::CodeSearch {
                pattern: "needle".to_owned(),
                path: Some(PathBuf::from("file.rs")),
                glob: None,
                context_lines: Some(0),
                max_results: Some(1),
            },
        )
        .expect("search succeeds");

        assert_eq!(output.data["matches"].as_array().expect("matches").len(), 1);
        assert_eq!(output.data["truncated"], true);
    }
}
