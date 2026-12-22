//! The side bar's count of each connected space's failing pods (ARCHITECTURE
//! 3.2, 4.2): a page's follower counts, once a minute, the pods of each space it
//! names whose context has its clients, from the rows the hub holds of them
//! where it holds them listed, else read as a Table without objects through
//! those clients as they take only the credential kept, and sends the counts.
//! The counts are the core's, whatever pages follow: one at a time, and a
//! space counted again no sooner than a minute after the start of its last
//! count that ended.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;
use twigo_cache::failing;
use twigo_cache::once::Jobs;
use twigo_ipc::{IpcError, SpaceScope, SpaceTrouble, Trouble, TroubleQuery, TroubleUntil};
use twigo_kinds::PODS;
use twigo_kube::client::{Build, Clients, Cluster};
use twigo_kube::errors::Class;

use crate::Core;
use crate::windows::{Follows, Unfollow, Window};

/// How often a space is counted.
const EVERY: Duration = Duration::from_secs(60);

/// How many namespaces a space may have to be read in turn, each a read of its own every minute.
const NAMESPACES: u32 = 30;

/// What the core counted of each space, by its id.
#[derive(Default)]
pub(crate) struct Counts {
    /// Held through a read, so no two run at once.
    reading: tokio::sync::Mutex<()>,
    spaces: Mutex<HashMap<String, Counted>>,
}

struct Counted {
    /// The cluster its context reached: a count of another says nothing of the one it reaches now.
    cluster: Cluster,
    /// When its last count began, one that was cut short too; none before the first.
    began: Option<Instant>,
    /// When the space may be counted again.
    next: Instant,
    /// What its last count ended with; none while the first runs.
    trouble: Option<Trouble>,
    stop: Option<Stop>,
}

impl Counted {
    /// A space in `cluster` not counted yet, which may be counted from `next` on.
    fn never(cluster: &Cluster, next: Instant) -> Self {
        Self {
            cluster: cluster.clone(),
            began: None,
            next,
            trouble: None,
            stop: None,
        }
    }

    fn stopped(&self, active: bool, build: Build, namespaces: &[String]) -> bool {
        match &self.stop {
            Some(Stop::UntilActive) => !active,
            Some(Stop::Forbidden(held, at)) => *held == build && at == namespaces,
            None => false,
        }
    }
}

/// Why a space is not read even when its minute has passed.
#[derive(Clone, PartialEq, Eq)]
enum Stop {
    /// A failed credential, a credential plugin that timed out or panicked, or a `401`, which a
    /// read would only meet again until the person uses the space: while it is not the active
    /// one.
    UntilActive,
    /// A `403`: while the context has the clients that met it and the space is read in the same
    /// namespaces, which are those the scope names, or for a scope of all namespaces the ones the
    /// person may list pods in that the hub kept, or none.
    Forbidden(Build, Vec<String>),
}

impl Stop {
    fn until(&self) -> TroubleUntil {
        match self {
            Self::UntilActive => TroubleUntil::Opened,
            Self::Forbidden(..) => TroubleUntil::NewClients,
        }
    }
}

/// A failed count whose stop does not hold waits for the next read, whatever stopped it before.
fn waiting(trouble: Trouble) -> Trouble {
    match trouble {
        Trouble::Failed { error, .. } => Trouble::Failed {
            error,
            until: TroubleUntil::NextRead,
        },
        other => other,
    }
}

/// The namespaces the hub kept, for a scope of every namespace.
fn kept_for(scope: &SpaceScope, kept: impl FnOnce() -> Option<Vec<String>>) -> Option<Vec<String>> {
    if scope.namespaces.is_empty() {
        kept()
    } else {
        None
    }
}

/// The namespaces a read of `scope` covers: what the hub kept for a scope of every namespace, else
/// those the scope names, none for the cluster.
fn covered<'a>(scope: &'a SpaceScope, kept: &'a Option<Vec<String>>) -> &'a [String] {
    kept.as_deref().unwrap_or(&scope.namespaces)
}

