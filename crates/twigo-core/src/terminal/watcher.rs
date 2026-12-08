//! Follows a terminal's file for entries to offer: kubectl, aws and gcloud
//! write in place, az replaces the file by a rename, gcloud may rename it to
//! a backup and write a new one, and kubectl creates and removes
//! `<file>.lock` beside it, which `twigo_kube::files` follows. A read that
//! does not parse, as one in the middle of a write in place, is read again.
//! A proxy terminal's file is also read for contexts that reach their
//! clusters past the proxy's entries.

use std::sync::{Arc, OnceLock};

use twigo_kube::files::{Error, Read, Reading, Settling, Watch};
use twigo_kube::kubeconfig::{Names, Reach};

use super::offers::{Offers, Source};

pub(super) struct Watcher {
    offers: Arc<Offers>,
    source: Arc<Source>,
    _watch: Watch,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.offers.stop(&self.source);
    }
}

/// Offers the names the file gets that were not in it as Twigo wrote it,
/// `written`, and were never offered for this terminal; for a proxy
/// terminal, whose file Twigo wrote with the proxy's entries `proxied`,
/// tells which contexts reach their clusters past them. Refused where the
/// OS will not watch a directory the file needs, with the OS's words.
pub(super) fn watch(
    offers: Arc<Offers>,
    source: Arc<Source>,
    written: Names,
    proxied: Option<Reach>,
) -> Result<Watcher, Error> {
    let (told, followed) = (Arc::clone(&offers), Arc::clone(&source));
    let unwatched = Arc::new(OnceLock::new());
    let mut follower = Follower {
        written,
        proxied,
        offered: Names::default(),
        settling: Settling::default(),
        unwatched: Arc::clone(&unwatched),
    };
    let watch = Watch::start(
        "terminal kubeconfig watch",
        vec![source.file.clone()],
        move |reading| follower.read(&reading, &told, &followed),
        || {},
    )?;
    if let Some(why) = unwatched.get() {
        return Err(Error::generic(why));
    }
    Ok(Watcher {
        offers,
        source,
        _watch: watch,
    })
}

struct Follower {
    written: Names,
    proxied: Option<Reach>,
    offered: Names,
    settling: Settling,
    /// Why the OS would not watch a directory the file needs as the watch
    /// started.
    unwatched: Arc<OnceLock<String>>,
}

impl Follower {
    /// Reads the file after a change; the file as Twigo wrote it, as the
    /// watch starts, holds nothing to offer. Ends where the OS will not
    /// watch the file's directory as the watch starts, and once the
    /// terminal or its page has gone.
    fn read(&mut self, reading: &Reading<'_>, offers: &Offers, source: &Arc<Source>) -> Read {
        if reading.first {
            let Some((_, why)) = reading.unseen.first() else {
                return Read::Taken;
            };
            self.unwatched.get_or_init(|| why.clone());
            return Read::Ended;
        }
        let Ok(text) = std::fs::read_to_string(&source.file) else {
            return Read::Taken;
        };
        let parsed = Names::of(&text);
        if self.settling.read(Some(&text), parsed.is_ok()) == Read::Torn {
            return Read::Torn;
        }
        let Ok(names) = parsed else {
            return Read::Taken;
        };
        if let Some(proxied) = &self.proxied
            && let Ok(past) = proxied.past(&text)
        {
            offers.direct(source, past);
        }
        let fresh = names.without(&self.written).without(&self.offered);
        if fresh.is_empty() {
            offers.read(source, &text, &names);
            return Read::Taken;
        }
        self.offered.extend(fresh.clone());
        match offers.offer(source, &text, &names, &fresh) {
            Some(_) => Read::Taken,
            None => Read::Ended,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::time::Duration;

    use twigo_ipc::{KubeconfigOfferEvent, SubscriptionId};
    use twigo_kube::kubeconfig::Sources;

    use super::*;
    use crate::windows::{Follows, Pages, Window};

    fn source(dir: &Path, window: &Window) -> Arc<Source> {
        let mine = dir.join("config");
        Arc::new(Source {
            window: window.id().clone(),
            label: "Terminal 1".into(),
            context: "kind-a".to_owned(),
            session: OnceLock::from(SubscriptionId(4)),
            file: dir.join("kubeconfig"),
            sources: Sources::explicit(mine.clone()),
            target: mine,
            chained: true,
            stopped: AtomicBool::new(false),
        })
    }

    fn follower() -> Follower {
        Follower {
            written: Names::default(),
            proxied: None,
            offered: Names::default(),
            settling: Settling::default(),
            unwatched: Arc::default(),
        }
    }

    const CHANGED: Reading<'static> = Reading {
        first: false,
        unseen: &[],
    };

    #[test]
    fn a_read_that_does_not_parse_waits_for_the_write_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let window = Pages::default().page();
        let source = source(dir.path(), &window);
        let file = source.file.clone();
        std::fs::write(&file, "users: []\n").unwrap();
        let offers = Arc::new(Offers::new());
        let (told, offered) = mpsc::channel();
        let (_, unfollow) = offers.follow(window.id(), move |event| told.send(event).is_ok());
        window.follow(Follows::Offers, unfollow.unwrap());
        let mut follower = follower();

        std::fs::write(&file, "users:\n- name: half\n  user: [").unwrap();
        assert_eq!(follower.read(&CHANGED, &offers, &source), Read::Torn);
        std::fs::write(&file, "users:\n- name: whole\n  user: {}\n").unwrap();
        assert_eq!(follower.read(&CHANGED, &offers, &source), Read::Taken);
        let KubeconfigOfferEvent::Offered { offer } =
            offered.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("an offer");
        };
        assert_eq!(offer.users, ["whole"]);
        assert_eq!(
            (offer.session, offer.context.as_str()),
            (SubscriptionId(4), "kind-a")
        );

        std::fs::write(&file, "users:\n- name: broken\n  user: [").unwrap();
        assert_eq!(follower.read(&CHANGED, &offers, &source), Read::Torn);
        assert_eq!(
            follower.read(&CHANGED, &offers, &source),
            Read::Taken,
            "a file that stays broken"
        );
        assert!(offered.try_recv().is_err());
    }

    #[test]
    fn the_watch_ends_where_the_os_will_not_watch_the_file_and_once_its_terminal_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let window = Pages::default().page();
        let source = source(dir.path(), &window);
        let offers = Offers::new();

        let mut refused = follower();
        let unseen = [(source.file.clone(), "no space left on device".to_owned())];
        let first = Reading {
            first: true,
            unseen: &unseen,
        };
        assert_eq!(refused.read(&first, &offers, &source), Read::Ended);
        assert_eq!(
            refused.unwatched.get().map(String::as_str),
            Some("no space left on device")
        );

        let mut follower = follower();
        std::fs::write(&source.file, "users:\n- name: one\n  user: {}\n").unwrap();
        assert_eq!(follower.read(&CHANGED, &offers, &source), Read::Taken);
        offers.stop(&source);
        std::fs::write(&source.file, "users:\n- name: two\n  user: {}\n").unwrap();
        assert_eq!(
            follower.read(&CHANGED, &offers, &source),
            Read::Ended,
            "its terminal is gone"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_directory_inotify_refuses_refuses_the_watch() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let closed = dir.path().join("closed");
        std::fs::create_dir(&closed).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let window = Pages::default().page();
        let watched = watch(
            Arc::new(Offers::new()),
            source(&closed, &window),
            Names::default(),
            None,
        );
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(watched.is_err());
    }
}
