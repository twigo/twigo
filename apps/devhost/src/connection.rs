//! A connection, which is a page from its handshake to its close: it reads
//! the page's commands in order and writes their answers and their channels'
//! messages.
//!
//! The wire, which the webview's socket backend speaks:
//! - page to host, text: `{"id": <n>, "command": "<name>", "request": <json>}`,
//!   the ids rising from 1;
//! - host to page, text: `{"id": <n>, "ok": <response>}` or
//!   `{"id": <n>, "error": <IpcError>}`, `{"channel": <n>, "message": <json>}`,
//!   and `{"channel": <n>, "end": true}` once the core drops the command's
//!   sink; a channel's id is its command's, and its messages may come before
//!   the answer;
//! - host to page, binary: the channel's id in 4 bytes, big-endian, then a
//!   terminal's output.
//!
//! A frame the host cannot read closes the connection with 1008 and why.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error, Message};
use twigo_commands::{Answer, Caller, Outbox};
use twigo_core::Window;
use twigo_ipc::{Frame, IpcError};

use crate::Served;
use crate::queue::Queue;

/// The largest message a page may send: the API server takes a write's body
/// up to 3 MiB, and the page sends an edit's text inside a JSON string, whose
/// escapes add to it.
const MESSAGE_LIMIT: usize = 4 << 20;
/// As the policy proxy's: a handshake gets as long as a request's headers.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a closing connection waits to say why.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

type Socket = WebSocketStream<TcpStream>;

/// A command as the page sends it.
#[derive(Deserialize)]
struct Call {
    id: u32,
    command: String,
    #[serde(default)]
    request: Value,
}

/// Why a connection ends.
enum Ended {
    /// The page closed it, or it broke.
    Gone,
    /// The host refuses what the page sent, or the page fell behind.
    Refused(&'static str),
}

/// Serves `stream` once the gate lets its handshake through: a page of its
/// own, focused while the connection lasts.
pub(crate) async fn serve(stream: TcpStream, served: Arc<Served>) {
    // Small frames each way, which Nagle's algorithm would hold back.
    let _ = stream.set_nodelay(true);
    let config = WebSocketConfig::default()
        .max_message_size(Some(MESSAGE_LIMIT))
        .max_frame_size(Some(MESSAGE_LIMIT));
    let handshake =
        tokio_tungstenite::accept_hdr_async_with_config(stream, &served.gate, Some(config));
    let Ok(Ok(socket)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await else {
        return;
    };
    let page = Page::open(&served);
    let queue = Arc::new(Queue::new());
    let (mut sink, mut stream) = socket.split();
    let ended = {
        let reading = read(&mut stream, &served, &page, &queue);
        let writing = write(&mut sink, &queue);
        tokio::select! {
            ended = reading => ended,
            ended = writing => ended,
        }
    };
    queue.close();
    let closing = async {
        match ended {
            Ended::Gone => sink.close().await,
            Ended::Refused(reason) => {
                let frame = CloseFrame {
                    code: CloseCode::Policy,
                    reason: reason.into(),
                };
                sink.send(Message::Close(Some(frame))).await
            }
        }
    };
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, closing).await;
}

/// The connection's page, which ends with it, as it unwinds too.
struct Page<'a> {
    served: &'a Served,
    label: String,
    window: Arc<Window>,
}

impl<'a> Page<'a> {
    fn open(served: &'a Served) -> Self {
        let label = served.label();
        let window = served.windows.open(&label);
        served.windows.focus(&label, true);
        Self {
            served,
            label,
            window,
        }
    }
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        self.served.windows.end(&self.label);
    }
}

/// Answers the page's commands in the order they come: one that answers now
/// on this task, one that answers later on a task of its own.
async fn read(
    stream: &mut SplitStream<Socket>,
    served: &Served,
    page: &Page<'_>,
    queue: &Arc<Queue>,
) -> Ended {
    let mut last = 0;
    while let Some(message) = stream.next().await {
        let text = match message {
            Ok(Message::Text(text)) => text,
            Ok(Message::Binary(_)) => return Ended::Refused("the host reads only text frames"),
            Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => continue,
            Ok(Message::Close(_)) => return Ended::Gone,
            Err(Error::Capacity(_)) => return Ended::Refused("a message is larger than 4 MiB"),
            Err(Error::Utf8(_)) => return Ended::Refused("a text frame is not UTF-8"),
            Err(error) => {
                tracing::debug!(%error, "a page's connection failed");
                return Ended::Gone;
            }
        };
        let call: Call = match serde_json::from_str(&text) {
            Ok(call) => call,
            Err(error) => {
                tracing::debug!(
                    line = error.line(),
                    column = error.column(),
                    "a page sent a frame that is not a command"
                );
                return Ended::Refused("a frame is not a command");
            }
        };
        if call.id <= last {
            return Ended::Refused("a command's id is not above the last");
        }
        last = call.id;
        if !answer(served, page, call, queue) {
            return Ended::Gone;
        }
    }
    Ended::Gone
}

