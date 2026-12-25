//! Why the rows and workloads of a list fail or wait (ARCHITECTURE 3.4): the view says which
//! pods the second lines in its window speak of, and a reader that the list is given reads them.

use std::sync::Arc;

use futures::future::BoxFuture;

/// A pod whose reason is read.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ailing {
    pub uid: Arc<str>,
    pub namespace: Box<str>,
    pub name: Box<str>,
    pub at: At,
}

/// What a pod was when it was asked about, which an answer about it holds for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum At {
    /// With the restarts its Restarts column sums over its containers.
    Failing {
        restarts: u32,
        resource_version: Box<str>,
    },
    Waiting {
        resource_version: Box<str>,
    },
}

pub trait Reasons: Send {
    /// The pods the window speaks of now, top first, none while nothing may be read: those with
    /// no answer are read in that order, and one that left before its turn is not.
    fn want(&mut self, pods: &[Ailing]);

    /// The last answer about the pod, none while there is none or it says nothing.
    fn said(&self, pod: &Ailing) -> Option<String>;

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

    #[derive(Default)]
    struct Known {
        said: HashMap<String, String>,
        wanted: Vec<(String, At)>,
    }

    impl Told {
        fn known(&self) -> MutexGuard<'_, Known> {
            self.known.lock().expect("told lock")
        }

        pub(crate) fn say(&self, pod: &str, said: &str) {
            self.known().said.insert(pod.to_owned(), said.to_owned());
            self.arrived.notify_one();
        }

        pub(crate) fn wanted(&self) -> Vec<(String, At)> {
            self.known().wanted.clone()
        }
    }

    impl Reasons for Told {
        fn want(&mut self, pods: &[Ailing]) {
            self.known().wanted = pods
                .iter()
                .map(|pod| (pod.name.to_string(), pod.at.clone()))
                .collect();
        }

        fn said(&self, pod: &Ailing) -> Option<String> {
            self.known().said.get(&*pod.name).cloned()
        }

        fn answered(&mut self) -> BoxFuture<'_, ()> {
            self.arrived.notified().boxed()
        }
    }
}
