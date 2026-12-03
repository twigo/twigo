use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use twigo_core::testing::TestCore;

use super::*;

async fn status(request: Request) -> StatusCode {
    match tokio_tungstenite::connect_async(request).await {
        Ok((_, response)) => response.status(),
        Err(Error::Http(response)) => response.status(),
        Err(error) => panic!("{error}"),
    }
}

fn with(port: u16, header: &'static str, value: Option<&str>) -> Request {
    let mut request = request(port);
    match value {
        Some(value) => {
            request
                .headers_mut()
                .insert(header, HeaderValue::from_str(value).unwrap());
        }
        None => {
            request.headers_mut().remove(header);
        }
    }
    request
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_at_its_origin_on_this_listener_with_the_token_is_answered_with_the_protocol() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let port = served(dir.path(), core, windows).await.port;

    let (_page, response) = tokio_tungstenite::connect_async(request(port))
        .await
        .unwrap();
    assert_eq!(response.headers()["Sec-WebSocket-Protocol"], "twigo");
    let localhost = with(port, "Host", Some(&format!("localhost:{port}")));
    assert_eq!(status(localhost).await, StatusCode::SWITCHING_PROTOCOLS);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handshake_without_the_token_the_origin_or_this_listener_as_its_host_is_refused_with_403()
{
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).core();
    let port = served(dir.path(), core, windows).await.port;

    let other = "f".repeat(64);
    let refused = [
        with(port, "Sec-WebSocket-Protocol", Some("twigo")),
        with(
            port,
            "Sec-WebSocket-Protocol",
            Some(&format!("twigo, token.{other}")),
        ),
        with(
            port,
            "Sec-WebSocket-Protocol",
            Some(&format!("token.{TOKEN}")),
        ),
        with(port, "Sec-WebSocket-Protocol", None),
        with(port, "Origin", Some("http://evil.example")),
        with(port, "Origin", Some("http://localhost:1431/")),
        with(port, "Origin", None),
        with(port, "Host", Some(&format!("evil.example:{port}"))),
        with(port, "Host", Some(&format!("127.0.0.1:{}", port + 1))),
    ];
    for (case, request) in refused.into_iter().enumerate() {
        assert_eq!(status(request).await, StatusCode::FORBIDDEN, "case {case}");
    }
}
