#![allow(clippy::disallowed_methods)]

#[cfg(unix)]
mod binary;
mod gate;
mod wire;

use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use twigo_commands::{Host, Table};
use twigo_core::{Core, Windows};
use twigo_devhost::{Downloads, Gate, serve};
use twigo_log::{Facts, Log};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ORIGIN: &str = "http://127.0.0.1:1431";

type Fatal = Arc<Mutex<Vec<&'static str>>>;

struct Served {
    port: u16,
    fatal: Fatal,
}

async fn served(dir: &Path, core: Arc<Core>, windows: Windows) -> Served {
    let downloads = Downloads::new(dir.join("downloads")).unwrap();
    served_by(dir, core, windows, Arc::new(downloads)).await
}

async fn served_by(dir: &Path, core: Arc<Core>, windows: Windows, host: Arc<dyn Host>) -> Served {
    let _ = twigo_log::capture();
    let log = Arc::new(Log::start(dir, &Facts::detect("0.0.0", None, None)));
    let table = Table::new(core, log, host);
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let gate = Gate::new(TOKEN.to_owned(), vec![ORIGIN.to_owned()], port);
    let fatal = Fatal::default();
    tokio::spawn(serve(listener, gate, windows, table, {
        let fatal = Arc::clone(&fatal);
        move |why| fatal.lock().unwrap().push(why)
    }));
    Served { port, fatal }
}

fn request(port: u16) -> Request {
    let mut request = format!("ws://127.0.0.1:{port}")
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    headers.insert("Origin", ORIGIN.parse().unwrap());
    headers.insert(
        "Sec-WebSocket-Protocol",
        format!("twigo, token.{TOKEN}").parse().unwrap(),
    );
    request
}

struct Page(WebSocketStream<MaybeTlsStream<TcpStream>>);

impl Page {
    async fn open(port: u16) -> Self {
        let (socket, _) = tokio_tungstenite::connect_async(request(port))
            .await
            .unwrap();
        Self(socket)
    }

    async fn send(&mut self, id: u32, command: &str, request: Value) {
        let call = json!({"id": id, "command": command, "request": request});
        self.0.send(Message::text(call.to_string())).await.unwrap();
    }

    async fn next(&mut self) -> Option<Result<Message, Error>> {
        tokio::time::timeout(Duration::from_secs(10), self.0.next())
            .await
            .expect("the host writes within 10 s")
    }

    async fn json(&mut self) -> Value {
        match self.next().await {
            Some(Ok(Message::Text(text))) => serde_json::from_str(&text).unwrap(),
            other => panic!("not a text frame: {other:?}"),
        }
    }

    async fn answer(&mut self, id: u32, command: &str, request: Value) -> Value {
        self.send(id, command, request).await;
        self.json().await
    }
}
