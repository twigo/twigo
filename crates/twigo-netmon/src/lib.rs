//! Wake from sleep and network changes, read from the OS (ARCHITECTURE 3.2):
//! on wake the transport retires every connection, and on a network change
//! the connections whose route moved.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod other;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use other as platform;

use std::time::Duration;

use tokio::sync::mpsc::{self, UnboundedReceiver};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Woke,
    NetworkChanged,
}

/// Network changes come in bursts; Firefox coalesces them for a second,
/// Chromium for two.
const QUIET: Duration = Duration::from_secs(1);

pub struct Watch {
    events: Coalescer,
    _listeners: platform::Listeners,
}

impl Watch {
    /// Starts listening, within a tokio runtime. A listener the OS refuses
    /// is reported and left out.
    pub fn start() -> Self {
        let (raw, raw_events) = mpsc::unbounded_channel();
        Self {
            events: Coalescer::new(raw_events),
            _listeners: platform::Listeners::start(raw),
        }
    }

    /// The next wake or network change. It runs in the caller's task, so a
    /// panic of it is the caller's.
    pub async fn next(&mut self) -> Option<Event> {
        self.events.next().await
    }
}

/// Passes wakes on at once and a burst of network changes once it has been
/// quiet for [`QUIET`].
struct Coalescer {
    raw: UnboundedReceiver<Event>,
    /// A burst of network changes is under way, waiting for its quiet.
    changing: bool,
}

impl Coalescer {
    fn new(raw: UnboundedReceiver<Event>) -> Self {
        Self {
            raw,
            changing: false,
        }
    }

    async fn next(&mut self) -> Option<Event> {
        twigo_panic::inject::check("network events");
        loop {
            if !self.changing {
                match self.raw.recv().await? {
                    Event::Woke => return Some(Event::Woke),
                    Event::NetworkChanged => self.changing = true,
                }
            }
            match tokio::time::timeout(QUIET, self.raw.recv()).await {
                Ok(Some(Event::NetworkChanged)) => {}
                Ok(Some(Event::Woke)) => return Some(Event::Woke),
                Ok(None) | Err(_) => {
                    self.changing = false;
                    return Some(Event::NetworkChanged);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::time::{Instant, sleep};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_burst_of_network_changes_comes_once_and_a_wake_at_once() {
        let (raw, raw_events) = mpsc::unbounded_channel();
        let mut events = Coalescer::new(raw_events);
        let begun = Instant::now();
        let burst = async {
            for _ in 0..5 {
                raw.send(Event::NetworkChanged).unwrap();
                sleep(Duration::from_millis(500)).await;
            }
            raw.send(Event::Woke).unwrap();
        };
        let (woke, ()) = tokio::join!(events.next(), burst);
        assert_eq!(woke, Some(Event::Woke));
        assert_eq!(begun.elapsed(), Duration::from_millis(2500));

        assert_eq!(events.next().await, Some(Event::NetworkChanged));
        assert_eq!(begun.elapsed(), Duration::from_millis(2500) + QUIET);

        raw.send(Event::NetworkChanged).unwrap();
        drop(raw);
        assert_eq!(events.next().await, Some(Event::NetworkChanged));
        assert_eq!(events.next().await, None);
    }
}
