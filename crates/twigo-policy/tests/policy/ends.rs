use std::collections::HashMap;
use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use tokio::sync::watch;
use twigo_ipc::{Environment, Mode};
use twigo_policy::{
    Actor, Attributes, Audit, Choices, Connection, Ended, Grants, Metadata, Policy, PolicyFile,
    Protection,
};

const BUILT_FOR: Connection = Connection::new(1);
const ANOTHER: Connection = Connection::new(2);

const LISTED: Metadata = Metadata {
    read_only: false,
    environment: None,
    connection: BUILT_FOR,
    revision: 0,
};

/// What the catalog lists, which tells the policy of each change as the
/// catalog does; `c` and `d` are marked Local.
struct Catalog {
    listed: Arc<Mutex<HashMap<String, Metadata>>>,
    policy: Arc<Policy>,
}

impl Catalog {
    fn of(listed: &[(&str, Metadata)]) -> Self {
        let listed = Arc::new(Mutex::new(
            listed
                .iter()
                .map(|(context, metadata)| ((*context).to_owned(), *metadata))
                .collect::<HashMap<_, _>>(),
        ));
        let local = Protection::holding(Choices {
            environments: ["c", "d"]
                .map(|context| (context.to_owned(), Some(Environment::Local)))
                .into(),
            ..Choices::default()
        });
        let policy = {
            let listed = Arc::clone(&listed);
            Policy::new(
                PolicyFile::default(),
                move |context| listed.lock().unwrap().get(context).copied(),
                local,
                Grants::default(),
                Audit::off(),
            )
            .0
        };
        Self { listed, policy }
    }

    fn says(&self, context: &str, now: Option<Metadata>) {
        let before = {
            let mut listed = self.listed.lock().unwrap();
            match now {
                Some(now) => listed.insert(context.to_owned(), now),
                None => listed.remove(context),
            }
        };
        self.policy.catalog_changed(context, before, now);
    }
}

fn exec() -> Attributes {
    Attributes::action("create", "pods", Some("exec"), Some("a"), Some("p"))
}

fn read() -> Attributes {
    Attributes::action("get", "pods", None, Some("a"), Some("p"))
}

fn ended(ends: Pin<&mut impl Future<Output = Ended>>) -> Option<Ended> {
    match ends.poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(ended) => Some(ended),
        Poll::Pending => None,
    }
}

fn ticked(changes: &mut watch::Receiver<u64>) -> bool {
    let ticked = changes.has_changed().unwrap();
    changes.borrow_and_update();
    ticked
}

#[test]
fn a_relock_ends_an_exec_and_neither_guarded_nor_a_read_ends_anything() {
    let catalog = Catalog::of(&[(
        "c",
        Metadata {
            read_only: true,
            ..LISTED
        },
    )]);
    let policy = &catalog.policy;
    policy.unlock("c").unwrap();
    assert_eq!(policy.access("c").mode, Mode::Guarded);
    let (exec, read) = (exec(), read());
    let mut exec_ends = pin!(policy.ends("c", Some(BUILT_FOR), &exec, Actor::Terminal));
    let mut read_ends = pin!(policy.ends("c", Some(BUILT_FOR), &read, Actor::Terminal));
    assert!(
        ended(exec_ends.as_mut()).is_none(),
        "guarded: an approval may let it through"
    );
    assert!(ended(read_ends.as_mut()).is_none());

    policy.relock("c");
    assert_eq!(policy.access("c").mode, Mode::ReadOnly);
    assert_eq!(
        ended(exec_ends.as_mut()),
        Some(Ended::Refused),
        "read-only refuses an exec"
    );
    assert!(
        ended(read_ends.as_mut()).is_none(),
        "no mode refuses a read"
    );
}

#[test]
fn a_context_that_names_another_connection_or_none_ends_what_was_built_for_it() {
    let catalog = Catalog::of(&[("c", LISTED), ("d", LISTED)]);
    let policy = &catalog.policy;
    let read = read();
    let mut on_c = pin!(policy.ends("c", Some(BUILT_FOR), &read, Actor::Terminal));
    let mut on_d = pin!(policy.ends("d", Some(BUILT_FOR), &read, Actor::Terminal));
    assert!(ended(on_c.as_mut()).is_none());
    assert!(ended(on_d.as_mut()).is_none());

    catalog.says(
        "c",
        Some(Metadata {
            connection: ANOTHER,
            ..LISTED
        }),
    );
    assert_eq!(policy.access("c").mode, Mode::ReadWrite);
    assert_eq!(
        ended(on_c.as_mut()),
        Some(Ended::Moved),
        "c names another connection"
    );
    assert!(
        ended(on_d.as_mut()).is_none(),
        "d still names the one it was built for"
    );

    catalog.says("d", None);
    assert_eq!(
        ended(on_d.as_mut()),
        Some(Ended::Moved),
        "no source lists d"
    );
}

#[test]
fn a_dropped_context_ends_an_exec_as_moved_though_its_mode_now_refuses_it_too() {
    let catalog = Catalog::of(&[("c", LISTED)]);
    let policy = &catalog.policy;
    let exec = exec();
    let mut ends = pin!(policy.ends("c", Some(BUILT_FOR), &exec, Actor::Terminal));
    assert!(ended(ends.as_mut()).is_none());

    catalog.says("c", None);
    assert!(policy.blocked("c", &exec, Actor::Terminal).is_some());
    assert_eq!(ended(ends.as_mut()), Some(Ended::Moved));
}

#[test]
fn a_tick_that_changes_nothing_for_the_context_ends_nothing() {
    let catalog = Catalog::of(&[("c", LISTED), ("d", LISTED)]);
    let policy = &catalog.policy;
    let mut changes = policy.changes();
    let exec = exec();
    let mut ends = pin!(policy.ends("c", Some(BUILT_FOR), &exec, Actor::Terminal));
    assert!(ended(ends.as_mut()).is_none());

    policy.set_mode("d", Some(Mode::ReadOnly)).unwrap();
    assert!(ticked(&mut changes), "d's mode");
    assert!(ended(ends.as_mut()).is_none());

    catalog.says(
        "d",
        Some(Metadata {
            connection: ANOTHER,
            ..LISTED
        }),
    );
    assert!(ticked(&mut changes), "d's connection");
    assert!(ended(ends.as_mut()).is_none());
}
