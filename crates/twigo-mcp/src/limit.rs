//! How many calls an MCP client makes: a token bucket for each client, held
//! across its connections, so a loop that calls a tool again at once cannot
//! turn each call into a request to the cluster. A call over it is refused,
//! and its audit line says so.

use std::collections::HashMap;
use std::sync::Mutex;

use tokio::time::Instant;
use twigo_log::Repeats;
use twigo_policy::ClientId;

const BURST: f64 = 30.0;

const PER_SECOND: f64 = 5.0;

struct Bucket {
    tokens: f64,
    at: Instant,
    refused: Repeats,
}

#[derive(Default)]
pub(crate) struct Limits {
    buckets: Mutex<HashMap<ClientId, Bucket>>,
}

impl Limits {
    pub(crate) fn take(&self, client: ClientId) -> bool {
        let now = Instant::now();
        let mut buckets = self.buckets.lock().unwrap_or_else(|held| held.into_inner());
        let bucket = buckets.entry(client).or_insert_with(|| Bucket {
            tokens: BURST,
            at: now,
            refused: Repeats::default(),
        });
        let elapsed = now.saturating_duration_since(bucket.at).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * PER_SECOND).min(BURST);
        bucket.at = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            if let Some(followed) = bucket.refused.ended() {
                tracing::info!(followed, "an MCP client is under its call limit again");
            }
            return true;
        }
        if bucket.refused.failed() {
            tracing::warn!("an MCP client is over its call limit");
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn client(last: &str) -> ClientId {
        format!("{last:0>32}").parse().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_burst_passes_then_calls_wait_for_their_turn_and_clients_do_not_share() {
        let limits = Limits::default();
        let a = client("a");
        for _ in 0..30 {
            assert!(limits.take(a));
        }
        assert!(!limits.take(a));
        assert!(limits.take(client("b")));
        tokio::time::advance(Duration::from_millis(150)).await;
        assert!(!limits.take(a));
        tokio::time::advance(Duration::from_millis(100)).await;
        assert!(limits.take(a));
        assert!(!limits.take(a));
        tokio::time::advance(Duration::from_secs(60)).await;
        for _ in 0..30 {
            assert!(limits.take(a));
        }
        assert!(!limits.take(a));
    }
}
