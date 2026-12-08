//! The policy of the kuberc that kubectl in the login shell reads, which
//! decides which exec plugins may run (ARCHITECTURE 6.2), and its problem.

use std::sync::atomic::{self, AtomicU64};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::watch;
use twigo_ipc::{ErrorCode, IpcError};
use twigo_kube::files::Watch;
use twigo_kube::kuberc::{self, Location, Policy};
use twigo_log::problems;
use twigo_panic::Reporter;

use crate::Core;

pub(crate) struct Kuberc {
    /// None until the login shell's environment is known and the file has
    /// been read once.
    policy: watch::Sender<Option<Arc<Policy>>>,
    /// Where it follows the file, and its watch.
    followed: Mutex<Option<(Location, Option<Watch>)>>,
    /// Counts the follows, so that a watch replaced cannot publish after
    /// its successor.
    generation: Arc<AtomicU64>,
    /// The problem last told, so that it logs each change once.
    told: Arc<Mutex<Option<IpcError>>>,
    reporter: Reporter,
}

impl Kuberc {
    pub(crate) fn new(reporter: Reporter) -> Self {
        Self {
            policy: watch::Sender::new(None),
            followed: Mutex::new(None),
            generation: Arc::new(AtomicU64::new(0)),
            told: Arc::default(),
            reporter,
        }
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Option<Arc<Policy>>> {
        self.policy.subscribe()
    }

    /// The policy as last read, none before the first read.
    pub(crate) fn current(&self) -> Option<Arc<Policy>> {
        self.policy.borrow().clone()
    }

    /// The policy, once the file has been read.
    pub(crate) async fn policy(&self) -> Arc<Policy> {
        self.policy
            .subscribe()
            .wait_for(Option::is_some)
            .await
            .expect("the core outlives its subscribers")
            .clone()
            .expect("waited for")
    }

    /// Follows the kuberc at `location`, unless it does already.
    fn follow(&self, location: Location) {
        let mut followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        if followed.as_ref().is_some_and(|(held, _)| *held == location) {
            return;
        }
        followed.take();
        *followed = Some((location.clone(), self.watch(&location)));
    }

    /// Follows the location it followed when its watch panicked, and says
    /// whether it had one.
    pub(crate) fn restart(&self) -> bool {
        let mut followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((location, watch)) = followed.as_mut() else {
            return false;
        };
        watch.take();
        *watch = self.watch(location);
        true
    }

    fn watch(&self, location: &Location) -> Option<Watch> {
        let generation = self.generation.fetch_add(1, atomic::Ordering::AcqRel) + 1;
        let publish = {
            let (policy, current) = (self.policy.clone(), Arc::clone(&self.generation));
            let told = Arc::clone(&self.told);
            move |next: Policy| {
                // Under the channel's write lock, which the successor's
                // publish takes too, so the two cannot interleave.
                policy.send_if_modified(|held| {
                    if current.load(atomic::Ordering::Acquire) != generation {
                        return false;
                    }
                    tell(&told, &next);
                    if held.as_deref() == Some(&next) {
                        return false;
                    }
                    *held = Some(Arc::new(next));
                    true
                });
            }
        };
        let reporter = self.reporter.clone();
        kuberc::follow(location, publish.clone(), move || {
            reporter.panicked("kuberc watch");
        })
        .unwrap_or_else(|error| {
            let file = location.file().map(|file| file.display().to_string());
            tracing::error!(path = file, %error, "could not watch the kuberc, so Twigo sees no change to it");
            publish(Policy::read(location));
            None
        })
    }
}

/// Puts the problem on the run's list at every read that finds the file
/// unusable, which changes nothing where the list already agrees, and takes
/// it off once one does not; logs only what changed.
fn tell(told: &Mutex<Option<IpcError>>, policy: &Policy) {
    let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
    match policy {
        Policy::Unreadable { file, error } => {
            let problem = IpcError::new(
                ErrorCode::KubercUnreadable,
                format!(
                    "Twigo runs no credential plugin while the kuberc {} cannot be used: {error}",
                    file.display()
                ),
            );
            if told.as_ref() != Some(&problem) {
                tracing::warn!(path = %file.display(), %error, "Twigo runs no credential plugin while the kuberc cannot be used");
            }
            problems::report(problem.clone());
            *told = Some(problem);
        }
        _ => {
            if told.take().is_some() {
                tracing::info!(code = %ErrorCode::KubercUnreadable, "the kuberc can be used again");
                problems::clear(ErrorCode::KubercUnreadable);
            }
        }
    }
}

impl Core {
    /// Follows the kuberc where the login shell's environment says it is,
    /// and drops the credentials of the plugins it denies as soon as it
    /// does, or as the shell's `PATH` makes it.
    pub(crate) async fn follow_kuberc(&self) {
        let mut shell = self.shell_env.subscribe();
        let mut policy = self.kuberc.subscribe();
        loop {
            let env = shell.borrow_and_update().clone();
            if let Some(env) = env {
                self.kuberc.follow(Location::of(&env));
            }
            policy.borrow_and_update();
            self.credentials.enforce();
            let ended = tokio::select! {
                changed = shell.changed() => changed.is_err(),
                changed = policy.changed() => changed.is_err(),
            };
            if ended {
                return;
            }
        }
    }
}