impl Counts {
    /// `spaces` with their places, those never counted first, then the one counted longest ago, so
    /// that a cluster slow to answer, whose count each new follower cuts short, holds up no other.
    fn in_turn<'a>(&self, spaces: &'a [SpaceScope]) -> Vec<(usize, &'a SpaceScope)> {
        let counted = self.spaces.lock().expect("counts lock");
        let mut turns: Vec<_> = spaces.iter().enumerate().collect();
        turns.sort_by_key(|(_, scope)| counted.get(&scope.space).and_then(|counted| counted.began));
        turns
    }

    /// What the last count of the space left, worded as its next count would word it, which
    /// counts nothing; none for a space not counted yet, or not in the cluster `clients` reach.
    fn held(
        &self,
        scope: &SpaceScope,
        clients: &Clients,
        active: bool,
        kept: impl FnOnce() -> Option<Vec<String>>,
    ) -> Option<Trouble> {
        let kept = kept_for(scope, kept);
        let namespaces = covered(scope, &kept);
        let spaces = self.spaces.lock().expect("counts lock");
        let counted = spaces
            .get(&scope.space)
            .filter(|counted| counted.cluster == *clients.cluster())?;
        let trouble = counted.trouble.clone()?;
        Some(if counted.stopped(active, clients.build(), namespaces) {
            trouble
        } else {
            waiting(trouble)
        })
    }

    /// The space's count where its minute has passed, and when it may be
    /// counted next: each part of its scope, a namespace or the cluster,
    /// counted from the hub's rows where `hub` gives it, and the others read
    /// with `clients` where nothing stops their reads. A stop holds only for
    /// reads, so a scope whose every part `hub` gives is counted whatever
    /// stopped it, and that count ends the stop. A failed credential does not
    /// stop the `active` space, whose clients get a new one with the person's
    /// next request. For a scope of every namespace, `kept` gives the
    /// namespaces the hub has resolved as allowed, which are counted in place
    /// of the cluster, since the person may not list pods cluster-wide.
    async fn count(
        &self,
        scope: &SpaceScope,
        clients: &Clients,
        active: bool,
        kept: impl FnOnce() -> Option<Vec<String>>,
        hub: impl Fn(Option<&str>) -> Option<u32>,
    ) -> (Option<Trouble>, Instant) {
        let _reading = self.reading.lock().await;
        let now = Instant::now();
        let kept = kept_for(scope, kept);
        let namespaces = covered(scope, &kept);
        let stopped = {
            let mut spaces = self.spaces.lock().expect("counts lock");
            let counted = spaces
                .entry(scope.space.clone())
                .or_insert_with(|| Counted::never(clients.cluster(), now));
            if counted.cluster != *clients.cluster() {
                *counted = Counted::never(clients.cluster(), now);
            }
            let stopped = counted.stopped(active, clients.build(), namespaces);
            if now < counted.next {
                let trouble = counted.trouble.clone();
                return (
                    if stopped {
                        trouble
                    } else {
                        trouble.map(waiting)
                    },
                    counted.next,
                );
            }
            stopped
        };
        let looked = parts(namespaces, kept.is_some()).map(|parts| {
            parts
                .into_iter()
                .map(|part| (part, hub(part)))
                .collect::<Vec<_>>()
        });
        let whole = looked
            .as_ref()
            .is_ok_and(|parts| parts.iter().all(|(_, held)| held.is_some()));
        {
            let mut spaces = self.spaces.lock().expect("counts lock");
            let counted = spaces
                .get_mut(&scope.space)
                .expect("a space being counted stays counted");
            if stopped && !whole {
                return (counted.trouble.clone(), now + EVERY);
            }
            counted.began = Some(now);
        }
        let read = match looked {
            Ok(parts) => read(&clients.kept(), &parts).await,
            Err(too_many) => Ok(too_many),
        };
        let (trouble, stop, stopped) = match read {
            Ok(trouble) => (trouble, None, false),
            Err(error) => {
                let (stop, stopped) = match twigo_kube::errors::class(error.code) {
                    Class::Credential { .. } => (Some(Stop::UntilActive), !active),
                    Class::Forbidden => (
                        Some(Stop::Forbidden(clients.build(), namespaces.to_vec())),
                        true,
                    ),
                    _ => (None, false),
                };
                let until = stop.as_ref().map_or(TroubleUntil::NextRead, Stop::until);
                (Trouble::Failed { error, until }, stop, stopped)
            }
        };
        let mut spaces = self.spaces.lock().expect("counts lock");
        let counted = spaces
            .get_mut(&scope.space)
            .expect("a space read stays counted");
        if let (Some(stop), Trouble::Failed { error, .. }) = (&stop, &trouble)
            && counted.stop.as_ref() != Some(stop)
        {
            match stop {
                Stop::UntilActive => {
                    tracing::info!(space = %scope.space, code = ?error.code, "counts the failing pods of a space only while it is the active one");
                }
                Stop::Forbidden(..) => {
                    tracing::info!(space = %scope.space, code = ?error.code, "stopped counting the failing pods of a space while its context keeps these clients");
                }
            }
        }
        counted.trouble = Some(trouble.clone());
        counted.stop = stop;
        counted.next = now + EVERY;
        (
            Some(if stopped { trouble } else { waiting(trouble) }),
            counted.next,
        )
    }
}

