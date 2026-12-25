//! A context's discovery, followed for as long as something follows it
//! (ARCHITECTURE 3.6): what `resources_watch` sends the webview and what pod
//! and node lists and open objects read of the Metrics API come from one
//! follower, shared by all of them, which stops with the last of them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use tokio::sync::watch;
use tokio_util::task::AbortOnDropHandle;
use twigo_ipc::{Discovered, IpcError};
use twigo_kube::discovery::Cache;
use twigo_kube::kubeconfig::Fingerprint;

use super::{Follower, Retry};
use crate::hub::{ContextName, Hub};
use crate::metrics::Api;

/// The seam of a context's follower, as `TWIGO_PANIC` names it.
const ITEM: &str = "discovery follower";

/// The follower of each context, started when something first asks for it and
/// held by the watches of the context's resources and the readers of its metrics:
/// with the last of them gone its watches and fetches stop.
pub struct Followers {
    hub: Hub,
    cache: Arc<Cache>,
    contexts: Mutex<HashMap<ContextName, Arc<Slot>>>,
}

#[derive(Default)]
struct Slot {
    /// Never held across an await: a list's or an object's opening is polled once and then
    /// only when its webview answers, which a hidden document never does, so a lock that
    /// passed to it would keep every other asker of the context waiting.
    followed: Mutex<Weak<Followed>>,
    /// What the follower last confirmed, for the next one to begin from.
    kept: Mutex<Option<Kept>>,
}

#[derive(Clone, Copy)]
struct Kept {
    fingerprint: Fingerprint,
    api: Api,
}

impl Followers {
    pub fn new(hub: Hub, cache: Arc<Cache>) -> Self {
        Self {
            hub,
            cache,
            contexts: Mutex::default(),
        }
    }

    /// The context's follower, a new one when nobody holds it; `entry` is awaited only to
    /// start it. A new follower begins from the Metrics API's state its predecessor last
    /// confirmed under the same fingerprint, so a list opened again has the metric columns in
    /// the batch that brings its own, and its first answer corrects it.
    /// Askers that find none at once each build one, and the first to finish keeps its own:
    /// the others' are dropped before they run. A follower that panicked counts as none, so
    /// the next asker starts another, as the hub starts a failed upstream again.
    pub async fn get(
        &self,
        context: &str,
        entry: impl Future<Output = watch::Receiver<Option<Fingerprint>>>,
    ) -> Arc<Followed> {
        let slot = Arc::clone(
            self.contexts
                .lock()
                .expect("followers lock")
                .entry(ContextName::new(context))
                .or_default(),
        );
        if let Some(followed) = live(&slot.followed.lock().expect("followed lock")) {
            return followed;
        }
        let entry = entry.await;
        let fingerprint = *entry.borrow();
        let kept = (*slot.kept.lock().expect("kept lock"))
            .filter(|kept| Some(kept.fingerprint) == fingerprint);
        let follower = Follower::new(
            self.hub.clone(),
            Arc::clone(&self.cache),
            context.to_owned(),
            entry,
        )
        .await;
        let mut held = slot.followed.lock().expect("followed lock");
        if let Some(followed) = live(&held) {
            return followed;
        }
        let followed = Arc::new(Followed::start(follower, kept, Arc::clone(&slot)));
        *held = Arc::downgrade(&followed);
        followed
    }

    /// Has the context's follower, if it has one, fetch again at once if its last fetch failed.
    pub fn retry_now(&self, context: &str) {
        let slot = self
            .contexts
            .lock()
            .expect("followers lock")
            .get(&ContextName::new(context))
            .cloned();
        if let Some(followed) =
            slot.and_then(|slot| live(&slot.followed.lock().expect("followed lock")))
        {
            followed.retry.ask();
        }
    }
}

/// The follower `held` names, unless it is gone or ended.
fn live(held: &Weak<Followed>) -> Option<Arc<Followed>> {
    held.upgrade()
        .filter(|followed| !followed.resources.is_closed())
}

pub struct Followed {
    resources: watch::Receiver<Option<Discovered>>,
    api: watch::Receiver<Api>,
    retry: Retry,
    _task: AbortOnDropHandle<()>,
}

impl Followed {
    fn start(follower: Follower, kept: Option<Kept>, slot: Arc<Slot>) -> Self {
        let retry = follower.retry();
        let (found, resources) = watch::channel(None);
        let (served, api) = watch::channel(kept.map_or(Api::Absent, |kept| kept.api));
        #[expect(
            clippy::disallowed_methods,
            reason = "an item: contain below; Followed sends `Discovered::Failed` with `internal.panic`, and dropping it aborts the task"
        )]
        let task = AbortOnDropHandle::new(tokio::spawn(async move {
            if twigo_panic::contain(ITEM, follow(follower, kept, &slot, &served, &found))
                .await
                .is_err()
            {
                found.send_replace(Some(Discovered::Failed {
                    error: IpcError::panicked("following this context's resources"),
                }));
            }
        }));
        Self {
            resources,
            api,
            retry,
            _task: task,
        }
    }

    pub fn api(&self) -> watch::Receiver<Api> {
        self.api.clone()
    }

    /// What one `resources_watch` sends: the resources as they stand, then each change. A
    /// follower whose last fetch failed fetches again, as a new one would.
    pub fn follow(self: &Arc<Self>) -> Resources {
        self.retry.ask();
        Resources {
            receiver: self.resources.clone(),
            started: false,
            _followed: Arc::clone(self),
        }
    }
}

async fn follow(
    mut follower: Follower,
    kept: Option<Kept>,
    slot: &Slot,
    served: &watch::Sender<Api>,
    found: &watch::Sender<Option<Discovered>>,
) {
    // Until the cluster answers, the kept state stands for as long as the context's
    // fingerprint is the one it was kept for: neither the cluster's name, which comes
    // first, nor a failure to reach it says the cluster no longer serves it.
    let mut trusted = kept.map(|kept| kept.fingerprint);
    loop {
        let discovered = follower.next().await;
        if matches!(discovered, Discovered::Ready { .. }) || follower.fingerprint() != trusted {
            trusted = None;
        }
        if trusted.is_none() {
            let reached = follower.api();
            // First, so whoever hears the resources reads what they serve.
            served.send_if_modified(|served| std::mem::replace(served, reached) != reached);
            if matches!(discovered, Discovered::Ready { .. }) {
                *slot.kept.lock().expect("kept lock") =
                    follower.fingerprint().map(|fingerprint| Kept {
                        fingerprint,
                        api: reached,
                    });
            }
        }
        found.send_if_modified(|found| {
            let changed = found.as_ref() != Some(&discovered);
            *found = Some(discovered);
            changed
        });
    }
}

pub struct Resources {
    receiver: watch::Receiver<Option<Discovered>>,
    started: bool,
    _followed: Arc<Followed>,
}

impl Resources {
    /// What the follower knows when first asked, once it knows anything, then each change;
    /// changes that come in between are one. None once the follower has ended, as one that
    /// panicked does after its failure.
    pub async fn next(&mut self) -> Option<Discovered> {
        if !self.started {
            self.started = true;
            return self.receiver.wait_for(Option::is_some).await.ok()?.clone();
        }
        loop {
            self.receiver.changed().await.ok()?;
            if let Some(found) = self.receiver.borrow_and_update().clone() {
                return Some(found);
            }
        }
    }
}

#[cfg(test)]
mod tests;
