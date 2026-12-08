//! The policy of the kuberc that kubectl in the login shell reads, which
//! decides which exec plugins may run (ARCHITECTURE 6.2), and its problem.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, watch};
use tokio::time::{Instant, MissedTickBehavior};
use twigo_env::ShellEnv;
use twigo_ipc::{ErrorCode, IpcError};
use twigo_kube::files::{self, Read, Watch};
use twigo_kube::kuberc::{self, Follower, Loaded, Location, Policy};
use twigo_log::{Repeats, problems};
use twigo_panic::Reporter;

/// How often the duty reads the kuberc, whether its watch runs or not, and
/// tries the watch again where it does not.
const TICK: Duration = Duration::from_secs(2);

/// Tells the duty of a change the watch saw, and whether the watch sees the
/// file's directory.
type Changed = Box<dyn Fn(bool) + Send>;

/// Starts the watch of a kuberc's file: [`Watch::start`], but for the tests
/// of a watch that cannot start, does not see the file or tells nothing.
type Start = Box<
    dyn Fn(
            &Path,
            Changed,
            Box<dyn FnOnce() + Send>,
        ) -> Result<(Watch, Vec<(PathBuf, String)>), files::Error>
        + Send
        + Sync,
>;

pub(crate) struct Kuberc {
    /// None until the login shell's environment is known and a policy has
    /// been taken: the file's, or AllowAll where kuberc is off.
    policy: watch::Sender<Option<Arc<Policy>>>,
    followed: Mutex<Option<Followed>>,
    /// Woken by the watch at each change it sees.
    changed: Arc<Notify>,
    /// The problem last told, so that it logs each change once.
    told: Mutex<Option<IpcError>>,
    reporter: Reporter,
    start: Start,
}

/// Where it follows the file, and how.
struct Followed {
    location: Location,
    /// None where kuberc is off, which has no file.
    file: Option<File>,
}

/// The follow of the kuberc's file.
struct File {
    follower: Follower,
    /// When the follower reads again, to take a looser read it found.
    again: Option<Instant>,
    watching: Watching,
}

enum Watching {
    /// Its watch, which sees the file's directory while `sees` holds, as
    /// its thread sets it at each change.
    Sees {
        _watch: Watch,
        sees: Arc<AtomicBool>,
    },
    /// No watch: it could not start, or did not see the file's directory,
    /// at each of these tries.
    Fails(Repeats),
}

impl Watching {
    fn sees(&self) -> bool {
        matches!(self, Self::Sees { sees, .. } if sees.load(Ordering::Acquire))
    }
}

