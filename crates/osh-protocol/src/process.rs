use std::{fmt, str::FromStr};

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
    Hangup,
    Interrupt,
    Quit,
    Kill,
    Terminate,
    Stop,
    Continue,
}

impl ProcessSignal {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hangup => "SIGHUP",
            Self::Interrupt => "SIGINT",
            Self::Quit => "SIGQUIT",
            Self::Kill => "SIGKILL",
            Self::Terminate => "SIGTERM",
            Self::Stop => "SIGSTOP",
            Self::Continue => "SIGCONT",
        }
    }

    #[must_use]
    pub const fn interrupts_job(self) -> bool {
        matches!(
            self,
            Self::Hangup | Self::Interrupt | Self::Quit | Self::Kill | Self::Terminate
        )
    }

    #[must_use]
    pub const fn stops_job(self) -> bool {
        matches!(self, Self::Stop)
    }
}

impl fmt::Display for ProcessSignal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

impl FromStr for ProcessSignal {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value
            .strip_prefix('-')
            .unwrap_or(value)
            .to_ascii_uppercase();
        let value = value.strip_prefix("SIG").unwrap_or(&value);
        match value {
            "HUP" | "1" => Ok(Self::Hangup),
            "INT" | "2" => Ok(Self::Interrupt),
            "QUIT" | "3" => Ok(Self::Quit),
            "KILL" | "9" => Ok(Self::Kill),
            "TERM" | "15" => Ok(Self::Terminate),
            "STOP" | "19" => Ok(Self::Stop),
            "CONT" | "18" => Ok(Self::Continue),
            _ => Err(format!("unknown signal `{value}`")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ProcessSignal;

    #[test]
    fn parses_signal_names_and_numbers() {
        assert_eq!("sigterm".parse(), Ok(ProcessSignal::Terminate));
        assert_eq!("-9".parse(), Ok(ProcessSignal::Kill));
        assert_eq!("18".parse(), Ok(ProcessSignal::Continue));
        assert!("BOGUS".parse::<ProcessSignal>().is_err());
    }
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
