//! The policy of the kuberc that kubectl in the login shell reads, which
//! decides which exec plugins may run (ARCHITECTURE 6.2), and its problem.

use std::future::pending;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, Interval, MissedTickBehavior};
use twigo_env::ShellEnv;
use twigo_ipc::{ErrorCode, IpcError};
use twigo_kube::files::{self, Read, Watch};
use twigo_kube::kuberc::{self, Follower, Loaded, Location, Policy, Unusable};
use twigo_log::{Repeats, problems};
use twigo_panic::Reporter;

/// How often the duty reads the kuberc, whether its watch runs or not, and
/// tries the watch again where it does not.
const TICK: Duration = Duration::from_secs(2);
/// How long a read may take before the kuberc counts as one that cannot be
/// used, until it answers.
const ANSWER: Duration = Duration::from_secs(5);

/// Tells the duty of a change the watch saw, and whether the watch sees the
/// file's directory.
type Changed = Box<dyn Fn(bool) + Send>;

/// A watch, and the files it could not see as it started, each with why.
type Started = Result<(Watch, Vec<(PathBuf, String)>), files::Error>;

/// Starts the watch of a kuberc's file: [`Watch::start`], but for the tests
/// of a watch that cannot start, does not see the file or tells nothing.
type Start = Arc<dyn Fn(&Path, Changed, Box<dyn FnOnce() + Send>) -> Started + Send + Sync>;

pub(crate) struct Kuberc {
    /// None until the login shell's environment is known and a policy has
    /// been taken: the file's, or AllowAll where kuberc is off.
    policy: watch::Sender<Option<Arc<Policy>>>,
    /// Woken by the watch at each change it sees.
    changed: Arc<Notify>,
    /// Woken once the watch's thread has panicked.
    ended: Notify,
    /// The problem last told, so that it logs each change once.
    told: Mutex<Option<IpcError>>,
    reporter: Reporter,
    start: Start,
}

/// Where the duty follows the file, and how.
struct Followed {
    location: Location,
    /// None where kuberc is off, which has no file.
    file: Option<File>,
}

/// The follow of the kuberc's file.
struct File {
    follower: Follower,
    /// Its watch, which sees the file's directory while the flag holds, as
    /// its thread sets it at each change; none where the last try failed.
    watch: Option<(Watch, Arc<AtomicBool>)>,
    /// The tries to start the watch that failed since one last started.
    failures: Option<Repeats>,
    /// The read that is out, on the blocking pool, since its file system may
    /// never answer.
    out: Option<BoxFuture<'static, Answer>>,
    /// When the read that is out has taken too long, or, while none is, when
    /// the next begins, to take a looser read the follower found.
    wake: Option<Instant>,
}

struct Answer {
    /// The watch the read started first, where one was due.
    watch: Option<(Started, Arc<AtomicBool>)>,
    loaded: Loaded,
}