/// Runs `call` and queues its answer, or takes the fatal path, as the app's
/// invoke handler does, for a command that panicked as it answered now.
fn answer(served: &Served, page: &Page<'_>, call: Call, queue: &Arc<Queue>) -> bool {
    let id = call.id;
    let mut caller = Called {
        id,
        window: &page.window,
        request: &call.request,
        queue,
    };
    let answered = catch_unwind(AssertUnwindSafe(|| {
        served.table.call(&call.command, &page.label, &mut caller)
    }));
    match answered {
        Err(_) => {
            (served.fatal)("a command panicked");
            return false;
        }
        Ok(Answer::Now(answered)) => {
            queue.push(reply(id, answered));
        }
        Ok(Answer::Later(answer)) => {
            let queue = Arc::clone(queue);
            #[expect(
                clippy::disallowed_methods,
                reason = "left to tokio (ARCHITECTURE 2.1): the table runs the command under contain, which answers internal.panic, so only queueing the answer is left here"
            )]
            tokio::spawn(async move { queue.push(reply(id, answer.await)) });
        }
    }
    true
}

/// Writes what the queue holds until the connection breaks or the page falls
/// behind.
async fn write(sink: &mut SplitSink<Socket, Message>, queue: &Queue) -> Ended {
    loop {
        let message = tokio::select! {
            biased;
            () = queue.overflowed.cancelled() => break,
            message = queue.next() => message,
        };
        let sent = tokio::select! {
            biased;
            () = queue.overflowed.cancelled() => break,
            sent = sink.send(message) => sent,
        };
        if let Err(error) = sent {
            tracing::debug!(%error, "could not write to a page");
            return Ended::Gone;
        }
    }
    tracing::warn!("a page fell behind what the host had for it, so its connection ends");
    Ended::Refused("the page fell behind")
}

fn reply(id: u32, answered: Result<Box<RawValue>, IpcError>) -> Message {
    let text = match answered {
        Ok(ok) => format!(r#"{{"id":{id},"ok":{}}}"#, ok.get()),
        Err(error) => {
            let error = serde_json::to_string(&error).expect("an IpcError serializes");
            format!(r#"{{"id":{id},"error":{error}}}"#)
        }
    };
    Message::text(text)
}

/// A command as the table's caller: its page is the connection's, and its
/// channel is the one with its id.
struct Called<'a> {
    id: u32,
    window: &'a Arc<Window>,
    request: &'a Value,
    queue: &'a Arc<Queue>,
}

impl Caller for Called<'_> {
    fn page(&mut self) -> Result<Arc<Window>, IpcError> {
        Ok(Arc::clone(self.window))
    }

    fn request(&mut self) -> Result<&Value, IpcError> {
        Ok(self.request)
    }

    fn channel(&mut self) -> Result<Outbox, IpcError> {
        let mut channel = Channel {
            id: self.id,
            queue: Arc::clone(self.queue),
        };
        Ok(Box::new(move |frame| channel.send(frame)))
    }
}

/// A command's channel, which says its end once the core drops its sink.
struct Channel {
    id: u32,
    queue: Arc<Queue>,
}

impl Channel {
    fn send(&mut self, frame: Frame) -> bool {
        let id = self.id;
        self.queue.push(match frame {
            Frame::Json(json) => Message::text(format!(r#"{{"channel":{id},"message":{json}}}"#)),
            Frame::Raw(bytes) => {
                let mut framed = Vec::with_capacity(4 + bytes.len());
                framed.extend_from_slice(&id.to_be_bytes());
                framed.extend_from_slice(&bytes);
                Message::binary(framed)
            }
        })
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.queue.push(Message::text(format!(
            r#"{{"channel":{},"end":true}}"#,
            self.id
        )));
    }
}
