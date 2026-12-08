//! The policy of the kuberc that kubectl in the login shell reads, which
//! decides which exec plugins may run (ARCHITECTURE 6.2), and its problem.

use std::sync::atomic::{self, AtomicU64};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use twigo_env::ShellEnv;
use twigo_ipc::{ErrorCode, IpcError};
use twigo_kube::files::{self, Watch};
use twigo_kube::kuberc::{self, Follower, Location, Policy};
use twigo_log::{Repeats, problems};
use twigo_panic::Reporter;

/// How often the duty reads the kuberc, and tries its watch again, while
/// the watch cannot start.
const POLL: Duration = Duration::from_secs(2);

/// Starts the watch of a kuberc: [`kuberc::follow`], but for a test of a
/// watch that cannot start.
type Start =
    fn(&Location, Publisher, Box<dyn FnOnce() + Send>) -> Result<Option<Watch>, files::Error>;

pub(crate) struct Kuberc {
    /// None until the login shell's environment is known and the file has
    /// been read once.
    policy: watch::Sender<Option<Arc<Policy>>>,
    followed: Mutex<Option<Followed>>,
    /// Counts the follows, so that a watch replaced cannot publish after
    /// its successor.
    generation: Arc<AtomicU64>,
    /// The problem last told, so that it logs each change once.
    told: Arc<Mutex<Option<IpcError>>>,
    reporter: Reporter,
    start: Start,
}

/// Where it follows the file, and how.
struct Followed {
    location: Location,
    following: Following,
}

enum Following {
    /// Through its watch, none where kuberc is off.
    Watched { _watch: Option<Watch> },
    /// By the duty's read every 2 s, while its watch cannot start.
    Polled {
        follower: Box<Follower>,
        publisher: Publisher,
        failures: Repeats,
    },
}

