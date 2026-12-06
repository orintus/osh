use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Cancellation, PrimitiveInvocation, RequestId, StructuredOperation};

pub const PROTOCOL_VERSION: u32 = 2;
pub const DEFAULT_TIMEOUT_MS: u64 = 60_000;
pub const DEFAULT_OUTPUT_LIMIT_BYTES: usize = 64 * 1024;

/// 原始请求输入。
///
/// 使用 flatten 后，JSON 保持紧凑形式：
/// - POSIX: `{"mode":"posix","source":"pwd"}`
/// - 结构化: `{"mode":"structured","operation":{"op":"pwd"}}`
/// - 混合管道: `{"mode":"pipeline","stages":[...]}`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum RequestInput {
    Posix { source: String },
    Structured { operation: StructuredOperation },
    Pipeline { stages: Vec<PipelineStageSpec> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PipelineStageSpec {
    /// 只读 Primitive 当前可作为混合管道的首阶段。
    Primitive { operation: PrimitiveInvocation },
    /// 外部程序使用 executable + argv，不经过系统 Shell。
    External {
        executable: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        arguments: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandIoMode {
    Pipe,
    Pty,
    Terminal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionRequest {
    #[serde(default = "protocol_version")]
    pub protocol_version: u32,
    #[serde(default = "default_request_id")]
    pub request_id: RequestId,
    #[serde(flatten)]
    pub input: RequestInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub environment: BTreeMap<String, String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_output_limit_bytes")]
    pub output_limit_bytes: usize,
    #[serde(default = "default_io_mode")]
    pub io_mode: CommandIoMode,
    #[serde(skip, default = "default_terminal_foreground")]
    pub terminal_foreground: bool,
    #[serde(skip, default = "default_kill_on_drop")]
    pub kill_on_drop: bool,
    #[serde(skip)]
    pub cancellation: Cancellation,
}

impl ExecutionRequest {
    #[must_use]
    pub fn posix(source: impl Into<String>) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            request_id: RequestId::next(),
            input: RequestInput::Posix {
                source: source.into(),
            },
            cwd: None,
            environment: BTreeMap::new(),
            timeout_ms: DEFAULT_TIMEOUT_MS,
            output_limit_bytes: DEFAULT_OUTPUT_LIMIT_BYTES,
            io_mode: CommandIoMode::Pipe,
            terminal_foreground: true,
            kill_on_drop: true,
            cancellation: Cancellation::new(),
        }
    }

    #[must_use]
    pub fn structured(operation: StructuredOperation) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            request_id: RequestId::next(),
            input: RequestInput::Structured { operation },
            cwd: None,
            environment: BTreeMap::new(),
            timeout_ms: DEFAULT_TIMEOUT_MS,
            output_limit_bytes: DEFAULT_OUTPUT_LIMIT_BYTES,
            io_mode: CommandIoMode::Pipe,
            terminal_foreground: true,
            kill_on_drop: true,
            cancellation: Cancellation::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputLimits {
    pub max_bytes: usize,
    pub head_bytes: usize,
    pub tail_bytes: usize,
}

impl OutputLimits {
    #[must_use]
    pub fn from_max_bytes(max_bytes: usize) -> Self {
        let max_bytes = max_bytes.max(1);
        let head_bytes = (max_bytes / 3).max(1);
        let tail_bytes = max_bytes.saturating_sub(head_bytes);
        Self {
            max_bytes,
            head_bytes,
            tail_bytes,
        }
    }
}

const fn protocol_version() -> u32 {
    PROTOCOL_VERSION
}

const fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

const fn default_output_limit_bytes() -> usize {
    DEFAULT_OUTPUT_LIMIT_BYTES
}

const fn default_io_mode() -> CommandIoMode {
    CommandIoMode::Pipe
}

const fn default_terminal_foreground() -> bool {
    true
}

const fn default_kill_on_drop() -> bool {
    true
}

fn default_request_id() -> RequestId {
    RequestId::next()
}

#[cfg(test)]
mod tests {
    use super::{ExecutionRequest, PipelineStageSpec, PrimitiveInvocation, RequestInput};

    #[test]
    fn parses_posix_and_structured_request_forms() {
        let posix: ExecutionRequest =
            serde_json::from_str(r#"{"mode":"posix","source":"pwd","timeout_ms":1000}"#)
                .expect("posix request");
        assert!(matches!(
            posix.input,
            RequestInput::Posix { source } if source == "pwd"
        ));

        let structured: ExecutionRequest =
            serde_json::from_str(r#"{"mode":"structured","operation":{"op":"cd","path":"src"}}"#)
                .expect("structured request");
        assert!(matches!(
            structured.input,
            RequestInput::Structured {
                operation: crate::StructuredOperation::Session(
                    crate::SessionOperation::Cd { path: Some(path) }
                )
            } if path == std::path::Path::new("src")
        ));
    }

    #[test]
    fn parses_a_typed_mixed_pipeline() {
        let request: ExecutionRequest = serde_json::from_str(
            r#"{"mode":"pipeline","stages":[
                {"type":"primitive","operation":{"op":"fs_read","path":"README.md"}},
                {"type":"external","executable":"head","arguments":["-n","2"]}
            ]}"#,
        )
        .expect("pipeline request");

        let RequestInput::Pipeline { stages } = request.input else {
            panic!("expected pipeline input");
        };
        assert_eq!(stages.len(), 2);
        assert!(matches!(
            stages[0],
            PipelineStageSpec::Primitive {
                operation: PrimitiveInvocation::FsRead { .. }
            }
        ));
        assert!(matches!(
            &stages[1],
            PipelineStageSpec::External {
                executable,
                arguments,
            } if executable == "head" && arguments == &["-n", "2"]
        ));
    }
}
