use std::{collections::BTreeMap, future::Future, path::PathBuf, pin::Pin};

use thiserror::Error;

use crate::{
    Cancellation, CommandIoMode, ExecutionFailure, OutputCapture, Pipeline, RequestId, SessionId,
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSpec {
    pub pipeline: Pipeline,
    pub session_id: SessionId,
    pub request_id: RequestId,
    pub cwd: PathBuf,
    pub environment: BTreeMap<String, String>,
    pub inherit_environment: bool,
    pub stdin: Option<Vec<u8>>,
    pub workspace_root: Option<PathBuf>,
    pub io_mode: CommandIoMode,
    pub terminal_foreground: bool,
    pub kill_on_drop: bool,
    pub artifact_dir: Option<PathBuf>,
    pub cancellation: Cancellation,
    pub timeout_ms: u64,
    pub output_limit_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    pub exit_code: u8,
    pub stopped: bool,
    pub stdout: OutputCapture,
    pub stderr: OutputCapture,
    pub failure: Option<ExecutionFailure>,
    pub hint: Option<String>,
}

pub trait ProcessRunner: Send + Sync {
    fn run(&self, spec: ProcessSpec) -> BoxFuture<'_, Result<ProcessOutput, ProcessRunError>>;
}

#[derive(Debug, Error)]
pub enum ProcessRunError {
    #[error("failed to spawn process: {0}")]
    Spawn(String),
    #[error("process IO failed: {0}")]
    Io(String),
    #[error("redirection failed: {0}")]
    Redirection(String),
}
