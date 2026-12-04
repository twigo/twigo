//! The development host: Twigo's core and command table over a WebSocket on
//! 127.0.0.1, for the webview in a browser (ARCHITECTURE 2.1). A connection
//! is a page; the binary is `src/main.rs`.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod connection;
mod gate;
mod host;
mod queue;
mod seed;
mod start;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::net::TcpListener;
use twigo_commands::Table;
use twigo_core::Windows;
use twigo_log::Repeats;

pub use gate::Gate;
pub use host::Downloads;
pub use seed::plant;
pub use start::{Config, IDENTIFIER, mcp_socket};

/// How long accepting pauses after a failure, such as running out of file
/// descriptors, which accepting again at once would only repeat.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// What every connection shares.
struct Served {
    gate: Gate,
    windows: Windows,
    table: Table,
    fatal: Box<dyn Fn(&'static str) + Send + Sync>,
    pages: AtomicU64,
}

impl Served {
    /// The label of the next page, `browser-1` for the first.
    fn label(&self) -> String {
        format!("browser-{}", self.pages.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

/// Serves `listener` for the rest of the process: each connection `gate`
/// lets through is a page of `windows`, whose commands `table` answers. A
/// command that panics as it answers now calls `fatal`, as the app's fatal
/// path runs for one.
pub async fn serve(
    listener: TcpListener,
    gate: Gate,
    windows: Windows,
    table: Table,
    fatal: impl Fn(&'static str) + Send + Sync + 'static,
) {
    let served = Arc::new(Served {
        gate,
        windows,
        table,
        fatal: Box::new(fatal),
        pages: AtomicU64::new(0),
    });
    let mut failures = Repeats::default();
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => {
                if let Some(count) = failures.ended() {
                    tracing::warn!(
                        count,
                        "the development host accepts connections again, after more failures"
                    );
                }
                stream
            }
            Err(error) => {
                if failures.failed() {
                    tracing::warn!(%error, "the development host could not accept a connection");
                }
                tokio::time::sleep(ACCEPT_PAUSE).await;
                continue;
            }
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "left to tokio (ARCHITECTURE 2.1): a panic ends this connection and its page, which the browser sees as the host gone; the log shows it"
        )]
        tokio::spawn(connection::serve(stream, Arc::clone(&served)));
    }
}
