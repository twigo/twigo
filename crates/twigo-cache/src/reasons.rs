//! Why the rows and workloads of a list fail or wait (ARCHITECTURE 3.4): the view says which
//! pods and owners the second lines in its window speak of, and a reader that the list is given
//! reads them.

use std::sync::Arc;

use futures::future::BoxFuture;

use crate::table::Row;

/// What a second line's reason is read of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ailing {
    Pod(Pod),
    /// An object whose events say why a workload is short of pods, none of which fails or waits.
    Owner {
        uid: Arc<str>,
        namespace: Box<str>,
    },
}

impl Ailing {
    pub fn pod(row: &Row, failing: bool) -> Option<Self> {
        let resource_version = row.meta.resource_version.clone();
        Some(Self::Pod(Pod {
            uid: row.meta.uid.clone()?,
            namespace: row.meta.namespace.clone()?,
            name: row.meta.name.clone(),
            at: if failing {
                At::Failing { resource_version }
            } else {
                At::Waiting { resource_version }
            },
        }))
    }

    pub fn uid(&self) -> &Arc<str> {
        match self {
            Ailing::Pod(pod) => &pod.uid,
            Ailing::Owner { uid, .. } => uid,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Pod {
    pub uid: Arc<str>,
    pub namespace: Box<str>,
    pub name: Box<str>,
    pub at: At,
}

/// What a pod was when it was asked about, which an answer about it holds for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum At {
    Failing { resource_version: Box<str> },
    Waiting { resource_version: Box<str> },
}

pub trait Reasons: Send {
    /// What the window speaks of now, top first, none while nothing may be read: those with no
    /// answer are read in that order, and one that left before its turn is not.
    fn want(&mut self, ailing: &[Ailing]);

    /// The last answer about it, none while there is none or it says nothing.
    fn said(&self, ailing: &Ailing) -> Option<String>;

    /// Completes once a read has answered; pending while none is on its way or due.
    fn answered(&mut self) -> BoxFuture<'_, ()>;
}

#[cfg(test)]
pub(crate) mod testing {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, MutexGuard};

    use futures::FutureExt;
    use tokio::sync::Notify;

    use super::*;

    #[derive(Clone, Default)]
    pub(crate) struct Told {
        known: Arc<Mutex<Known>>,
        arrived: Arc<Notify>,
    }

    /// A pod by its name and what it is at, an owner by its uid.
    pub(crate) type Wanted = (String, Option<At>);

    fn wanted(ailing: &Ailing) -> Wanted {
        match ailing {
            Ailing::Pod(pod) => (pod.name.to_string(), Some(pod.at.clone())),
            Ailing::Owner { uid, .. } => (uid.to_string(), None),
        }
    }

    #[derive(Default)]
    struct Known {
        said: HashMap<String, String>,
        wanted: Vec<Wanted>,
    }

    impl Told {
        fn known(&self) -> MutexGuard<'_, Known> {
            self.known.lock().expect("told lock")
        }

        pub(crate) fn say(&self, of: &str, said: &str) {
            self.known().said.insert(of.to_owned(), said.to_owned());
            self.arrived.notify_one();
        }

        pub(crate) fn wanted(&self) -> Vec<Wanted> {
            self.known().wanted.clone()
        }
    }

    impl Reasons for Told {
        fn want(&mut self, ailing: &[Ailing]) {
            self.known().wanted = ailing.iter().map(wanted).collect();
        }

        fn said(&self, ailing: &Ailing) -> Option<String> {
            self.known().said.get(&wanted(ailing).0).cloned()
        }

        fn answered(&mut self) -> BoxFuture<'_, ()> {
            self.arrived.notified().boxed()
        }
    }
}