impl Kuberc {
    pub(crate) fn new(reporter: Reporter) -> Self {
        Self {
            policy: watch::Sender::new(None),
            followed: Mutex::default(),
            changed: Arc::default(),
            told: Mutex::default(),
            reporter,
            start: Box::new(|file, changed, on_panic| {
                Watch::start(
                    "kuberc watch",
                    vec![file.to_owned()],
                    move |reading| {
                        changed(reading.unseen.is_empty());
                        Read::Taken
                    },
                    on_panic,
                )
            }),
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
    /// and calls `enforce` at each change of its policy or of the shell:
    /// reads the file at each change its watch sees and at a tick every 2 s,
    /// whether the watch runs or not, and at the tick tries the watch again
    /// where it does not.
    pub(crate) async fn follow_shell(
        &self,
        mut shell: watch::Receiver<Option<Arc<ShellEnv>>>,
        enforce: impl Fn(),
    ) {
        let mut policy = self.subscribe();
        let mut tick = tokio::time::interval_at(Instant::now() + TICK, TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let env = shell.borrow_and_update().clone();
            if let Some(env) = env {
                self.follow(Location::of(&env));
            }
            policy.borrow_and_update();
            enforce();
            loop {
                let again = self.again();
                let read_again = async {
                    match again {
                        Some(again) => tokio::time::sleep_until(again).await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    changed = shell.changed() => match changed {
                        Ok(()) => break,
                        Err(_) => return,
                    },
                    changed = policy.changed() => match changed {
                        Ok(()) => break,
                        Err(_) => return,
                    },
                    () = self.changed.notified() => self.read(false),
                    _ = tick.tick() => self.read(true),
                    () = read_again => self.read(false),
                }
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
        if let Some(Followed {
            file: Some(ended), ..
        }) = followed.take()
        {
            ended.end();
        }
        let file = match Follower::of(&location) {
            Some(follower) => {
                let watching = self.watching(follower.file(), None);
                let mut file = File {
                    follower,
                    again: None,
                    watching,
                };
                self.read_file(&mut file);
                Some(file)
            }
            None => {
                self.publish(Policy::AllowAll);
                None
            }
        };
        *followed = Some(Followed { location, file });
    }

    /// Starts the watch of the kuberc it follows again, as after its thread
    /// panicked, and says whether it follows one.
    pub(crate) fn restart(&self) -> bool {
        let mut followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(followed) = followed.as_mut() else {
            return false;
        };
        if let Some(file) = &mut followed.file {
            self.rewatch(file);
        }
        true
    }

    /// When the follower reads again, to take a looser read it found.
    fn again(&self) -> Option<Instant> {
        let followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        followed.as_ref()?.file.as_ref()?.again
    }

    /// Reads the file it follows, at a tick after it tries the watch again
    /// where it does not see the file.
    fn read(&self, tick: bool) {
        let mut followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(file) = followed
            .as_mut()
            .and_then(|followed| followed.file.as_mut())
        else {
            return;
        };
        if tick && !file.watching.sees() {
            self.rewatch(file);
        }
        self.read_file(file);
    }

    fn read_file(&self, file: &mut File) {
        let loaded = Loaded::read(file.follower.file());
        let in_force = self.current();
        file.again = match file.follower.read(loaded, in_force.as_deref()) {
            kuberc::Read::Taken(policy) => {
                self.publish(policy);
                None
            }
            kuberc::Read::Again(again) => Some(again),
        };
    }

    /// Starts the watch of `file` anew, in place of one that ended, does not
    /// see the file or could not start.
    fn rewatch(&self, file: &mut File) {
        let failures =
            match std::mem::replace(&mut file.watching, Watching::Fails(Repeats::default())) {
                Watching::Sees { .. } => None,
                Watching::Fails(failures) => Some(failures),
            };
        file.watching = self.watching(file.follower.file(), failures);
    }

    /// Starts the watch of `file`, after the tries that `failures` counts,
    /// and logs a change: the first try that fails at warn, and how many
    /// more failed once one starts.
    fn watching(&self, file: &Path, failures: Option<Repeats>) -> Watching {
        let sees = Arc::new(AtomicBool::new(true));
        let changed: Changed = {
            let (sees, changed) = (Arc::clone(&sees), Arc::clone(&self.changed));
            Box::new(move |seen| {
                sees.store(seen, Ordering::Release);
                changed.notify_one();
            })
        };
        let reporter = self.reporter.clone();
        let started = (self.start)(
            file,
            changed,
            Box::new(move || reporter.panicked("kuberc watch")),
        );
        let why = match started {
            Ok((watch, unseen)) => match unseen.into_iter().next() {
                None => {
                    if let Some(mut failures) = failures {
                        match failures.ended() {
                            Some(count) => tracing::info!(
                                path = %file.display(),
                                count,
                                "the kuberc is watched again, after more failures"
                            ),
                            None => {
                                tracing::info!(path = %file.display(), "the kuberc is watched again");
                            }
                        }
                    }
                    return Watching::Sees {
                        _watch: watch,
                        sees,
                    };
                }
                Some((_, why)) => why,
            },
            Err(error) => error.set_paths(Vec::new()).to_string(),
        };
        let mut failures = failures.unwrap_or_default();
        if failures.failed() {
            tracing::warn!(path = %file.display(), why, "could not watch the kuberc, so Twigo sees a change to it only at its read every 2 s");
        }
        Watching::Fails(failures)
    }

    fn publish(&self, next: Policy) {
        tell(&self.told, &next);
        self.policy.send_if_modified(|held| {
            if held.as_deref() == Some(&next) {
                return false;
            }
            *held = Some(Arc::new(next));
            true
        });
    }
}

impl File {
    /// Ends the follow, and logs how many more tries to start its watch
    /// failed where none started since the first.
    fn end(self) {
        if let Watching::Fails(mut failures) = self.watching
            && let Some(count) = failures.ended()
        {
            tracing::info!(
                path = %self.follower.file().display(),
                count,
                "the kuberc is no longer followed, after more failures to watch it"
            );
        }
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
    use std::sync::atomic::AtomicUsize;

    use super::*;

    /// How the fake's watch starts.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Starts {
        Refused,
        /// Without the file's directory.
        Blind,
        /// Seeing the file, though it tells of a change only when a test
        /// says.
        Running,
    }

    struct Fake {
        tries: AtomicUsize,
        starts: Mutex<Starts>,
        changed: Mutex<Option<Changed>>,
    }

    impl Fake {
        fn start(
            &self,
            file: &Path,
            changed: Changed,
            on_panic: Box<dyn FnOnce() + Send>,
        ) -> Result<(Watch, Vec<(PathBuf, String)>), files::Error> {
            self.tries.fetch_add(1, Ordering::SeqCst);
            let starts = *self.starts.lock().unwrap();
            if starts == Starts::Refused {
                return Err(files::Error::generic("refused"));
            }
            let (watch, _) = Watch::start(
                "kuberc watch",
                vec![file.to_owned()],
                |_| Read::Taken,
                on_panic,
            )?;
            *self.changed.lock().unwrap() = Some(changed);
            match starts {
                Starts::Blind => Ok((watch, vec![(file.to_owned(), "refused".to_owned())])),
                _ => Ok((watch, Vec::new())),
            }
        }

        fn starts(&self, starts: Starts) {
            *self.starts.lock().unwrap() = starts;
        }

        fn tries(&self) -> usize {
            self.tries.load(Ordering::SeqCst)
        }

        fn tell(&self, sees: bool) {
            (self.changed.lock().unwrap().as_ref().unwrap())(sees);
        }
    }

    struct Duty {
        home: tempfile::TempDir,
        fake: Arc<Fake>,
        kuberc: Arc<Kuberc>,
        shell: watch::Sender<Option<Arc<ShellEnv>>>,
        policy: watch::Receiver<Option<Arc<Policy>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Duty {
        fn start(starts: Starts, policy: Option<&str>) -> Self {
            let home = tempfile::tempdir().unwrap();
            let fake = Arc::new(Fake {
                tries: AtomicUsize::new(0),
                starts: Mutex::new(starts),
                changed: Mutex::default(),
            });
            let kuberc = Arc::new(Kuberc {
                start: Box::new({
                    let fake = Arc::clone(&fake);
                    move |file, changed, on_panic| fake.start(file, changed, on_panic)
                }),
                ..Kuberc::new(twigo_panic::reports().0)
            });
            if let Some(policy) = policy {
                write(home.path(), policy);
            }
            let (shell, followed) = watch::channel(Some(at(home.path())));
            let policy = kuberc.subscribe();
            let task = tokio::spawn({
                let kuberc = Arc::clone(&kuberc);
                async move { kuberc.follow_shell(followed, || {}).await }
            });
            Self {
                home,
                fake,
                kuberc,
                shell,
                policy,
                task,
            }
        }

        fn write(&self, policy: &str) {
            write(self.home.path(), policy);
        }

        async fn next(&mut self) -> Arc<Policy> {
            tokio::time::timeout(Duration::from_secs(60), self.policy.changed())
                .await
                .expect("a change reaches the policy")
                .unwrap();
            self.policy.borrow_and_update().clone().unwrap()
        }

        fn watched(&self) -> bool {
            let followed = self.kuberc.followed.lock().unwrap();
            followed
                .as_ref()
                .and_then(|followed| followed.file.as_ref())
                .is_some_and(|file| file.watching.sees())
        }
    }

    impl Drop for Duty {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    fn write(home: &Path, policy: &str) {
        let file = home.join(".kube").join("kuberc");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            file,
            format!(
                "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ncredentialPluginPolicy: {policy}\n"
            ),
        )
        .unwrap();
    }

    fn at(home: &Path) -> Arc<ShellEnv> {
        Arc::new(ShellEnv::from_iter([(
            OsString::from("HOME"),
            home.as_os_str().to_owned(),
        )]))
    }

    fn said(lines: &[serde_json::Value], message: &str) -> Vec<serde_json::Value> {
        lines
            .iter()
            .filter(|line| line["fields"]["message"] == message)
            .map(|line| line["fields"].clone())
            .collect()
    }

    const SETTLE: Duration = Duration::from_millis(200);

    #[tokio::test(start_paused = true)]
    async fn a_kuberc_whose_watch_cannot_start_is_read_and_its_watch_tried_every_2_s() {
        let logged = twigo_log::capture();
        let mut duty = Duty::start(Starts::Refused, Some("DenyAll"));
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));

        let written = Instant::now();
        duty.write("AllowAll");
        assert_eq!(*duty.next().await, Policy::AllowAll);
        assert_eq!(written.elapsed(), TICK + SETTLE);

        let written = Instant::now();
        duty.write("DenyAll");
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));
        assert_eq!(written.elapsed(), TICK - SETTLE);
        assert_eq!(duty.fake.tries(), 3);

        duty.fake.starts(Starts::Blind);
        tokio::time::sleep(TICK + Duration::from_millis(1)).await;
        assert_eq!(duty.fake.tries(), 4);
        assert!(!duty.watched());

        duty.fake.starts(Starts::Running);
        tokio::time::sleep(TICK).await;
        assert!(duty.watched());
        tokio::time::sleep(10 * TICK).await;
        assert_eq!(duty.fake.tries(), 5);

        duty.fake.tell(false);
        tokio::time::sleep(TICK).await;
        assert_eq!(duty.fake.tries(), 6);
        assert!(duty.watched());

        let lines = logged.lines();
        let warned = said(
            &lines,
            "could not watch the kuberc, so Twigo sees a change to it only at its read every 2 s",
        );
        assert_eq!(warned.len(), 1);
        assert_eq!(warned[0]["why"], "refused");
        let watched = said(&lines, "the kuberc is watched again, after more failures");
        assert_eq!(watched.len(), 1);
        assert_eq!(watched[0]["count"], 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_restart_whose_watch_cannot_start_still_sees_a_later_change_within_a_tick() {
        let mut duty = Duty::start(Starts::Running, Some("AllowAll"));
        assert_eq!(*duty.next().await, Policy::AllowAll);

        duty.fake.starts(Starts::Refused);
        assert!(duty.kuberc.restart());
        assert!(!duty.watched());
        let written = Instant::now();
        duty.write("DenyAll");
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));
        assert!(written.elapsed() <= TICK, "{:?}", written.elapsed());
    }

    #[tokio::test(start_paused = true)]
    async fn a_watch_that_tells_of_no_change_still_lets_one_reach_the_policy_within_a_tick() {
        let mut duty = Duty::start(Starts::Running, Some("AllowAll"));
        assert_eq!(*duty.next().await, Policy::AllowAll);

        let written = Instant::now();
        duty.write("DenyAll");
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));
        assert!(written.elapsed() <= TICK, "{:?}", written.elapsed());
        assert_eq!(duty.fake.tries(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_the_watch_tells_of_is_read_at_once() {
        let mut duty = Duty::start(Starts::Running, Some("AllowAll"));
        assert_eq!(*duty.next().await, Policy::AllowAll);

        let written = Instant::now();
        duty.write("DenyAll");
        duty.fake.tell(true);
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));
        assert_eq!(written.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn with_no_kuberc_the_first_plugin_does_not_wait_for_a_tick() {
        let started = Instant::now();
        let mut duty = Duty::start(Starts::Running, None);
        assert_eq!(*duty.next().await, Policy::AllowAll);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_kuberc_the_shell_moves_is_read_against_the_policy_in_force() {
        let mut duty = Duty::start(Starts::Running, None);
        assert_eq!(*duty.next().await, Policy::AllowAll);
        let (listed, denied) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let file = listed.path().join(".kube").join("kuberc");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ncredentialPluginPolicy: Allowlist\ncredentialPluginAllowlist: [{command: aws}]\n",
        )
        .unwrap();
        let allowlist = Policy::Allowlist {
            file,
            commands: vec!["aws".to_owned()],
        };

        let moved = Instant::now();
        duty.shell.send_replace(Some(at(listed.path())));
        assert_eq!(*duty.next().await, allowlist);
        assert_eq!(moved.elapsed(), Duration::ZERO, "tighter than AllowAll");

        write(denied.path(), "DenyAll");
        duty.shell.send_replace(Some(at(denied.path())));
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));
        let moved = Instant::now();
        duty.shell.send_replace(Some(at(listed.path())));
        tokio::time::sleep(SETTLE - Duration::from_millis(1)).await;
        assert!(matches!(
            *duty.policy.borrow_and_update().clone().unwrap(),
            Policy::DenyAll { .. }
        ));
        assert_eq!(*duty.next().await, allowlist);
        assert_eq!(moved.elapsed(), SETTLE, "looser than DenyAll");
    }

    #[tokio::test(start_paused = true)]
    async fn kuberc_off_allows_every_plugin_at_once_and_watches_nothing() {
        let mut duty = Duty::start(Starts::Running, Some("DenyAll"));
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));

        let moved = Instant::now();
        duty.shell.send_replace(Some(Arc::new(ShellEnv::from_iter([(
            OsString::from("KUBERC"),
            OsString::from("off"),
        )]))));
        assert_eq!(*duty.next().await, Policy::AllowAll);
        assert_eq!(moved.elapsed(), Duration::ZERO);
        tokio::time::sleep(10 * TICK).await;
        assert_eq!(duty.fake.tries(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_follow_that_ends_while_its_watch_cannot_start_logs_how_many_tries_failed() {
        let logged = twigo_log::capture();
        let mut duty = Duty::start(Starts::Refused, Some("DenyAll"));
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));
        tokio::time::sleep(2 * TICK + Duration::from_millis(1)).await;
        assert_eq!(duty.fake.tries(), 3);

        let other = tempfile::tempdir().unwrap();
        duty.shell.send_replace(Some(at(other.path())));
        duty.next().await;
        let ended = said(
            &logged.lines(),
            "the kuberc is no longer followed, after more failures to watch it",
        );
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0]["count"], 2);
    }
}
