//! What a page follows of the app's values as they change (ARCHITECTURE 2.1,
//! "Multiple windows"): the contexts, Twigo's own problems, a space's
//! resources and the keyboard layout, each in the page's slot of its kind,
//! where the later follow of the kind replaces it, whichever finishes first,
//! and the page's end drops it.

use std::sync::{Arc, Mutex, PoisonError};

use twigo_cache::discovery::Resources;
use twigo_ipc::{Catalog, Discovered, IpcError, KeyboardLayout};

use crate::Core;
use crate::windows::{Follows, Unfollow, Window};

impl Core {
    /// The contexts the catalog lists, with what each lets through now, once
    /// its sources have been read; then `send` gets them again at each
    /// change of the catalog or of what a context lets through, once for a
    /// change that is both, until it says the page is gone. Async, as it
    /// spawns.
    pub async fn follow_contexts(
        &self,
        window: &Window,
        mut send: impl FnMut(Catalog) -> bool + Send + 'static,
    ) -> Catalog {
        let turn = window.id().turn();
        let mut contexts = self.catalog.subscribe();
        let mut access = self.policy.changes();
        // Marks what it answers with as seen, so the follower sends only what
        // comes after.
        let listed = contexts
            .wait_for(Option::is_some)
            .await
            .expect("the catalog outlives its subscribers")
            .clone()
            .expect("waited for");
        access.borrow_and_update();
        let current = listed.ipc(&self.policy);
        let policy = Arc::clone(&self.policy);
        let follower = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    changed = contexts.changed() => if changed.is_err() { return },
                    changed = access.changed() => if changed.is_err() { return },
                }
                // A change of the catalog can tick both, and the catalog's
                // branch is polled first: this leaves them one send.
                access.borrow_and_update();
                let listed = contexts.borrow_and_update().clone();
                if let Some(listed) = listed
                    && !send(listed.ipc(&policy))
                {
                    return;
                }
            }
        });
        window.follow(Follows::Contexts, Unfollow::task(turn, follower));
        current
    }

    /// What Twigo's own files could not do this run; then `send` gets the
    /// list again at each change, until it says the page is gone. Async, as
    /// it spawns.
    pub async fn follow_problems(
        &self,
        window: &Window,
        mut send: impl FnMut(Vec<IpcError>) -> bool + Send + 'static,
    ) -> Vec<IpcError> {
        let turn = window.id().turn();
        let mut problems = twigo_log::problems::watch();
        let current = problems.borrow_and_update().clone();
        let follower = tokio::spawn(async move {
            while problems.changed().await.is_ok() {
                let next = problems.borrow_and_update().clone();
                if !send(next) {
                    return;
                }
            }
        });
        window.follow(Follows::Problems, Unfollow::task(turn, follower));
        current
    }

    /// The resources a space's context serves: `send` gets them, or why
    /// they cannot be read, then each change, until it says the page is
    /// gone. The page keeps the follow that took its turn last: the space it
    /// asked for last, as the webview sends the next watch only after the
    /// answer. Async, as it spawns.
    pub async fn follow_resources(
        self: &Arc<Self>,
        window: &Window,
        space: &str,
        mut send: impl FnMut(Discovered) -> bool + Send + 'static,
    ) {
        let turn = window.id().turn();
        let (core, space) = (Arc::clone(self), space.to_owned());
        let follower = tokio::spawn(async move {
            let mut resources = match core.resources(&space).await {
                Ok(resources) => resources,
                Err(error) => {
                    send(Discovered::Failed { error });
                    return;
                }
            };
            while let Some(next) = resources.next().await
                && send(next)
            {}
        });
        window.follow(Follows::Resources, Unfollow::task(turn, follower));
    }

    async fn resources(&self, space: &str) -> Result<Resources, IpcError> {
        let context = self.context(space)?;
        Ok(self.followed(&context).await.follow())
    }

    /// The active keyboard layout; then `send` gets each change, on the
    /// thread the OS reports it on, until it says the page is gone. A watch
    /// that could not start answers why.
    pub fn follow_keyboard(
        &self,
        window: &Window,
        send: impl FnMut(KeyboardLayout) -> bool + Send + 'static,
    ) -> Result<KeyboardLayout, IpcError> {
        let turn = window.id().turn();
        let watch = self.keyboard.as_ref().map_err(IpcError::from)?;
        let send = Mutex::new(Some(send));
        let (layout, subscription) = watch.subscribe(move |layout| {
            let mut send = send.lock().unwrap_or_else(PoisonError::into_inner);
            if send.as_mut().is_some_and(|send| !send(layout.clone())) {
                *send = None;
            }
        });
        window.follow(
            Follows::Keyboard,
            Unfollow::new(turn, move || drop(subscription)),
        );
        Ok(layout)
    }
}
