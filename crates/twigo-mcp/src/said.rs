//! What the shim keeps of the agent's side of the conversation, so that an
//! app that comes up after another has gone, or the shim's own answers, can
//! take it over: the handshake, and the requests nobody has answered yet.

use serde::Deserialize;
use serde_json::Value;

/// The part of a JSON-RPC line the shim reads.
#[derive(Default, Deserialize)]
pub(crate) struct Head {
    pub(crate) method: Option<String>,
    pub(crate) id: Option<Value>,
}

impl Head {
    pub(crate) fn of(line: &[u8]) -> Self {
        serde_json::from_slice(line).unwrap_or_default()
    }
}

/// A `notifications/cancelled`, from which the shim reads the request that the
/// agent gives up.
#[derive(Deserialize)]
struct Cancelled {
    params: CancelledParams,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelledParams {
    request_id: Option<Value>,
}

pub(crate) struct Request {
    id: Value,
    pub(crate) line: Vec<u8>,
}

/// The agent's `initialize`, which the eras with a handshake send.
pub(crate) struct Initialize {
    request: Request,
    /// Whether the agent has its answer: a server that hears it again must
    /// not answer the agent a second time.
    pub(crate) answered: bool,
}

#[derive(Default)]
pub(crate) struct Said {
    pub(crate) initialize: Option<Initialize>,
    pub(crate) initialized: Option<Vec<u8>>,
    unanswered: Vec<Request>,
}

impl Initialize {
    pub(crate) fn line(&self) -> &[u8] {
        &self.request.line
    }
}

impl Said {
    /// Keeps the handshake of the agent's line, which a later server hears
    /// again; whether it was one. `answered` says that the agent has its
    /// answer to an `initialize`, as the shim's own server gives it.
    pub(crate) fn heard(&mut self, head: &Head, line: &[u8], answered: bool) -> bool {
        match (head.method.as_deref(), &head.id) {
            (Some("initialize"), Some(id)) => {
                self.initialize = Some(Initialize {
                    request: Request {
                        id: id.clone(),
                        line: line.to_vec(),
                    },
                    answered,
                });
                true
            }
            (Some("notifications/initialized"), None) => {
                self.initialized = Some(line.to_vec());
                true
            }
            _ => false,
        }
    }

    /// Keeps a line the agent sent to the app: the handshake, or a request
    /// that stays unanswered until the app's answer passes or the agent
    /// cancels it.
    pub(crate) fn sent(&mut self, line: &[u8]) {
        let head = Head::of(line);
        if self.heard(&head, line, false) {
            return;
        }
        match (head.method.as_deref(), head.id) {
            (Some("notifications/cancelled"), None) => self.cancelled(line),
            (Some(_), Some(id)) => self.unanswered.push(Request {
                id,
                line: line.to_vec(),
            }),
            _ => {}
        }
    }

    /// Forgets the request that a `notifications/cancelled` names, which the
    /// agent no longer waits for.
    fn cancelled(&mut self, line: &[u8]) {
        if let Ok(Cancelled {
            params: CancelledParams {
                request_id: Some(id),
            },
        }) = serde_json::from_slice(line)
        {
            self.unanswered.retain(|request| request.id != id);
        }
    }

    /// Settles the request a line of the app's answers.
    pub(crate) fn answered(&mut self, line: &[u8]) {
        let head = Head::of(line);
        let (None, Some(id)) = (head.method.as_deref(), head.id) else {
            return;
        };
        match &mut self.initialize {
            Some(initialize) if initialize.request.id == id => initialize.answered = true,
            _ => self.unanswered.retain(|request| request.id != id),
        }
    }

    /// The requests the app has not answered, which leave with the caller.
    pub(crate) fn take_unanswered(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.unanswered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INITIALIZE: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}\n";
    const INITIALIZED: &[u8] = b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n";
    const CALL: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":\"a\",\"method\":\"tools/call\"}\n";
    const PING: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\n";

    fn answer(id: &str) -> Vec<u8> {
        format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{}}}}\n").into_bytes()
    }

    fn unanswered(said: &mut Said) -> Vec<Vec<u8>> {
        said.take_unanswered()
            .into_iter()
            .map(|request| request.line)
            .collect()
    }

    #[test]
    fn a_request_stays_unanswered_until_its_answer_passes_and_ids_of_other_types_are_other_ids() {
        let mut said = Said::default();
        said.sent(CALL);
        said.sent(PING);
        said.answered(&answer("7"));
        said.answered(&answer("\"b\""));
        said.answered(&answer("\"7\""));
        assert_eq!(unanswered(&mut said), [CALL]);
    }

    fn cancel(id: &str) -> Vec<u8> {
        format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{{\"requestId\":{id},\"reason\":\"x\"}}}}\n"
        )
        .into_bytes()
    }

    #[test]
    fn a_request_the_agent_cancels_is_no_longer_unanswered_and_ids_of_other_types_are_other_ids() {
        let mut said = Said::default();
        said.sent(CALL);
        said.sent(PING);
        said.sent(&cancel("7"));
        said.sent(&cancel("\"7\""));
        said.sent(&cancel("\"b\""));
        said.sent(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{}}\n");
        assert_eq!(unanswered(&mut said), [CALL]);

        said.sent(CALL);
        said.sent(&cancel("\"a\""));
        assert!(said.take_unanswered().is_empty());
    }

    #[test]
    fn the_handshake_is_kept_apart_and_its_answer_is_noted() {
        let mut said = Said::default();
        said.sent(INITIALIZE);
        said.sent(INITIALIZED);
        said.sent(b"not json\n");
        said.sent(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\"}\n");
        assert!(said.take_unanswered().is_empty());
        let initialize = said.initialize.as_ref().unwrap();
        assert_eq!(initialize.line(), INITIALIZE);
        assert!(!initialize.answered);
        assert_eq!(said.initialized.as_deref(), Some(INITIALIZED));

        said.answered(&answer("1"));
        assert!(said.initialize.as_ref().unwrap().answered);
    }

    #[test]
    fn a_method_written_with_escapes_is_the_method_it_spells() {
        const ESCAPED: &[u8] = b"{\"jsonrpc\":\"2.0\",\"id\":\"a\",\"method\":\"tools\\/call\"}\n";
        let mut said = Said::default();
        said.sent(ESCAPED);
        assert_eq!(unanswered(&mut said), [ESCAPED]);
    }

    #[test]
    fn a_request_of_the_servers_is_no_answer_to_the_agents() {
        let mut said = Said::default();
        said.sent(PING);
        said.answered(PING);
        assert_eq!(unanswered(&mut said), [PING]);
    }
}
