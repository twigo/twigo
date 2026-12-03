//! What a connection has yet to write, bounded in bytes. A sink pushes
//! without waiting, from any thread and under the core's locks, and a page
//! that falls behind loses its connection, never a frame: the page fails a
//! view on a gap in its batches.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

/// What may wait for a page that reads slowly. The page holds back what can
/// be queued today: the flush kernel sends an item's next batch only once
/// the page acknowledged the last, the largest today about 1 MB (a Helm
/// release such as the Helm live test's of 13 dashboards), and a terminal
/// stops reading at 256 KiB unacknowledged. 64 MiB holds 48 such batches and 64 terminals at once.
pub(crate) const LIMIT: usize = 64 << 20;

pub(crate) struct Queue {
    state: Mutex<State>,
    ready: Notify,
    /// Cancelled when a push would pass [`LIMIT`], for the connection's task
    /// to close the connection.
    pub(crate) overflowed: CancellationToken,
}

struct State {
    messages: VecDeque<Message>,
    bytes: usize,
    closed: bool,
}

impl Queue {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                messages: VecDeque::new(),
                bytes: 0,
                closed: false,
            }),
            ready: Notify::new(),
            overflowed: CancellationToken::new(),
        }
    }

    /// Queues `message`, or says the page takes no more: its connection
    /// ended, or this message would pass the limit, which ends it.
    pub(crate) fn push(&self, message: Message) -> bool {
        let mut state = self.state();
        if state.closed {
            return false;
        }
        let bytes = state.bytes + message.len();
        if bytes > LIMIT {
            state.closed = true;
            drop(state);
            self.overflowed.cancel();
            return false;
        }
        state.bytes = bytes;
        state.messages.push_back(message);
        drop(state);
        self.ready.notify_one();
        true
    }

    /// The next message to write, once there is one.
    pub(crate) async fn next(&self) -> Message {
        loop {
            {
                let mut state = self.state();
                if let Some(message) = state.messages.pop_front() {
                    state.bytes -= message.len();
                    return message;
                }
            }
            self.ready.notified().await;
        }
    }

    /// Refuses every later push, as the connection ends.
    pub(crate) fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        state.messages.clear();
        state.bytes = 0;
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
