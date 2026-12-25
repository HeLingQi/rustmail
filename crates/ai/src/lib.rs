pub mod assistant;
pub mod http;
pub mod mcp;

use rustmail_core::error::CoreError;
use rustmail_core::model::ComposeDraft;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AiError {
    #[error("approval required before sending: {0}")]
    ApprovalRequired(String),
    #[error("MCP HTTP server must bind to a loopback address (127.0.0.1/::1), got: {0}")]
    NonLoopbackBindForbidden(String),
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),
    #[error("database error: {0}")]
    Db(#[from] CoreError),
    #[error("http error: {0}")]
    Http(String),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Every outbound email requested by an external AI agent must be persisted
/// into `pending_ai_approvals` and approved by a human before SMTP dispatch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiSendApprovalRequest {
    pub id: String,
    pub client_name: String,
    pub draft: ComposeDraft,
    pub created_at: i64,
}
