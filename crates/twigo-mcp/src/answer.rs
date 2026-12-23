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
        ErrorCode::ContextNotListed => {
            "that context is not in the person's kubeconfig; call `contexts` for the ones that are"
                .to_owned()
        }
        ErrorCode::McpNotConnected
        | ErrorCode::McpInvalidArgument
        | ErrorCode::McpTooLarge
        | ErrorCode::McpRateLimited
        | ErrorCode::InternalPanic
        | ErrorCode::KindUnknown
        | ErrorCode::KindAmbiguous
        | ErrorCode::CredentialsUntrusted
        | ErrorCode::CredentialsSignInNeeded
        | ErrorCode::CredentialsReplaced
        | ErrorCode::GrantsUnreadable
        | ErrorCode::FilterInvalidRegex
        | ErrorCode::DraftGone
        | ErrorCode::DraftSecret
        | ErrorCode::DraftMasked
        | ErrorCode::DraftTestFailed
        | ErrorCode::DraftInvalidPatch
        | ErrorCode::DraftForbidden
        | ErrorCode::DraftExists
        | ErrorCode::ActionObjectChanged
        | ErrorCode::ApplyNoObject
        | ErrorCode::ApplyNoNamespace
        | ErrorCode::ApplyKindNotServed
        | ErrorCode::ApplyInvalidName
        | ErrorCode::ApplyWrongTarget
        | ErrorCode::ApplyInvalidEdit
        | ErrorCode::ApplyMaskedValue
        | ErrorCode::ApplyIntegerTooLarge
        | ErrorCode::ApplyOtherVersion
        | ErrorCode::OpenapiNoKind => error.message.clone(),
        _ => "Twigo could not read the cluster; the person sees why in Twigo".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_reads_twigo_s_own_words_and_of_what_the_cluster_wrote_the_code_alone() {
        for (code, wire, own) in [
            (ErrorCode::GrantsUnreadable, "grants.unreadable", true),
            (ErrorCode::FilterInvalidRegex, "filter.invalid-regex", true),
            (ErrorCode::CredentialsReplaced, "credentials.replaced", true),
            (ErrorCode::ServerInvalid, "server.invalid", false),
        ] {
            let words = "the filter /\\b/ holds a Unicode \\b";
            let answer = refused(&IpcError::new(code, words));
            let ContentBlock::Text(text) = &answer.content[0] else {
                panic!("a text");
            };
            let said: serde_json::Value = serde_json::from_str(&text.text).unwrap();
            assert_eq!(said["code"], wire);
            assert_eq!(said["message"] == words, own, "{said}");
        }
    }
}
