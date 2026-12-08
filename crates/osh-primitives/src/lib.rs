mod copy;
mod delete;
mod fs;
mod list;
mod mkdir;
mod r#move;
mod output;
mod patch;
mod search;
mod stat;
mod write;

use osh_protocol::{
    BoxFuture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
    PrimitiveRunner,
};

#[derive(Debug, Default)]
pub struct NativePrimitiveRunner;

impl PrimitiveRunner for NativePrimitiveRunner {
    fn execute<'a>(
        &'a self,
        context: &'a PrimitiveContext,
        invocation: &'a PrimitiveInvocation,
    ) -> BoxFuture<'a, Result<PrimitiveOutput, PrimitiveError>> {
        let context = context.clone();
        let invocation = invocation.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || match invocation {
                PrimitiveInvocation::FsRead { .. } => fs::execute(&context, &invocation),
                PrimitiveInvocation::CodeSearch { .. } => search::execute(&context, &invocation),
                PrimitiveInvocation::FsPatch { .. } => patch::execute(&context, &invocation),
                PrimitiveInvocation::FsWrite { .. } => write::execute(&context, &invocation),
                PrimitiveInvocation::FsDelete { .. } => delete::execute(&context, &invocation),
                PrimitiveInvocation::FsMkdir { .. } => mkdir::execute(&context, &invocation),
                PrimitiveInvocation::FsMove { .. } => r#move::execute(&context, &invocation),
                PrimitiveInvocation::FsCopy { .. } => copy::execute(&context, &invocation),
                PrimitiveInvocation::FsStat { .. } => stat::execute(&context, &invocation),
                PrimitiveInvocation::FsList { .. } => list::execute(&context, &invocation),
                PrimitiveInvocation::OutputRead { .. } | PrimitiveInvocation::OutputTail { .. } => {
                    output::execute(&context, &invocation)
                }
            })
            .await
            .map_err(|error| {
                PrimitiveError::new("primitive_task_failed", error.to_string())
                    .with_hint("retry the operation; report the failure if it persists")
            })?
        })
    }
}

pub(crate) fn resolve_read_path(
    context: &osh_protocol::PrimitiveContext,
    path: &std::path::Path,
) -> Result<std::path::PathBuf, PrimitiveError> {
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        context.cwd.join(path)
    };
    let resolved = candidate.canonicalize().map_err(|error| {
        PrimitiveError::new(
            "path_not_found",
            format!("failed to resolve `{}`: {error}", candidate.display()),
        )
    })?;
    ensure_inside_workspace(context, &resolved)?;
    Ok(resolved)
}

pub(crate) fn resolve_write_path(
    context: &osh_protocol::PrimitiveContext,
    path: &std::path::Path,
) -> Result<std::path::PathBuf, PrimitiveError> {
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        context.cwd.join(path)
    };
    let resolved = if candidate.exists() {
        candidate.canonicalize().map_err(|error| {
            PrimitiveError::new(
                "path_resolution_failed",
                format!("failed to resolve `{}`: {error}", candidate.display()),
            )
        })?
    } else {
        let parent = candidate.parent().ok_or_else(|| {
            PrimitiveError::new(
                "path_outside_workspace",
                format!("`{}` has no valid parent", candidate.display()),
            )
        })?;
        let parent = parent.canonicalize().map_err(|error| {
            PrimitiveError::new(
                "path_not_found",
                format!(
                    "failed to resolve parent of `{}`: {error}",
                    candidate.display()
                ),
            )
        })?;
        parent.join(candidate.file_name().ok_or_else(|| {
            PrimitiveError::new(
                "invalid_path",
                format!("`{}` has no file name", candidate.display()),
            )
        })?)
    };
    ensure_inside_workspace(context, &resolved)?;
    Ok(resolved)
}

fn ensure_inside_workspace(
    context: &osh_protocol::PrimitiveContext,
    path: &std::path::Path,
) -> Result<(), PrimitiveError> {
    if context
        .workspace_root
        .as_deref()
        .is_some_and(|root| !path.starts_with(root))
    {
        return Err(PrimitiveError::new(
            "path_outside_workspace",
            format!("`{}` is outside the managed workspace", path.display()),
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::{
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    pub struct TempDirectory(PathBuf);

    impl TempDirectory {
        pub fn new(prefix: &str) -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "osh-primitive-{prefix}-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temporary directory");
            Self(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