/// The parts a count of `namespaces` covers, each counted in turn: the
/// cluster where there are none, else each namespace; for more than
/// [`NAMESPACES`], the count that says so and whose they are, the namespaces
/// the hub resolved as `allowed` or those the scope names.
fn parts(namespaces: &[String], allowed: bool) -> Result<Vec<Option<&str>>, Trouble> {
    let count = u32::try_from(namespaces.len()).unwrap_or(u32::MAX);
    if count > NAMESPACES {
        return Err(Trouble::TooManyNamespaces {
            namespaces: count,
            limit: NAMESPACES,
            allowed,
        });
    }
    if namespaces.is_empty() {
        return Ok(vec![None]);
    }
    Ok(namespaces.iter().map(|name| Some(name.as_str())).collect())
}

/// The failing pods of `parts`, each as the hub gives it, else read in turn:
/// their sum, with the namespaces whose pods the cluster refused named, or
/// that refusal where every part met it. Any other failure ends the read, as
/// it would meet the next part too.
async fn read(
    clients: &Clients,
    parts: &[(Option<&str>, Option<u32>)],
) -> Result<Trouble, IpcError> {
    let (mut failing, mut refused, mut refusal) = (0, Vec::new(), None);
    for &(part, held) in parts {
        let count = match held {
            Some(held) => Ok(held),
            None => failing::count(clients, part, &Pool).await,
        };
        match (count, part) {
            (Ok(count), _) => failing += count,
            (Err(error), Some(namespace))
                if twigo_kube::errors::class(error.code) == Class::Forbidden =>
            {
                refused.push(namespace.to_owned());
                refusal.get_or_insert(error);
            }
            (Err(error), _) => return Err(error),
        }
    }
    match refusal {
        Some(error) if refused.len() == parts.len() => Err(error),
        _ => Ok(Trouble::Counted { failing, refused }),
    }
}

/// Decodes each page on the blocking pool, off the async workers the
/// window's reads share.
pub(crate) struct Pool;

impl Jobs for Pool {
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> impl Future<Output = T> + Send {
        twigo_panic::blocking(job)
    }
}

impl Core {
    /// The counts of failing pods of the spaces `query` names whose contexts
    /// have their clients: `send` gets what the core holds of them at once,
    /// worded for the space `query` has active, then the counts once a round
    /// of counts ends, and again whenever they change, until it says the page
    /// is gone; a space whose clients were never built is not counted. The space
    /// `query` has active is read each minute where a failed credential stops
    /// the others. Async, as it spawns.
    pub async fn follow_trouble(
        self: &Arc<Self>,
        window: &Window,
        query: TroubleQuery,
        mut send: impl FnMut(Vec<SpaceTrouble>) -> bool + Send + 'static,
    ) {
        let turn = window.id().turn();
        let core = Arc::clone(self);
        let follower = async move {
            let mut sent = None;
            let held = core.trouble_round(&query, false).await.0;
            if !held.is_empty() {
                if !send(held.clone()) {
                    return;
                }
                sent = Some(held);
            }
            loop {
                let (troubles, next) = core.trouble_round(&query, true).await;
                if sent.as_ref() != Some(&troubles) {
                    if !send(troubles.clone()) {
                        return;
                    }
                    sent = Some(troubles);
                }
                tokio::time::sleep_until(next).await;
            }
        };
        window.follow(Follows::Trouble, Unfollow::spawn(turn, follower));
    }

