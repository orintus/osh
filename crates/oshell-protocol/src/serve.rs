use serde::{Deserialize, Serialize};

use crate::{ExecutionFailure, ExecutionRequest, ExecutionResult};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeRequest {
    pub id: String,
    pub request: ExecutionRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<ExecutionResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ExecutionFailure>,
}

impl ServeResponse {
    #[must_use]
    pub fn result(id: impl Into<String>, result: ExecutionResult) -> Self {
        Self {
            id: Some(id.into()),
            result: Some(result),
            error: None,
        }
    }

    #[must_use]
    pub fn error(id: Option<String>, error: ExecutionFailure) -> Self {
        Self {
            id,
            result: None,
            error: Some(error),
        }
    }
}
