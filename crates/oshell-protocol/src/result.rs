use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{RequestId, SessionId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionResult {
    pub protocol_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<RequestId>,
    pub ok: bool,
    pub exit_code: u8,
    pub cwd: PathBuf,
    pub duration_ms: u64,
    pub stdout: OutputCapture,
    pub stderr: OutputCapture,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<ExecutionFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputCapture {
    pub text: String,
    pub bytes: u64,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<OutputArtifact>,
}

impl OutputCapture {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            text: String::new(),
            bytes: 0,
            truncated: false,
            artifact: None,
        }
    }

    #[must_use]
    pub fn message(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            bytes: text.len() as u64,
            text,
            truncated: false,
            artifact: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputArtifact {
    pub id: String,
    pub bytes: u64,
    pub sha256: String,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionFailure {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl ExecutionFailure {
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
        "cancelled" => "retry only if the command is still required",
        "empty_for" | "empty_program" => "provide a command or a non-empty loop input",
        "expansion_error" => "quote literal operators and verify referenced variables",
        "invalid_cd" => "verify the target directory and current workspace",
        "invalid_export" => "use `NAME=VALUE` with a non-empty variable name",
        "loop_limit_exceeded" => "reduce iterations or raise `--max-loop-iterations`",
        "parse_error" => "run `oshell --help` and correct the command syntax",
        "policy_denied" | "policy_error" | "path_outside_workspace" => {
            "run `oshell doctor` and verify managed capabilities and workspace paths"
        }
        "primitive_runner_unavailable" => "report the missing primitive runner configuration",
        "process_io_error" => "check terminal, pipe, and process cleanup support",
        "redirection_error" => "verify redirection paths and managed write capabilities",
        "spawn_error" => "verify the executable name, PATH, and execute capability",
        "timeout" => "reduce the workload, exit interactive input, or raise `--timeout-ms`",
        "transaction_error" => "verify the active transaction and filesystem permissions",
        "unsupported_command_context" => "run the command in a supported standalone context",
        _ => "run `oshell doctor`; report the error if it persists",
    })
}