    /// Each space's count, made where `reading` and its minute has passed,
    /// else what the last count left, and when the next of them may be made.
    async fn trouble_round(
        &self,
        query: &TroubleQuery,
        reading: bool,
    ) -> (Vec<SpaceTrouble>, Instant) {
        let mut next = Instant::now() + EVERY;
        let mut troubles = Vec::new();
        for (place, scope) in self.trouble.in_turn(&query.spaces) {
            let Some((context, clients)) = self.built(&scope.space).await else {
                continue;
            };
            let active = query.active.as_ref() == Some(&scope.space);
            let kept = || {
                self.hub
                    .allowed_namespaces(&context, &clients, &PODS.resource())
            };
            let trouble = if reading {
                let hub = |namespace: Option<&str>| self.hub.failing_pods(&context, namespace);
                let (trouble, due) = self.trouble.count(scope, &clients, active, kept, hub).await;
                next = next.min(due);
                trouble
            } else {
                self.trouble.held(scope, &clients, active, kept)
            };
            if let Some(trouble) = trouble {
                let space = scope.space.clone();
                troubles.push((place, SpaceTrouble { space, trouble }));
            }
        }
        troubles.sort_by_key(|(place, _)| *place);
        let troubles = troubles.into_iter().map(|(_, trouble)| trouble).collect();
        (troubles, next)
    }

    /// The space's context and its clients, where they were built from what
    /// it is now; none until then, as this builds none.
    async fn built(&self, space: &str) -> Option<(String, Arc<Clients>)> {
        let context = self.context(space).ok()?;
        let env = self.proxy_env.borrow().clone()?;
        let contexts = self.catalog.contexts().await;
        let clients = self.connections.current(contexts.find(&context)?, &env)?;
        Some((context, clients))
    }
}

#[cfg(test)]
mod tests {
    use twigo_cache::fake::Fake;
    use twigo_cache::hub::{Hub, Query, RowFormat};
    use twigo_cache::request::Selectors;
    use twigo_kube::client::Budgets;

    use super::*;

    fn unheld(_: Option<&str>) -> Option<u32> {
        None
    }

