//! What a failed tool call answers an agent: a code and a message that says
//! nothing of the cluster.

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::json;
use twigo_ipc::{BlockReason, ErrorCode, IpcError};

pub(crate) fn failed(code: ErrorCode, message: &str) -> CallToolResult {
    let text = json!({ "code": code.wire(), "message": message }).to_string();
    CallToolResult::error(vec![ContentBlock::text(text)])
}

/// A call whose arguments fit no schema of the tool, which the agent can
/// correct by the reason.
pub(crate) fn invalid(reason: &str) -> CallToolResult {
    failed(ErrorCode::McpInvalidArgument, reason)
}

pub(crate) fn refused(error: &IpcError) -> CallToolResult {
    failed(error.code, &said(error))
}

/// What the agent reads of an error: the words Twigo wrote for it, and for
/// any other, which may hold what the API server or a webhook wrote, the code
/// alone.
fn said(error: &IpcError) -> String {
    match error.code {
        ErrorCode::PolicyBlocked => match &error.blocked {
            Some(blocked) if blocked.reason == BlockReason::NoGrant => {
                format!(
                    "no grant for {}; the person grants it in Twigo",
                    blocked.context
                )
            }
            _ => error.message.clone(),
        },
        ErrorCode::McpNotConnected
        | ErrorCode::McpInvalidArgument
        | ErrorCode::McpTooLarge
        | ErrorCode::McpRateLimited
        | ErrorCode::InternalPanic
        | ErrorCode::KindUnknown
        | ErrorCode::KindAmbiguous
        | ErrorCode::CredentialsUntrusted
        | ErrorCode::CredentialsSignInNeeded => error.message.clone(),
        _ => "Twigo could not read the cluster; the person sees why in Twigo".to_owned(),
    }
}
