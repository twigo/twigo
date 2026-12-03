//! Who may open a page: a browser on this machine, at one of the page's
//! origins, that offers the run's token. Browsers send `Origin` on every
//! WebSocket handshake and apply no CORS to it, so without the check any site
//! the person visits could open a page with the UI's authority, a local shell
//! among it; the token keeps out other users of this machine and other pages
//! of the same origin, since only the URL the person's terminal shows
//! carries it, in a fragment that a browser sends to no server, and nothing
//! the page's server serves holds it.

use subtle::{Choice, ConstantTimeEq};
use tokio_tungstenite::tungstenite::handshake::server::{
    Callback, ErrorResponse, Request, Response,
};
use tokio_tungstenite::tungstenite::http::header::{HOST, ORIGIN, SEC_WEBSOCKET_PROTOCOL};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};

/// The protocol the host speaks, which the page offers beside its token and
/// the host answers with.
const PROTOCOL: &str = "twigo";
const TOKEN: &str = "token.";

/// The checks of a listener's handshakes. Without `Debug`, which would print
/// the token.
pub struct Gate {
    token: String,
    origins: Vec<String>,
    hosts: [String; 2],
}

impl Gate {
    /// The gate of a listener on 127.0.0.1:`port` for a page at one of
    /// `origins` that offers `token`.
    pub fn new(token: String, origins: Vec<String>, port: u16) -> Self {
        Self {
            token,
            origins,
            hosts: [format!("127.0.0.1:{port}"), format!("localhost:{port}")],
        }
    }

    fn check(&self, request: &Request) -> Result<(), &'static str> {
        let headers = request.headers();
        let host = headers.get(HOST).and_then(|host| host.to_str().ok());
        if !host.is_some_and(|host| {
            self.hosts
                .iter()
                .any(|ours| host.eq_ignore_ascii_case(ours))
        }) {
            return Err("its Host is not this listener");
        }
        let origin = headers.get(ORIGIN).and_then(|origin| origin.to_str().ok());
        if !origin.is_some_and(|origin| self.origins.iter().any(|ours| origin == ours)) {
            return Err("its Origin is not the page's");
        }
        let offered: Vec<&str> = headers
            .get_all(SEC_WEBSOCKET_PROTOCOL)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .map(str::trim)
            .collect();
        let token = offered
            .iter()
            .filter_map(|protocol| protocol.strip_prefix(TOKEN))
            .fold(Choice::from(0), |found, offered| {
                found | offered.as_bytes().ct_eq(self.token.as_bytes())
            });
        if !offered.contains(&PROTOCOL) || !bool::from(token) {
            return Err("it does not offer the protocol and the token");
        }
        Ok(())
    }
}

/// Answers a handshake with the protocol, or refuses it with 403 before the
/// upgrade.
impl Callback for &Gate {
    fn on_request(
        self,
        request: &Request,
        mut response: Response,
    ) -> Result<Response, ErrorResponse> {
        if let Err(refused) = self.check(request) {
            tracing::debug!(refused, "the development host refused a connection");
            let mut forbidden = ErrorResponse::new(None);
            *forbidden.status_mut() = StatusCode::FORBIDDEN;
            return Err(forbidden);
        }
        response
            .headers_mut()
            .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(PROTOCOL));
        Ok(response)
    }
}
