use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ExecutionFailure, ExecutionRequest, PROTOCOL_VERSION, RequestId, SessionId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServeRequest {
    Request {
        #[serde(default = "protocol_version")]
        protocol_version: u32,
        id: RequestId,
        method: ServeMethod,
        #[serde(default)]
        params: Value,
    },
    Cancel {
        #[serde(default = "protocol_version")]
        protocol_version: u32,
        id: RequestId,
        session_id: SessionId,
        request_id: RequestId,
    },
}

impl ServeRequest {
    #[must_use]
    pub const fn protocol_version(&self) -> u32 {
        match self {
            Self::Request {
                protocol_version, ..
            }
            | Self::Cancel {
                protocol_version, ..
            } => *protocol_version,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServeMethod {
    #[serde(rename = "session.create")]
    SessionCreate,
    #[serde(rename = "session.list")]
    SessionList,
    #[serde(rename = "session.close")]
    SessionClose,
    #[serde(rename = "execute")]
    Execute,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCreateParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecuteParams {
    pub session_id: SessionId,
    pub request: ExecutionRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelParams {
    pub session_id: SessionId,
    pub request_id: RequestId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCloseParams {
    pub session_id: SessionId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelDisposition {
    Accepted,
    AlreadyFinished,
    UnknownRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelResult {
    pub state: CancelDisposition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServeResponse {
    Response {
        #[serde(default = "protocol_version")]
        protocol_version: u32,
        id: RequestId,
        result: Value,
    },
    Error {
        #[serde(default = "protocol_version")]
        protocol_version: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<RequestId>,
        error: ExecutionFailure,
    },
    Event {
        #[serde(default = "protocol_version")]
        protocol_version: u32,
        seq: u64,
        event: EventKind,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<SessionId>,
        #[serde(skip_serializing_if = "Option::is_none")]
        request_id: Option<RequestId>,
        #[serde(default, skip_serializing_if = "Value::is_null")]
        data: Value,
    },
}

impl ServeResponse {
    #[must_use]
    pub fn result(id: impl Into<RequestId>, result: Value) -> Self {
        Self::Response {
            protocol_version: PROTOCOL_VERSION,
            id: id.into(),
            result,
        }
    }

    #[must_use]
    pub fn error(id: Option<RequestId>, error: ExecutionFailure) -> Self {
        Self::Error {
            protocol_version: PROTOCOL_VERSION,
            id,
            error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    #[serde(rename = "session.created")]
    SessionCreated,
    #[serde(rename = "execution.accepted")]
    ExecutionAccepted,
    #[serde(rename = "execution.started")]
    ExecutionStarted,
    #[serde(rename = "process.started")]
    ProcessStarted,
    #[serde(rename = "process.exited")]
    ProcessExited,
    #[serde(rename = "execution.finished")]
    ExecutionFinished,
    #[serde(rename = "execution.cancelled")]
    ExecutionCancelled,
    #[serde(rename = "session.closed")]
    SessionClosed,
}

const fn protocol_version() -> u32 {
    PROTOCOL_VERSION
}
