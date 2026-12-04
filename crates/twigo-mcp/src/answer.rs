//! What a tool call answers an agent: a result as data and as the same text,
//! cut to the size cap, or a failure as a code and a message that says
//! nothing of the cluster.

use rmcp::model::{CallToolResult, ContentBlock, JsonObject};
use serde_json::{Value, json};
use twigo_ipc::{BlockReason, ErrorCode, IpcError};

use crate::tools::{Entry, Shape};

pub(crate) const CAP: usize = 40_000;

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

/// A tool's result for the agent, cut to the cap where it is over.
pub(crate) fn answered(entry: &Entry, arguments: &JsonObject, value: Value) -> CallToolResult {
    if size(&value) <= CAP {
        return CallToolResult::structured(value);
    }
    match &entry.shape {
        Shape::List { items, narrow_with } => {
            let narrowing = narrow_with(arguments, &value);
            cut(value, items, narrowing, Keep::First)
        }
        Shape::Newest { items, narrow_with } => cut(value, items, narrow_with, Keep::Last),
        Shape::One { narrow_with } => too_large(narrow_with),
    }
}

/// Which items of a list stay when the cap cuts it.
#[derive(Clone, Copy)]
enum Keep {
    /// The first ones, `truncated` saying how many and how to narrow.
    First,
    /// The last ones, `cap` added to the bounds `truncated` lists.
    Last,
}

/// The result with the most items of the list under `items` that fit, and
/// `truncated` saying so.
fn cut(mut value: Value, items: &str, narrowing: &[&str], keep: Keep) -> CallToolResult {
    let Some(Value::Array(all)) = value.get_mut(items).map(Value::take) else {
        return too_large(narrowing);
    };
    let kept_of = |kept: usize| {
        let mut cut = value.clone();
        match keep {
            Keep::First => {
                cut[items] = Value::Array(all[..kept].to_vec());
                cut["truncated"] = json!({ "returned": kept, "narrowWith": narrowing, "cap": CAP });
            }
            Keep::Last => {
                cut[items] = Value::Array(all[all.len() - kept..].to_vec());
                if let Some(Value::Array(bounds)) = cut.get_mut("truncated") {
                    bounds.push(json!("cap"));
                }
            }
        }
        cut
    };
    let counts: Vec<usize> = (0..all.len()).collect();
    let fitting = counts.partition_point(|&kept| size(&kept_of(kept)) <= CAP);
    match fitting.checked_sub(1) {
        Some(kept) => CallToolResult::structured(kept_of(kept)),
        None => too_large(narrowing),
    }
}

fn too_large(narrowing: &[&str]) -> CallToolResult {
    let message = if narrowing.is_empty() {
        format!(
            "the result is over {CAP} characters, and no argument of this tool makes it smaller"
        )
    } else {
        let names: Vec<_> = narrowing.iter().map(|name| format!("`{name}`")).collect();
        format!(
            "the result is over {CAP} characters; narrow the read with {}",
            names.join(", ")
        )
    };
    failed(ErrorCode::McpTooLarge, &message)
}

fn size(value: &Value) -> usize {
    value.to_string().chars().count()
}
