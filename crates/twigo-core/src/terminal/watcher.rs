//! Follows a terminal's file for entries to offer: kubectl, aws and gcloud
//! write in place, az replaces the file by a rename, gcloud may rename it to
//! a backup and write a new one, and kubectl creates and removes
//! `<file>.lock` beside it, which `twigo_kube::files` follows. A read that
//! does not parse, as one in the middle of a write in place, is read again.
//! A proxy terminal's file is also read for contexts that reach their
//! clusters past the proxy's entries.

use std::sync::Arc;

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
/// tells which contexts reach their clusters past them.
pub(super) fn watch(
    offers: Arc<Offers>,
    source: Arc<Source>,
    written: Names,
    proxied: Option<Reach>,
) -> Result<Watcher, Error> {
    let (told, followed) = (Arc::clone(&offers), Arc::clone(&source));
    let mut follower = Follower {
        written,
        proxied,
        offered: Names::default(),
        settling: Settling::default(),
    };
    let watch = Watch::start(
        "terminal kubeconfig watch",
        vec![source.file.clone()],
        move |reading| follower.read(&reading, &told, &followed),
        || {},
    )?;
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
}

impl Follower {
    /// Reads the file after a change; the file as Twigo wrote it, as the
    /// watch starts, holds nothing to offer.
    fn read(&mut self, reading: &Reading<'_>, offers: &Offers, source: &Arc<Source>) -> Read {
        if reading.first {
            return Read::Taken;
        }
        let Ok(text) = std::fs::read_to_string(&source.file) else {
            return Read::Taken;
        };
        let parsed = Names::of(&text);
        if self.settling.read(&text, parsed.is_ok()) == Read::Torn {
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
        offers.offer(source, &text, &names, &fresh);
        Read::Taken
    }
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::time::Duration;

    use twigo_ipc::{KubeconfigOfferEvent, SubscriptionId};
    use twigo_kube::kubeconfig::Sources;

    use super::*;
    use crate::windows::{Follows, Pages};

    #[test]
    fn a_read_that_does_not_parse_waits_for_the_write_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("kubeconfig");
        std::fs::write(&file, "users: []\n").unwrap();
        let mine = dir.path().join("config");
        let window = Pages::default().page();
        let source = Arc::new(Source {
            window: window.id().clone(),
            label: "Terminal 1".into(),
            context: "kind-a".to_owned(),
            session: OnceLock::from(SubscriptionId(4)),
            file: file.clone(),
            sources: Sources::explicit(mine.clone()),
            target: mine,
            chained: true,
            stopped: AtomicBool::new(false),
        });
        let offers = Arc::new(Offers::new());
        let (told, offered) = mpsc::channel();
        let (_, unfollow) = offers.follow(window.id(), move |event| told.send(event).is_ok());
        window.follow(Follows::Offers, unfollow.unwrap());
        let mut follower = Follower {
            written: Names::default(),
            proxied: None,
            offered: Names::default(),
            settling: Settling::default(),
        };
        let changed = Reading {
            first: false,
            unseen: &[],
        };

        std::fs::write(&file, "users:\n- name: half\n  user: [").unwrap();
        assert_eq!(follower.read(&changed, &offers, &source), Read::Torn);
        std::fs::write(&file, "users:\n- name: whole\n  user: {}\n").unwrap();
        assert_eq!(follower.read(&changed, &offers, &source), Read::Taken);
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
        assert_eq!(follower.read(&changed, &offers, &source), Read::Torn);
        assert_eq!(
            follower.read(&changed, &offers, &source),
            Read::Taken,
            "a file that stays broken"
        );
        assert!(offered.try_recv().is_err());
    }
}