    #[tokio::test(start_paused = true)]
    async fn the_active_space_read_each_minute_through_a_401_logs_its_stop_once() {
        let logged = twigo_log::capture();
        let fake = Fake::default();
        fake.state()
            .unauthorized
            .insert("/api/v1/namespaces/a/pods".to_owned());
        let clients = fake.clients(Budgets::default());
        let counts = Counts::default();
        let scope = SpaceScope {
            space: "kind-a".to_owned(),
            namespaces: vec!["a".to_owned()],
        };
        for _ in 0..3 {
            let (trouble, _) = counts.count(&scope, &clients, true, || None, unheld).await;
            assert!(matches!(trouble, Some(Trouble::Failed { .. })));
            tokio::time::sleep(EVERY).await;
        }
        assert_eq!(fake.count("/api/v1/namespaces/a/pods"), 3);
        let lines: Vec<_> = logged
            .lines()
            .into_iter()
            .filter(|line| line["target"] == "twigo_core::trouble")
            .collect();
        assert_eq!(lines.len(), 1, "{lines:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_count_is_of_the_cluster_its_clients_reach_and_of_another_it_is_made_at_once() {
        let fake = Fake::default();
        fake.print_pods();
        failing_pod(&fake, "ns-00");
        let before = fake.clients(Budgets::default());
        let after = before.reaching("https://other.example:6443");
        let counts = Counts::default();
        let counted = Some(Trouble::Counted {
            failing: 1,
            refused: Vec::new(),
        });
        let held = |clients| counts.held(&named(1), clients, true, || None);
        let (trouble, due) = counts
            .count(&named(1), &before, true, || None, unheld)
            .await;
        assert_eq!(trouble, counted);
        assert_eq!((held(&before), held(&after)), (counted.clone(), None));

        let (trouble, _) = counts.count(&named(1), &after, true, || None, unheld).await;
        assert!(Instant::now() < due, "in the minute of the count before");
        assert_eq!(trouble, counted);
        assert_eq!((held(&before), held(&after)), (None, counted));
        assert_eq!(reads(&fake).len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_count_cut_short_is_made_again_at_once() {
        let fake = Fake::default();
        fake.print_pods();
        failing_pod(&fake, "ns-00");
        fake.state().body_takes = Duration::from_secs(2);
        let clients = fake.clients(Budgets::default());
        let counts = Counts::default();
        let (one, second) = (named(1), Duration::from_secs(1));
        let cut = counts.count(&one, &clients, true, || None, unheld);
        assert!(tokio::time::timeout(second, cut).await.is_err());

        let (trouble, _) = counts.count(&one, &clients, true, || None, unheld).await;
        assert_eq!(
            trouble,
            Some(Trouble::Counted {
                failing: 1,
                refused: Vec::new()
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_plugin_that_timed_out_stops_a_background_space_until_it_is_opened() {
        let fake = Fake::default();
        fake.state().plugin_timed_out = true;
        let clients = fake.clients(Budgets::default());
        let counts = Counts::default();
        let scope = SpaceScope {
            space: "kind-a".to_owned(),
            namespaces: vec!["a".to_owned()],
        };
        let until = |trouble: Option<Trouble>| match trouble {
            Some(Trouble::Failed { error, until }) => {
                assert_eq!(error.code, twigo_ipc::ErrorCode::CredentialsPluginTimeout);
                until
            }
            other => panic!("a failed count: {other:?}"),
        };
        let (trouble, _) = counts.count(&scope, &clients, false, || None, unheld).await;
        assert_eq!(until(trouble), TroubleUntil::Opened);
        let (trouble, _) = counts.count(&scope, &clients, false, || None, unheld).await;
        assert_eq!(until(trouble), TroubleUntil::Opened);
        let (trouble, _) = counts.count(&scope, &clients, true, || None, unheld).await;
        assert_eq!(
            until(trouble),
            TroubleUntil::NextRead,
            "opened, it is read in its minute"
        );
        let (trouble, _) = counts.count(&scope, &clients, false, || None, unheld).await;
        assert_eq!(
            until(trouble),
            TroubleUntil::Opened,
            "left in the background again"
        );
    }

    fn failing_pod(fake: &Fake, namespace: &str) {
        fake.put(
            "",
            "pods",
            Some(namespace),
            serde_json::json!({
                "apiVersion": "v1",
                "kind": "Pod",
                "metadata": { "name": "p", "namespace": namespace, "uid": format!("uid-{namespace}") },
                "status": { "printed": "Error" },
            }),
        );
    }

    fn reads(fake: &Fake) -> Vec<String> {
        fake.state()
            .requests
            .iter()
            .map(|(_, uri)| uri.clone())
            .filter(|uri| uri.contains("includeObject=None"))
            .collect()
    }

    fn named(count: u32) -> SpaceScope {
        SpaceScope {
            space: "kind-a".to_owned(),
            namespaces: (0..count).map(|at| format!("ns-{at:02}")).collect(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn thirty_named_namespaces_are_read_in_turn_and_thirty_one_are_not_read_and_say_why() {
        let fake = Fake::default();
        fake.print_pods();
        for at in 0..=NAMESPACES {
            failing_pod(&fake, &format!("ns-{at:02}"));
        }
        let clients = fake.clients(Budgets::default());
        let counts = Counts::default();
        let (trouble, _) = counts
            .count(&named(NAMESPACES), &clients, true, || None, unheld)
            .await;
        assert_eq!(
            trouble,
            Some(Trouble::Counted {
                failing: 30,
                refused: Vec::new()
            })
        );
        assert_eq!(reads(&fake).len(), 30);

        tokio::time::sleep(EVERY).await;
        let (trouble, _) = counts
            .count(&named(NAMESPACES + 1), &clients, true, || None, unheld)
            .await;
        assert_eq!(
            trouble,
            Some(Trouble::TooManyNamespaces {
                namespaces: 31,
                limit: 30,
                allowed: false
            })
        );
        assert_eq!(reads(&fake).len(), 30, "it read none");
    }

    fn all_namespaces() -> SpaceScope {
        SpaceScope {
            space: "kind-a".to_owned(),
            namespaces: Vec::new(),
        }
    }

    async fn refused_cluster_wide(allowed: &[&str]) -> (Fake, Hub, Arc<Clients>) {
        let fake = Fake::default();
        fake.print_pods();
        fake.state().forbidden.insert("/api/v1/pods".to_owned());
        for name in ["a", "b", "c"] {
            fake.add("namespaces", None, name);
            failing_pod(&fake, name);
        }
        for name in allowed {
            fake.allow(Some(name), "list", "pods");
        }
        let (hub, clients) = fake.hub(Budgets::default());
        let list = hub
            .rows(Query {
                context: "kind-test".to_owned(),
                resource: twigo_kinds::PODS.resource(),
                format: RowFormat::Table,
                namespaces: Vec::new(),
                selectors: Selectors::default(),
            })
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(list);
        fake.state().requests.clear();
        (fake, hub, clients)
    }

    fn kept(hub: &Hub, clients: &Arc<Clients>) -> Option<Vec<String>> {
        hub.allowed_namespaces("kind-test", clients, &twigo_kinds::PODS.resource())
    }

    #[tokio::test(start_paused = true)]
    async fn all_namespaces_refused_cluster_wide_count_the_namespaces_the_hub_resolved_as_allowed()
    {
        let (fake, hub, clients) = refused_cluster_wide(&["a", "b"]).await;
        let counts = Counts::default();
        let (trouble, _) = counts
            .count(
                &all_namespaces(),
                &clients,
                true,
                || kept(&hub, &clients),
                unheld,
            )
            .await;
        assert_eq!(
            trouble,
            Some(Trouble::Counted {
                failing: 2,
                refused: Vec::new()
            })
        );
        let read = reads(&fake);
        assert_eq!(read.len(), 2, "{read:?}");
        assert!(read.iter().all(|uri| !uri.starts_with("/api/v1/pods")));
    }

    #[tokio::test(start_paused = true)]
    async fn all_namespaces_refused_cluster_wide_with_nothing_kept_keep_the_refusal_until_something_is()
     {
        let (fake, hub, clients) = refused_cluster_wide(&[]).await;
        let counts = Counts::default();
        let (trouble, _) = counts
            .count(
                &all_namespaces(),
                &clients,
                true,
                || kept(&hub, &clients),
                unheld,
            )
            .await;
        let Some(Trouble::Failed { error, .. }) = trouble else {
            panic!("a refusal: {trouble:?}");
        };
        assert_eq!(error.code, twigo_ipc::ErrorCode::ServerForbidden);
        assert_eq!(reads(&fake).len(), 1);
        tokio::time::sleep(EVERY).await;
        counts
            .count(&all_namespaces(), &clients, true, || None, unheld)
            .await;
        assert_eq!(reads(&fake).len(), 1, "a 403 holds while the clients last");

        tokio::time::sleep(EVERY).await;
        let (trouble, _) = counts
            .count(
                &all_namespaces(),
                &clients,
                true,
                || Some(vec!["a".to_owned()]),
                unheld,
            )
            .await;
        assert_eq!(
            trouble,
            Some(Trouble::Counted {
                failing: 1,
                refused: Vec::new()
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_kept_set_whose_every_namespace_refuses_stays_stopped_until_the_hub_keeps_another() {
        let fake = Fake::default();
        fake.print_pods();
        for name in ["a", "b", "c"] {
            failing_pod(&fake, name);
        }
        for name in ["a", "b"] {
            fake.state()
                .forbidden
                .insert(format!("/api/v1/namespaces/{name}/pods"));
        }
        let clients = fake.clients(Budgets::default());
        let counts = Counts::default();
        for round in 0..3 {
            let (trouble, _) = counts
                .count(
                    &all_namespaces(),
                    &clients,
                    true,
                    || Some(vec!["a".to_owned(), "b".to_owned()]),
                    unheld,
                )
                .await;
            assert!(
                matches!(trouble, Some(Trouble::Failed { .. })),
                "{round}: {trouble:?}"
            );
            tokio::time::sleep(EVERY).await;
        }
        let read = reads(&fake);
        assert_eq!(
            read.len(),
            2,
            "a 403 in every kept namespace holds: {read:?}"
        );

        let (trouble, _) = counts
            .count(
                &all_namespaces(),
                &clients,
                true,
                || Some(vec!["c".to_owned()]),
                unheld,
            )
            .await;
        assert_eq!(
            trouble,
            Some(Trouble::Counted {
                failing: 1,
                refused: Vec::new()
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_named_scope_refused_everywhere_stays_stopped_whatever_the_hub_keeps() {
        let fake = Fake::default();
        fake.print_pods();
        fake.state()
            .forbidden
            .insert("/api/v1/namespaces/ns-00/pods".to_owned());
        let clients = fake.clients(Budgets::default());
        let counts = Counts::default();
        for kept in [Some(vec!["a".to_owned()]), Some(vec!["b".to_owned()]), None] {
            counts
                .count(&named(1), &clients, true, || kept, unheld)
                .await;
            tokio::time::sleep(EVERY).await;
        }
        assert_eq!(reads(&fake).len(), 1);
    }

    fn in_namespaces(namespaces: &[&str]) -> SpaceScope {
        SpaceScope {
            space: "kind-a".to_owned(),
            namespaces: namespaces.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_named_scope_that_met_a_403_is_read_again_once_the_person_names_other_namespaces() {
        let fake = Fake::default();
        fake.print_pods();
        for name in ["a", "b"] {
            failing_pod(&fake, name);
        }
        fake.state()
            .forbidden
            .insert("/api/v1/namespaces/a/pods".to_owned());
        let clients = fake.clients(Budgets::default());
        let counts = Counts::default();
        let (trouble, _) = counts
            .count(&in_namespaces(&["a"]), &clients, true, || None, unheld)
            .await;
        assert!(
            matches!(trouble, Some(Trouble::Failed { .. })),
            "{trouble:?}"
        );

        tokio::time::sleep(EVERY).await;
        let (trouble, _) = counts
            .count(&in_namespaces(&["b"]), &clients, true, || None, unheld)
            .await;
        assert_eq!(
            trouble,
            Some(Trouble::Counted {
                failing: 1,
                refused: Vec::new()
            })
        );
        assert_eq!(reads(&fake).len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_named_scope_that_met_a_403_says_what_the_next_read_waits_for_once_the_person_names_other_namespaces()
     {
        let fake = Fake::default();
        fake.print_pods();
        fake.state()
            .forbidden
            .insert("/api/v1/namespaces/a/pods".to_owned());
        let clients = fake.clients(Budgets::default());
        let counts = Counts::default();
        counts
            .count(&in_namespaces(&["a"]), &clients, true, || None, unheld)
            .await;
        let held = counts.held(&in_namespaces(&["a"]), &clients, true, || None);
        assert!(matches!(
            held,
            Some(Trouble::Failed {
                until: TroubleUntil::NewClients,
                ..
            })
        ));
        let held = counts.held(&in_namespaces(&["b"]), &clients, true, || None);
        assert!(matches!(
            held,
            Some(Trouble::Failed {
                until: TroubleUntil::NextRead,
                ..
            })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_403_holds_for_the_same_namespaces_whether_the_scope_names_them_or_the_hub_kept_them()
    {
        let kept_a = || Some(vec!["a".to_owned()]);
        for (first, then) in [
            (in_namespaces(&["a"]), all_namespaces()),
            (all_namespaces(), in_namespaces(&["a"])),
        ] {
            let fake = Fake::default();
            fake.print_pods();
            fake.state()
                .forbidden
                .insert("/api/v1/namespaces/a/pods".to_owned());
            let clients = fake.clients(Budgets::default());
            let counts = Counts::default();
            counts.count(&first, &clients, true, kept_a, unheld).await;
            let read = reads(&fake).len();

            tokio::time::sleep(EVERY).await;
            let (trouble, _) = counts.count(&then, &clients, true, kept_a, unheld).await;
            assert!(
                matches!(
                    trouble,
                    Some(Trouble::Failed {
                        until: TroubleUntil::NewClients,
                        ..
                    })
                ),
                "{trouble:?}"
            );
            assert_eq!(reads(&fake).len(), read);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn more_than_thirty_namespaces_allowed_are_not_read_and_say_whose_they_are() {
        let (fake, _hub, clients) = refused_cluster_wide(&[]).await;
        let counts = Counts::default();
        let (trouble, _) = counts
            .count(
                &all_namespaces(),
                &clients,
                true,
                || Some((0..=NAMESPACES).map(|at| format!("ns-{at:02}")).collect()),
                unheld,
            )
            .await;
        assert_eq!(
            trouble,
            Some(Trouble::TooManyNamespaces {
                namespaces: 31,
                limit: 30,
                allowed: true
            })
        );
        assert!(reads(&fake).is_empty());
    }
}