impl Kuberc {
    pub(crate) fn new(reporter: Reporter) -> Self {
        Self {
            policy: watch::Sender::new(None),
            changed: Arc::default(),
            ended: Notify::new(),
            told: Mutex::default(),
            reporter,
            start: Arc::new(|file, changed, on_panic| {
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

    /// Has the duty start the watch again, as after its thread panicked.
    pub(crate) fn restart(&self) {
        self.ended.notify_one();
    }

    /// Follows the kuberc where the login shell's environment says it is,
    /// and calls `enforce` at each change of its policy or of the shell:
    /// reads the file at each change its watch sees and at a tick every 2 s,
    /// whether the watch runs or not, and at the tick tries the watch again
    /// where it does not. A read that does not answer holds up nothing but
    /// the next read of its place.
    pub(crate) async fn follow_shell(
        &self,
        mut shell: watch::Receiver<Option<Arc<ShellEnv>>>,
        enforce: impl Fn(),
    ) {
        let mut policy = self.subscribe();
        let mut tick = tokio::time::interval_at(Instant::now() + TICK, TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut followed = None;
        loop {
            let env = shell.borrow_and_update().clone();
            if let Some(env) = env {
                self.follow(&mut followed, Location::of(&env));
            }
            policy.borrow_and_update();
            enforce();
            loop {
                let file = followed
                    .as_mut()
                    .and_then(|followed| followed.file.as_mut());
                tokio::select! {
                    changed = shell.changed() => match changed {
                        Ok(()) => break,
                        Err(_) => return,
                    },
                    changed = policy.changed() => match changed {
                        Ok(()) => break,
                        Err(_) => return,
                    },
                    () = self.turn(file, &mut tick) => {}
                }
            }
        }
    }

    /// Follows the kuberc at `location`, unless it does already, and drops
    /// the follow of the old place with the read that is out there.
    fn follow(&self, followed: &mut Option<Followed>, location: Location) {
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
                let mut file = File {
                    follower,
                    watch: None,
                    failures: None,
                    out: None,
                    wake: None,
                };
                self.read(&mut file, true);
                Some(file)
            }
            None => {
                self.publish(Policy::AllowAll);
                None
            }
        };
        *followed = Some(Followed { location, file });
    }

    /// Waits for what the follow of `file` does next, and does it.
    async fn turn(&self, file: Option<&mut File>, tick: &mut Interval) {
        let Some(file) = file else {
            return pending().await;
        };
        let wake = file.wake;
        let wake = async move {
            match wake {
                Some(wake) => tokio::time::sleep_until(wake).await,
                None => pending().await,
            }
        };
        if let Some(out) = &mut file.out {
            tokio::select! {
                biased;
                answer = out => self.answered(file, answer),
                _ = tick.tick() => {}
                () = wake => {
                    file.wake = None;
                    self.publish(Policy::Unreadable {
                        file: file.follower.file().to_owned(),
                        error: Unusable::Unanswered(ANSWER),
                    });
                }
            }
        } else {
            tokio::select! {
                () = self.ended.notified() => self.read(file, true),
                () = self.changed.notified() => self.read(file, false),
                _ = tick.tick() => self.read(file, !file.sees()),
                () = wake => self.read(file, false),
            }
        }
    }

    /// Begins a read of `file`, which first starts its watch anew where
    /// `watch` says so.
    fn read(&self, file: &mut File, watch: bool) {
        let path = file.follower.file().to_owned();
        let start = watch.then(|| {
            file.watch = None;
            let sees = Arc::new(AtomicBool::new(true));
            let changed: Changed = {
                let (sees, changed) = (Arc::clone(&sees), Arc::clone(&self.changed));
                Box::new(move |seen| {
                    sees.store(seen, Ordering::Release);
                    changed.notify_one();
                })
            };
            (
                Arc::clone(&self.start),
                changed,
                self.reporter.clone(),
                sees,
            )
        });
        let read = twigo_panic::blocking(move || {
            let watch = start.map(|(start, changed, reporter, sees)| {
                let on_panic = Box::new(move || reporter.panicked("kuberc watch"));
                (start(&path, changed, on_panic), sees)
            });
            let loaded = Loaded::read(&path);
            Answer { watch, loaded }
        });
        file.out = Some(read.boxed());
        file.wake = Some(Instant::now() + ANSWER);
    }

    fn answered(&self, file: &mut File, answer: Answer) {
        file.out = None;
        if let Some((started, sees)) = answer.watch {
            file.watched(started, sees);
        }
        let in_force = self.current();
        file.wake = match file.follower.read(answer.loaded, in_force.as_deref()) {
            kuberc::Read::Taken(policy) => {
                self.publish(policy);
                None
            }
            kuberc::Read::Again(again) => Some(again),
        };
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
    fn sees(&self) -> bool {
        self.watch
            .as_ref()
            .is_some_and(|(_, sees)| sees.load(Ordering::Acquire))
    }

    /// Keeps the watch a try `started`, unless it does not see the file, and
    /// logs a change: the first try that fails at warn, and how many more
    /// failed once one starts.
    fn watched(&mut self, started: Started, sees: Arc<AtomicBool>) {
        let path = self.follower.file().display();
        let why = match started {
            Ok((watch, unseen)) => match unseen.into_iter().next() {
                None => {
                    if let Some(mut failures) = self.failures.take() {
                        match failures.ended() {
                            Some(count) => tracing::info!(
                                %path,
                                count,
                                "the kuberc is watched again, after more failures"
                            ),
                            None => tracing::info!(%path, "the kuberc is watched again"),
                        }
                    }
                    self.watch = Some((watch, sees));
                    return;
                }
                Some((_, why)) => why,
            },
            Err(error) => error.set_paths(Vec::new()).to_string(),
        };
        if self.failures.get_or_insert_default().failed() {
            tracing::warn!(%path, why, "could not watch the kuberc, so Twigo sees a change to it only at its read every 2 s");
        }
    }

    /// Ends the follow, and logs how many more tries to start its watch
    /// failed where none started since the first.
    fn end(self) {
        if let Some(count) = self.failures.and_then(|mut failures| failures.ended()) {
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
    use std::io::Write as _;
    use std::process::Command;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    use super::*;

    /// How the fake's watch starts.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Starts {
        Refused,
        /// Refused, once a read of the file has answered.
        Hung,
        /// Without the file's directory.
        Blind,
        /// Seeing the file, though it tells of a change only when a test
        /// says.
        Running,
        /// As the app's does.
        Real,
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
        ) -> Started {
            self.tries.fetch_add(1, Ordering::SeqCst);
            let starts = *self.starts.lock().unwrap();
            if starts == Starts::Real {
                return (Kuberc::new(twigo_panic::reports().0).start)(file, changed, on_panic);
            }
            if starts == Starts::Hung {
                let _ = std::fs::read(file);
            }
            if matches!(starts, Starts::Refused | Starts::Hung) {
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
            if let Some(policy) = policy {
                write(home.path(), policy);
            }
            Self::at(home, starts)
        }

        fn at(home: tempfile::TempDir, starts: Starts) -> Self {
            let fake = Arc::new(Fake {
                tries: AtomicUsize::new(0),
                starts: Mutex::new(starts),
                changed: Mutex::default(),
            });
            let kuberc = Arc::new(Kuberc {
                start: Arc::new({
                    let fake = Arc::clone(&fake);
                    move |file, changed, on_panic| fake.start(file, changed, on_panic)
                }),
                ..Kuberc::new(twigo_panic::reports().0)
            });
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
    }

    impl Drop for Duty {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    /// A FIFO in the kuberc's place, whose read answers once the test or the
    /// drop says, or after ten seconds, so that a test it holds up fails.
    struct Hung {
        fifo: PathBuf,
        _ends: mpsc::Sender<()>,
    }

    impl Hung {
        fn at(home: &Path) -> Self {
            let kube = home.join(".kube");
            std::fs::create_dir_all(&kube).unwrap();
            let (fifo, linked) = (kube.join("fifo"), kube.join("linked"));
            assert!(
                Command::new("mkfifo")
                    .arg(&fifo)
                    .status()
                    .unwrap()
                    .success()
            );
            std::fs::hard_link(&fifo, &linked).unwrap();
            std::fs::rename(linked, kube.join("kuberc")).unwrap();
            let (ends, ended) = mpsc::channel();
            let held = fifo.clone();
            std::thread::spawn(move || {
                let waited = ended.recv_timeout(Duration::from_secs(10));
                if waited == Err(mpsc::RecvTimeoutError::Timeout) {
                    clear(&held);
                }
            });
            Self { fifo, _ends: ends }
        }

        fn answer(&self, text: &str) {
            answer(&self.fifo, text);
        }
    }

    impl Drop for Hung {
        fn drop(&mut self) {
            clear(&self.fifo);
        }
    }

    fn clear(fifo: &Path) {
        let _ = std::fs::remove_file(fifo.with_file_name("kuberc"));
        answer(fifo, "");
    }

    fn answer(fifo: &Path, text: &str) {
        let mut opened = std::fs::File::options()
            .read(true)
            .write(true)
            .open(fifo)
            .unwrap();
        opened.write_all(text.as_bytes()).unwrap();
    }

    async fn pass(time: Duration) {
        ready().await;
        for _ in 0..time.as_millis() / BEAT.as_millis() {
            tokio::time::advance(BEAT).await;
            ready().await;
        }
    }

    async fn ready() {
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
    }

    fn preference(policy: &str) -> String {
        format!(
            "apiVersion: kubectl.config.k8s.io/v1beta1\nkind: Preference\ncredentialPluginPolicy: {policy}\n"
        )
    }

    fn write(home: &Path, policy: &str) {
        let kube = home.join(".kube");
        std::fs::create_dir_all(&kube).unwrap();
        std::fs::write(kube.join("new"), preference(policy)).unwrap();
        std::fs::rename(kube.join("new"), kube.join("kuberc")).unwrap();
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
    const BEAT: Duration = Duration::from_millis(100);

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

        duty.fake.starts(Starts::Running);
        tokio::time::sleep(10 * TICK).await;
        assert_eq!(duty.fake.tries(), 5);

        duty.fake.tell(false);
        tokio::time::sleep(10 * TICK).await;
        assert_eq!(duty.fake.tries(), 6);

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
        duty.kuberc.restart();
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(duty.fake.tries(), 2);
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
    async fn a_read_that_hangs_denies_after_5_s_and_holds_up_no_timer_and_no_move() {
        let mut duty = Duty::start(Starts::Running, Some("AllowAll"));
        assert_eq!(*duty.next().await, Policy::AllowAll);
        let beats = Arc::new(AtomicUsize::new(0));
        let beating = tokio::spawn({
            let beats = Arc::clone(&beats);
            async move {
                loop {
                    tokio::time::sleep(BEAT).await;
                    beats.fetch_add(1, Ordering::SeqCst);
                }
            }
        });

        let hung = Hung::at(duty.home.path());
        let began = Instant::now();
        duty.fake.tell(true);
        pass(ANSWER - BEAT).await;
        assert!(!duty.policy.has_changed().unwrap());
        assert_eq!(beats.load(Ordering::SeqCst), 49);
        pass(BEAT).await;
        assert!(matches!(
            *duty.next().await,
            Policy::Unreadable {
                error: Unusable::Unanswered(ANSWER),
                ..
            }
        ));
        assert_eq!(began.elapsed(), ANSWER);

        let denied = tempfile::tempdir().unwrap();
        write(denied.path(), "DenyAll");
        duty.shell.send_replace(Some(at(denied.path())));
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));
        assert_eq!(began.elapsed(), ANSWER);

        beating.abort();
        hung.answer(&preference("Deny"));
        tokio::time::sleep(10 * TICK).await;
        assert!(
            !duty.policy.has_changed().unwrap(),
            "the old place's answer is dropped"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_that_hangs_denies_after_5_s_is_tried_once_and_its_answer_waits_as_any() {
        let logged = twigo_log::capture();
        let home = tempfile::tempdir().unwrap();
        let hung = Hung::at(home.path());
        let (mut duty, hung) = (Duty::at(home, Starts::Hung), hung);
        pass(ANSWER + 2 * TICK).await;
        assert!(matches!(
            *duty.next().await,
            Policy::Unreadable {
                error: Unusable::Unanswered(ANSWER),
                ..
            }
        ));
        assert_eq!(duty.fake.tries(), 1);
        let told = said(
            &logged.lines(),
            "Twigo runs no credential plugin while the kuberc cannot be used",
        );
        assert_eq!(told.len(), 1);
        assert_eq!(told[0]["error"], "a read of it has not answered in 5 s");

        duty.write("AllowAll");
        let answered = Instant::now();
        hung.answer("");
        assert_eq!(*duty.next().await, Policy::AllowAll);
        assert_eq!(answered.elapsed(), SETTLE);
    }

    #[tokio::test(start_paused = true)]
    async fn a_restart_returns_while_a_read_is_out_and_starts_the_watch_after_it() {
        let mut duty = Duty::start(Starts::Running, Some("AllowAll"));
        assert_eq!(*duty.next().await, Policy::AllowAll);
        let hung = Hung::at(duty.home.path());
        duty.fake.tell(true);
        pass(BEAT).await;

        let restarted = Instant::now();
        duty.kuberc.restart();
        pass(BEAT).await;
        assert_eq!(duty.fake.tries(), 1);
        duty.write("DenyAll");
        hung.answer("");
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));
        assert_eq!(restarted.elapsed(), BEAT);
        assert_eq!(duty.fake.tries(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_the_real_watch_sees_reaches_the_policy_before_the_next_tick() {
        let mut duty = Duty::start(Starts::Real, Some("AllowAll"));
        assert_eq!(*duty.next().await, Policy::AllowAll);

        let (seen, unseen) = mpsc::channel::<()>();
        let stopped_clock =
            tokio::task::spawn_blocking(move || unseen.recv_timeout(Duration::from_secs(10)));
        let written = Instant::now();
        duty.write("DenyAll");
        assert!(matches!(*duty.next().await, Policy::DenyAll { .. }));
        assert_eq!(written.elapsed(), Duration::ZERO);
        drop(seen);
        stopped_clock.await.unwrap().unwrap_err();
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
