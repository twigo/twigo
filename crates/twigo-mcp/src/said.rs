//! What the shim keeps of the agent's side of the conversation, so that an
//! app that comes up after another has gone, or the shim's own answers, can
//! take it over: the handshake, and the requests nobody has answered yet.

use serde::Deserialize;
use serde_json::Value;

/// The part of a JSON-RPC line the shim reads.
#[derive(Default, Deserialize)]
pub(crate) struct Head<'a> {
    #[serde(borrow)]
    pub(crate) method: Option<&'a str>,
    pub(crate) id: Option<Value>,
}

impl Head<'_> {
    pub(crate) fn of(line: &[u8]) -> Head<'_> {
        serde_json::from_slice(line).unwrap_or_default()
    }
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
    /// again; whether it was one.
    pub(crate) fn heard(&mut self, head: &Head<'_>, line: &[u8]) -> bool {
        match (head.method, &head.id) {
            (Some("initialize"), Some(id)) => {
                self.initialize = Some(Initialize {
                    request: Request {
                        id: id.clone(),
                        line: line.to_vec(),
                    },
                    answered: false,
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
    /// that stays unanswered until the app's answer passes.
    pub(crate) fn sent(&mut self, line: &[u8]) {
        let head = Head::of(line);
        if self.heard(&head, line) {
            return;
        }
        if let (Some(_), Some(id)) = (head.method, head.id) {
            self.unanswered.push(Request {
                id,
                line: line.to_vec(),
            });
        }
    }

    /// Settles the request a line of the app's answers.
    pub(crate) fn answered(&mut self, line: &[u8]) {
        let head = Head::of(line);
        let (None, Some(id)) = (head.method, head.id) else {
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

    /// Whether the app has answered everything it was sent.
    pub(crate) fn is_settled(&self) -> bool {
        self.unanswered.is_empty()
            && self
                .initialize
                .as_ref()
                .is_none_or(|initialize| initialize.answered)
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
        assert!(!said.is_settled());
        assert_eq!(unanswered(&mut said), [CALL]);
        assert!(said.is_settled());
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
        assert!(!said.is_settled());

        said.answered(&answer("1"));
        assert!(said.initialize.as_ref().unwrap().answered);
        assert!(said.is_settled());
    }

    #[test]
    fn a_request_of_the_servers_is_no_answer_to_the_agents() {
        let mut said = Said::default();
        said.sent(PING);
        said.answered(PING);
        assert!(!said.is_settled());
    }
}
