use tokio::sync::mpsc::UnboundedSender;

use crate::Event;

/// Holds the sender: without it the watch would end, not wait.
pub struct Listeners {
    _events: UnboundedSender<Event>,
}

impl Listeners {
    pub fn start(events: UnboundedSender<Event>) -> Self {
        Self { _events: events }
    }
}
