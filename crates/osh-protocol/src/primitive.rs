use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{BoxFuture, OutputCapture, PrimitiveInvocation};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrimitiveContext {
    pub cwd: PathBuf,
    pub workspace_root: Option<PathBuf>,
    pub artifact_dir: PathBuf,
    pub output_limit_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrimitiveOutput {
    /// 机器可读的结构化结果；Primitive 是最终阶段时写入 ExecutionResult.data。
    pub data: Value,
    /// 面向人类终端或最终响应的文本视图，可带行号、摘要和截断标记。
    pub stdout: OutputCapture,
    /// 进入下一个外部阶段的原始字节，不包含终端展示装饰。
    ///
    /// 例如 fs.read 这里是未加行号的正文，而不是 data 的 JSON 序列化。
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrimitiveError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl PrimitiveError {
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        let code = code.into();
        Self {
            hint: default_hint(&code).map(str::to_owned),
            code,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

fn default_hint(code: &str) -> Option<&'static str> {
    Some(match code {
        "artifact_not_found" => "rerun the command unless its output is still required",
        "invalid_artifact_id" => "use the opaque artifact id from the original result",
        "patch_ambiguous" | "patch_no_match" => {
            "read the latest file content and retry with unique exact context"
        }
        "path_not_found" | "path_resolution_failed" | "path_outside_workspace" => {
            "verify the path, cwd, and managed workspace boundary"
        }
        "primitive_task_failed" => "retry the operation; report the failure if it persists",
        _ => "retry the operation; report the failure if it persists",
    })
}

pub trait PrimitiveRunner: Send + Sync {
    fn execute<'a>(
        &'a self,
        context: &'a PrimitiveContext,
        invocation: &'a PrimitiveInvocation,
    ) -> BoxFuture<'a, Result<PrimitiveOutput, PrimitiveError>>;
}
