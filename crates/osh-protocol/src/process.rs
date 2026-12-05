use serde::{Deserialize, Serialize};

use crate::{BoxFuture, ProcessHandle, RequestId, SessionId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessState {
    Running,
    Stopped,
    Exiting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub handle: ProcessHandle,
    pub session_id: SessionId,
    pub request_id: RequestId,
    pub pid: u32,
    pub process_group: u32,
    pub executable: String,
    pub started_at_ms: u64,
    pub state: ProcessState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ProcessOperation {
    ProcessList,
    ProcessInspect {
        handle: ProcessHandle,
    },
    ProcessKill {
        handle: ProcessHandle,
        #[serde(default)]
        force: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessKillResult {
    pub handle: ProcessHandle,
    pub signal: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessSignal {
    Continue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessWaitOutcome {
    Exited { exit_code: u8 },
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessControlError {
    pub code: String,
    pub message: String,
    pub hint: Option<String>,
}

impl ProcessControlError {
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            hint: Some("refresh `process.list` and retry with a current handle".to_owned()),
        }
    }
}

pub trait ProcessController: Send + Sync {
    fn list(&self, session_id: &SessionId) -> Vec<ProcessInfo>;
    fn inspect(&self, session_id: &SessionId, handle: &ProcessHandle) -> Option<ProcessInfo>;
    fn kill<'a>(
        &'a self,
        session_id: &'a SessionId,
        handle: &'a ProcessHandle,
        force: bool,
    ) -> BoxFuture<'a, Result<ProcessKillResult, ProcessControlError>>;

    fn send_signal<'a>(
        &'a self,
        session_id: &'a SessionId,
        request_id: &'a RequestId,
        signal: ProcessSignal,
    ) -> BoxFuture<'a, Result<usize, ProcessControlError>>;

    fn wait_request<'a>(
        &'a self,
        session_id: &'a SessionId,
        request_id: &'a RequestId,
    ) -> BoxFuture<'a, Result<ProcessWaitOutcome, ProcessControlError>>;
}
