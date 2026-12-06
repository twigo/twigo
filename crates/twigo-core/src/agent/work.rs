//! The CPU work of an agent's calls: what Twigo makes of an answer once it
//! is read, and of the agent's own text, runs on the blocking pool, so no
//! call holds the async workers that the window's reads and the other
//! agents' calls share.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex};

use tokio::sync::Semaphore;
use twigo_policy::ClientId;

/// How many jobs of all agents' run at once: each holds a core, and two
/// leave the rest of the machine's to the window and the clusters' reads,
/// while two agents' calls still run side by side.
const AT_ONCE: usize = 2;

/// The jobs under way: one of each client at a time, so a client that calls
/// again before its job ends waits for it, and [`AT_ONCE`] of all clients.
pub(crate) struct Work {
    clients: Mutex<HashMap<ClientId, Arc<Semaphore>>>,
    all: Arc<Semaphore>,
    #[cfg(feature = "test-util")]
    before: Mutex<Option<Before>>,
}

#[cfg(feature = "test-util")]
pub(crate) type Before = Arc<dyn Fn(ClientId) + Send + Sync>;

impl Default for Work {
    fn default() -> Self {
        Self {
            clients: Mutex::default(),
            all: Arc::new(Semaphore::new(AT_ONCE)),
            #[cfg(feature = "test-util")]
            before: Mutex::default(),
        }
    }
}

impl Work {
    /// What `job` returns, run on the blocking pool once no other job of
    /// `client`'s runs and fewer than [`AT_ONCE`] of all do. The job holds
    /// its turn until it ends: a call dropped while it runs, as by a cancel
    /// or a quit, no longer waits for it, and its result is dropped, but the
    /// client's next job waits for it all the same.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        client: ClientId,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let own = Arc::clone(
            self.clients
                .lock()
                .unwrap_or_else(|held| held.into_inner())
                .entry(client)
                .or_insert_with(|| Arc::new(Semaphore::new(1))),
        );
        let own = own
            .acquire_owned()
            .await
            .expect("a client's turn is never closed");
        let any = Arc::clone(&self.all)
            .acquire_owned()
            .await
            .expect("the turns are never closed");
        #[cfg(feature = "test-util")]
        let before = self
            .before
            .lock()
            .unwrap_or_else(|held| held.into_inner())
            .clone();
        twigo_panic::blocking(move || {
            let _turns = (own, any);
            #[cfg(feature = "test-util")]
            if let Some(before) = before {
                before(client);
            }
            job()
        })
        .await
    }

    /// What `job` returns, run as `client`'s job, with the masks it counted
    /// in what it answers.
    pub(crate) async fn masked<T: Send + 'static>(
        &self,
        client: ClientId,
        job: impl FnOnce(&mut Masked) -> T + Send + 'static,
    ) -> (T, usize) {
        self.run(client, move || {
            let mut masked = Masked(0);
            let done = job(&mut masked);
            (done, masked.0)
        })
        .await
    }

    /// Runs `before` with its client at the start of each job from now on,
    /// on the job's thread.
    #[cfg(feature = "test-util")]
    pub(crate) fn before(&self, before: Before) {
        *self.before.lock().unwrap_or_else(|held| held.into_inner()) = Some(before);
    }
}

/// The masks a client's job counts in what it answers. Only
/// [`Work::masked`] makes one, as it runs the job, so what takes one runs as
/// a client's job.
pub(crate) struct Masked(usize);

impl Deref for Masked {
    type Target = usize;

    fn deref(&self) -> &usize {
        &self.0
    }
}

impl DerefMut for Masked {
    fn deref_mut(&mut self) -> &mut usize {
        &mut self.0
    }
}