impl Kuberc {
    pub(crate) fn new(reporter: Reporter) -> Self {
        Self {
            policy: watch::Sender::new(None),
            followed: Mutex::new(None),
            generation: Arc::new(AtomicU64::new(0)),
            told: Arc::default(),
            reporter,
            start: |location, publisher, on_panic| {
                kuberc::follow(location, move |next| publisher.publish(next), on_panic)
            },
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

    /// Follows the kuberc where the login shell's environment says it is,
    /// and calls `enforce` at each change of its policy or of the shell;
    /// reads the file, and tries its watch again, every 2 s while the watch
    /// cannot start.
    pub(crate) async fn follow_shell(
        &self,
        mut shell: watch::Receiver<Option<Arc<ShellEnv>>>,
        enforce: impl Fn(),
    ) {
        let mut policy = self.subscribe();
        loop {
            let env = shell.borrow_and_update().clone();
            if let Some(env) = env {
                self.follow(Location::of(&env));
            }
            policy.borrow_and_update();
            enforce();
            let polled = self.polled();
            let poll = async {
                if polled {
                    tokio::time::sleep(POLL).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            let ended = tokio::select! {
                changed = shell.changed() => changed.is_err(),
                changed = policy.changed() => changed.is_err(),
                () = poll => {
                    self.poll();
                    false
                }
            };
            if ended {
                return;
            }
        }
    }

    /// Follows the kuberc at `location`, unless it does already.
    fn follow(&self, location: Location) {
        let mut followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        if followed
            .as_ref()
            .is_some_and(|held| held.location == location)
        {
            return;
        }
        followed.take();
        let following = self.watch(&location);
        *followed = Some(Followed {
            location,
            following,
        });
    }

    /// Follows the location it followed when its watch panicked, and says
    /// whether it had one.
    pub(crate) fn restart(&self) -> bool {
        let mut followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(followed) = followed.as_mut() else {
            return false;
        };
        followed.following = Following::Watched { _watch: None };
        followed.following = self.watch(&followed.location);
        true
    }

    fn watch(&self, location: &Location) -> Following {
        let publisher = Publisher {
            policy: self.policy.clone(),
            current: Arc::clone(&self.generation),
            generation: self.generation.fetch_add(1, atomic::Ordering::AcqRel) + 1,
            told: Arc::clone(&self.told),
        };
        let error = match self.start_watch(location, publisher.clone()) {
            Ok(watch) => return Following::Watched { _watch: watch },
            Err(error) => error,
        };
        let file = location.file().map(|file| file.display().to_string());
        tracing::warn!(path = file, %error, "could not watch the kuberc, so Twigo reads it every 2 s until it can");
        let mut failures = Repeats::default();
        failures.failed();
        let mut follower =
            Box::new(Follower::of(location).expect("a watch that fails watches a file"));
        follower.read(|next| publisher.publish(next));
        Following::Polled {
            follower,
            publisher,
            failures,
        }
    }

    fn start_watch(
        &self,
        location: &Location,
        publisher: Publisher,
    ) -> Result<Option<Watch>, files::Error> {
        let reporter = self.reporter.clone();
        (self.start)(
            location,
            publisher,
            Box::new(move || reporter.panicked("kuberc watch")),
        )
    }

    fn polled(&self) -> bool {
        let followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        followed
            .as_ref()
            .is_some_and(|followed| matches!(followed.following, Following::Polled { .. }))
    }

    /// Tries the watch of the kuberc it polls again, and reads the file
    /// where it still cannot start.
    fn poll(&self) {
        let mut followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(followed) = followed.as_mut() else {
            return;
        };
        let Following::Polled {
            follower,
            publisher,
            failures,
        } = &mut followed.following
        else {
            return;
        };
        match self.start_watch(&followed.location, publisher.clone()) {
            Ok(watch) => {
                let file = followed
                    .location
                    .file()
                    .map(|file| file.display().to_string());
                match failures.ended() {
                    Some(count) => tracing::info!(
                        path = file,
                        count,
                        "the kuberc is watched again, after more failures"
                    ),
                    None => tracing::info!(path = file, "the kuberc is watched again"),
                }
                followed.following = Following::Watched { _watch: watch };
            }
            Err(_) => {
                failures.failed();
                follower.read(|next| publisher.publish(next));
            }
        }
    }
}

/// Publishes the policies of one follow of the kuberc, until another
/// follow starts.
#[derive(Clone)]
struct Publisher {
    policy: watch::Sender<Option<Arc<Policy>>>,
    current: Arc<AtomicU64>,
    generation: u64,
    told: Arc<Mutex<Option<IpcError>>>,
}

impl Publisher {
    fn publish(&self, next: Policy) {
        // Under the channel's write lock, which the successor's publish
        // takes too, so the two cannot interleave.
        self.policy.send_if_modified(|held| {
            if self.current.load(atomic::Ordering::Acquire) != self.generation {
                return false;
            }
            tell(&self.told, &next);
            if held.as_deref() == Some(&next) {
                return false;
            }
            *held = Some(Arc::new(next));
            true
        });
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

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use tokio::time::Instant;

    use super::*;

    static TRIES: AtomicUsize = AtomicUsize::new(0);
    static REFUSES: AtomicBool = AtomicBool::new(true);

    fn refusing(
        location: &Location,
        publisher: Publisher,
        on_panic: Box<dyn FnOnce() + Send>,
    ) -> Result<Option<Watch>, files::Error> {
        TRIES.fetch_add(1, Ordering::SeqCst);
        if REFUSES.load(Ordering::SeqCst) {
            return Err(files::Error::generic("refused"));
        }
        kuberc::follow(location, move |next| publisher.publish(next), on_panic)
    }

    #[tokio::test(start_paused = true)]
    async fn a_kuberc_whose_watch_cannot_start_is_read_and_its_watch_tried_every_2_s() {
        let logged = twigo_log::capture();
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".kube").join("kuberc");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let write = |policy: &str| {
            std::fs::write(
                &file,
                format!(
                    "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ncredentialPluginPolicy: {policy}\n"
                ),
            )
            .unwrap();
        };
        write("DenyAll");
        let kuberc = Arc::new(Kuberc {
            start: refusing,
            ..Kuberc::new(twigo_panic::reports().0)
        });
        let (_shell, shell) = watch::channel(Some(Arc::new(ShellEnv::from_iter([(
            OsString::from("HOME"),
            home.path().as_os_str().to_owned(),
        )]))));
        let duty = tokio::spawn({
            let kuberc = Arc::clone(&kuberc);
            async move { kuberc.follow_shell(shell, || {}).await }
        });
        let mut policy = kuberc.subscribe();
        let next = async |policy: &mut watch::Receiver<Option<Arc<Policy>>>| {
            tokio::time::timeout(Duration::from_secs(10), policy.changed())
                .await
                .expect("a change reaches the policy")
                .unwrap();
            policy.borrow_and_update().clone().unwrap()
        };
        assert!(matches!(*next(&mut policy).await, Policy::DenyAll { .. }));

        let written = Instant::now();
        write("AllowAll");
        assert_eq!(*next(&mut policy).await, Policy::AllowAll);
        assert_eq!(written.elapsed(), 2 * POLL);

        let written = Instant::now();
        write("DenyAll");
        assert!(matches!(*next(&mut policy).await, Policy::DenyAll { .. }));
        assert_eq!(written.elapsed(), POLL);
        assert_eq!(TRIES.load(Ordering::SeqCst), 4);

        REFUSES.store(false, Ordering::SeqCst);
        tokio::time::sleep(POLL + Duration::from_millis(1)).await;
        assert!(!kuberc.polled());
        tokio::time::sleep(10 * POLL).await;
        assert_eq!(TRIES.load(Ordering::SeqCst), 5);

        let lines = logged.lines();
        let said = |message: &str| {
            lines
                .iter()
                .filter(|line| line["fields"]["message"] == message)
                .count()
        };
        assert_eq!(
            said("could not watch the kuberc, so Twigo reads it every 2 s until it can"),
            1
        );
        assert_eq!(said("the kuberc is watched again, after more failures"), 1);
        duty.abort();
    }
}
