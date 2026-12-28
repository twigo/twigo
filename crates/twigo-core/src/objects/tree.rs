//! An open object's tree (ARCHITECTURE 5.3): what its owner references name, and what it owns at
//! every depth, read while the Tree part is shown. A kind is followed once, while an object of the
//! tree may own objects of it, and a row's health is what the list of its kind says of it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use futures::FutureExt;
use serde_json::Value;
use twigo_cache::hub::{Delta, Hub, Query, RowFormat, Subscription, Through, pods_join, refused};
use twigo_cache::owners::Owners;
use twigo_cache::request::Selectors;
use twigo_cache::table::Row;
use twigo_cache::view::Judge;
use twigo_extension::Extensions;
use twigo_ipc::{
    ErrorCode, IpcError, ObjectRef, OwnedObject, OwnerRef, Parts, PodsJoin, Tree, UnreadHealth,
    UnreadKind, ViewState,
};
use twigo_kinds::{Kind, PODS, REPLICA_SETS};

use super::{Target, moved};
use crate::actions::{kind_words, plural};
use crate::owned::{OwnedKind, is_known, owned_kinds};
use crate::served::{Following, Served};

#[cfg(test)]
thread_local! {
    /// The walks made on this thread, which a test of one runtime counts.
    static WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A kind that an object of the tree may own, followed.
struct Followed {
    owned: OwnedKind,
    /// Its rows, as a Table where its list has a health and else as metadata, or the hub's
    /// refusal to read them.
    rows: Result<Subscription<Row>, IpcError>,
    /// What says a row's health, none for a kind whose list has none.
    judge: Option<Judge>,
    /// How its rows stood at the last look, none before the first.
    stood: Option<Stood>,
}

impl Followed {
    fn is(&self, kind: &Kind) -> bool {
        self.owned.is(kind.group, kind.kind)
    }
}

#[derive(PartialEq)]
struct Stood {
    status: ViewState,
    parts: Parts,
    settled: bool,
}

/// What the tree of an object reads while its part is shown.
pub(super) struct Follower {
    uid: Arc<str>,
    owners: Vec<OwnerRef>,
    /// The context's discovery, followed while an extension says what a kind of the tree owns.
    served: Option<Served>,
    /// The extensions the kinds were followed with.
    set: Arc<Extensions>,
    kinds: Vec<Followed>,
    /// Which workloads have pods that fail or wait, from the pods and ReplicaSets of the tree.
    pods: Owners,
    /// The next look makes the tree whether or not its rows moved.
    stale: bool,
}

impl Follower {
    pub(super) fn new(
        uid: Arc<str>,
        object: &Value,
        namespace: Option<&str>,
        set: &Arc<Extensions>,
    ) -> Self {
        Self {
            uid,
            owners: owners(object, namespace),
            served: None,
            set: Arc::clone(set),
            kinds: Vec::new(),
            pods: Owners::default(),
            stale: true,
        }
    }

    /// The tree before anything that the object owns is read.
    pub(super) fn unread(&self) -> Tree {
        Tree {
            root: self.uid.to_string(),
            owners: self.owners.clone(),
            ..Tree::default()
        }
    }

    /// Completes once discovery answers otherwise than it did.
    pub(super) async fn changed(&mut self) {
        match &mut self.served {
            Some(served) => served.changed().await,
            None => std::future::pending().await,
        }
        self.stale = true;
    }

    /// The tree, where the rows, the object, when `object_changed`, or the extensions may have made
    /// it another than the last look did.
    pub(super) async fn look(
        &mut self,
        object: &Value,
        object_changed: bool,
        set: &Arc<Extensions>,
        discovery: &(dyn Fn() -> Following + Send + Sync),
        hub: &Hub,
        target: &Target,
    ) -> Option<Tree> {
        let mut stale = std::mem::take(&mut self.stale);
        if object_changed {
            let owners = owners(object, target.namespace.as_deref());
            stale |= owners != self.owners;
            self.owners = owners;
        }
        if !Arc::ptr_eq(&self.set, set) {
            self.set = Arc::clone(set);
            for followed in &mut self.kinds {
                if let Some(judge) = &mut followed.judge {
                    let resource = &followed.owned.resource;
                    judge.told_by(set.health(
                        &resource.group,
                        &resource.resource,
                        &resource.version,
                    ));
                }
            }
            stale = true;
        }
        stale |= self.drain();
        if !stale {
            return None;
        }

        // A tree is told only of the kinds it was walked with, so that no object of a kind that was
        // let go stays in it.
        let (owned, unknown, health_unread) = loop {
            let (owned, reached, health_unread) = self.walk();
            let (wanted, unknown) = self.wanted(object, reached, discovery, target);
            let held = self.kinds.len();
            if !self.follow(wanted, hub, target).await {
                break (owned, unknown, health_unread);
            }
            // What was let go a moment ago, or is shown elsewhere, is read already and goes into
            // this tree; for the rest a look comes by itself.
            self.drain();
            if self.kinds.len() <= held || !self.settled() {
                self.stale = true;
                return None;
            }
        };

        let mut unavailable: Vec<UnreadKind> = self
            .kinds
            .iter()
            .filter_map(|followed| {
                let error = match &followed.rows {
                    Ok(_) => left_out(&followed.owned.kind, followed.stood.as_ref()?),
                    Err(error) => Some(error.clone()),
                }?;
                Some(UnreadKind {
                    group: followed.owned.resource.group.clone(),
                    kind: followed.owned.kind.clone(),
                    error,
                })
            })
            .collect();
        unavailable.extend(unknown);
        unavailable.sort_by(|a, b| (&a.kind, &a.group).cmp(&(&b.kind, &b.group)));

        let (group, _) = twigo_kinds::group_version(object);
        let kind = object["kind"].as_str().unwrap_or_default();
        Some(Tree {
            root: self.uid.to_string(),
            owners: self.owners.clone(),
            unsaid: !is_known(&self.set, group, kind),
            owned,
            unavailable,
            health_unread,
            listed: self.settled()
                && self
                    .served
                    .as_ref()
                    .is_none_or(|served| served.answer().is_some()),
        })
    }

    /// Each kind has been read or refused.
    fn settled(&self) -> bool {
        self.kinds.iter().all(|followed| {
            followed.rows.is_err() || followed.stood.as_ref().is_some_and(|stood| stood.settled)
        })
    }

    /// The kinds that the open object and those of the tree, at the places `reached` in `kinds`,
    /// may own, and those of them that discovery failed to find.
    fn wanted(
        &mut self,
        object: &Value,
        reached: HashSet<usize>,
        discovery: &(dyn Fn() -> Following + Send + Sync),
        target: &Target,
    ) -> (Vec<OwnedKind>, Vec<UnreadKind>) {
        let (group, _) = twigo_kinds::group_version(object);
        let owner_kinds: Vec<(String, String, bool)> = std::iter::once((
            group.to_owned(),
            object["kind"].as_str().unwrap_or_default().to_owned(),
            target.namespace.is_some(),
        ))
        .chain(reached.into_iter().map(|at| {
            let owned = &self.kinds[at].owned;
            let resource = &owned.resource;
            (
                resource.group.clone(),
                owned.kind.clone(),
                resource.namespaced,
            )
        }))
        .collect();
        let said: Vec<_> = owner_kinds
            .iter()
            .map(|(group, kind, _)| self.set.owns(group, kind).unwrap_or_default())
            .collect();
        if said.iter().all(Vec::is_empty) {
            self.served = None;
        } else if self.served.is_none() {
            let mut served = Served::new(discovery());
            // What the context's follower holds already is known at once.
            let _ = served.changed().now_or_never();
            self.served = Some(served);
        }
        let answer = self.served.as_ref().and_then(Served::answer);
        let resources = answer.and_then(Result::ok).unwrap_or_default();
        let mut wanted: Vec<OwnedKind> = Vec::new();
        for ((group, kind, namespaced), said) in owner_kinds.iter().zip(&said) {
            let made = twigo_kinds::by_kind(group, kind).map_or(&[][..], |kind| kind.makes);
            for owned in owned_kinds(made, said, resources, *namespaced) {
                if !wanted
                    .iter()
                    .any(|one| one.is(&owned.resource.group, &owned.kind))
                {
                    wanted.push(owned);
                }
            }
        }
        let mut unknown: Vec<UnreadKind> = Vec::new();
        if let Some(Err(error)) = answer {
            for said in said.iter().flatten() {
                let known = wanted.iter().any(|one| one.is(&said.group, &said.kind))
                    || unknown
                        .iter()
                        .any(|unread| unread.group == said.group && unread.kind == said.kind);
                if !known {
                    unknown.push(UnreadKind {
                        group: said.group.clone(),
                        kind: said.kind.clone(),
                        error: error.clone(),
                    });
                }
            }
        }
        (wanted, unknown)
    }

    /// Takes in what changed in each kind's rows, and says whether any did.
    fn drain(&mut self) -> bool {
        let mut drained = false;
        for followed in &mut self.kinds {
            let Ok(rows) = &followed.rows else {
                continue;
            };
            let shown = rows.drain_shown(false);
            drained |= moved(&shown.delta);
            if followed.is(&PODS) {
                self.pods.pods(&shown.delta);
            } else if followed.is(&REPLICA_SETS) {
                self.pods.replica_sets(&shown.delta);
            }
            let stood = Some(Stood {
                settled: shown.settled(),
                status: shown.status,
                parts: shown.parts,
            });
            drained |= stood != followed.stood;
            followed.stood = stood;
        }
        drained
    }

    /// Whether the pods, and the ReplicaSets where `kinds` names them, are read, as a list of a
    /// kind that joins them says of its join.
    fn joined(&self, kinds: &[Kind]) -> PodsJoin {
        let read = self
            .kinds
            .iter()
            .filter(|followed| kinds.iter().any(|kind| followed.is(kind)));
        if let Some(error) = read
            .clone()
            .find_map(|followed| followed.rows.as_ref().err())
        {
            return PodsJoin::Refused {
                error: error.clone(),
            };
        }
        pods_join(
            read.filter_map(|followed| followed.stood.as_ref())
                .map(|stood| (&stood.status, &stood.parts)),
        )
    }

    /// What the open object owns at every depth, each object once, an owner before what it owns,
    /// the places in `kinds` of those the tree has objects of, and whose health an extension's rule
    /// could not tell.
    fn walk(&mut self) -> (Vec<OwnedObject>, HashSet<usize>, Vec<UnreadHealth>) {
        #[cfg(test)]
        WALKS.with(|walks| walks.set(walks.get() + 1));
        let direct = self.joined(&[PODS]);
        let through_sets = self.joined(&[PODS, REPLICA_SETS]);
        for followed in &mut self.kinds {
            if let Some(judge) = &mut followed.judge {
                let joined = judge.through().map(|through| match through {
                    Through::Directly | Through::Owners => direct.clone(),
                    Through::Itself | Through::ReplicaSets => through_sets.clone(),
                });
                let columns = followed.rows.as_ref().ok().and_then(Subscription::columns);
                judge.follow(columns, joined);
            }
        }

        let rows: Vec<(usize, Vec<Arc<Row>>)> = self
            .kinds
            .iter()
            .enumerate()
            .filter_map(|(at, followed)| Some((at, followed.rows.as_ref().ok()?.shown_items())))
            .collect();
        let mut by_owner: HashMap<&str, Vec<(usize, &Arc<Row>)>> = HashMap::new();
        for (at, rows) in &rows {
            for row in rows {
                for owner in &row.meta.owners {
                    by_owner.entry(&owner.uid).or_default().push((*at, row));
                }
            }
        }
        let mut placed: HashSet<&str> = HashSet::from([&*self.uid]);
        let mut queue: VecDeque<&str> = VecDeque::from([&*self.uid]);
        let mut found: Vec<(usize, &Arc<Row>, &str)> = Vec::new();
        while let Some(owner) = queue.pop_front() {
            let Some(mut children) = by_owner.remove(owner) else {
                continue;
            };
            let key = |&(at, row): &(usize, &Arc<Row>)| {
                let owned = &self.kinds[at].owned;
                (
                    &*owned.kind,
                    &*owned.resource.group,
                    row.meta.namespace.clone(),
                    row.meta.name.clone(),
                )
            };
            children.sort_by_cached_key(key);
            for (at, row) in children {
                if let Some(uid) = row.meta.uid.as_deref()
                    && placed.insert(uid)
                {
                    queue.push_back(uid);
                    found.push((at, row, uid));
                }
            }
        }

        let owned = found
            .iter()
            .map(|&(at, row, uid)| {
                let followed = &mut self.kinds[at];
                let (health, status) = followed
                    .judge
                    .as_mut()
                    .map_or((None, None), |judge| judge.of(row, &self.pods));
                OwnedObject {
                    uid: uid.to_owned(),
                    target: ObjectRef {
                        group: followed.owned.resource.group.clone(),
                        version: followed.owned.resource.version.clone(),
                        kind: followed.owned.kind.clone(),
                        namespace: row.meta.namespace.as_deref().map(str::to_owned),
                        name: row.meta.name.to_string(),
                    },
                    owners: row
                        .meta
                        .owners
                        .iter()
                        .filter(|owner| placed.contains(&*owner.uid))
                        .map(|owner| owner.uid.to_string())
                        .collect(),
                    health,
                    status,
                    created: row.meta.created_at().map(|created| created.to_string()),
                }
            })
            .collect();
        let mut health_unread: Vec<UnreadHealth> = self
            .kinds
            .iter_mut()
            .filter_map(|followed| {
                let judge = followed.judge.as_mut()?;
                judge.retain(|uid| placed.contains(uid));
                Some(UnreadHealth {
                    unread: judge.health_unread()?,
                    group: followed.owned.resource.group.clone(),
                    kind: followed.owned.kind.clone(),
                })
            })
            .collect();
        health_unread.sort_by(|a, b| (&a.kind, &a.group).cmp(&(&b.kind, &b.group)));
        (
            owned,
            found.iter().map(|&(at, ..)| at).collect(),
            health_unread,
        )
    }

    /// Follows the `wanted` kinds and lets go of the others, and says whether they are other ones
    /// than were followed. A kind that stays keeps its subscription unless its format changes.
    async fn follow(&mut self, wanted: Vec<OwnedKind>, hub: &Hub, target: &Target) -> bool {
        let mut kinds = Vec::with_capacity(wanted.len());
        let mut others = false;
        for owned in wanted {
            let resource = &owned.resource;
            let told = self
                .set
                .health(&resource.group, &resource.resource, &resource.version);
            let judge = Judge::new(&resource.group, &resource.resource, told);
            let held = self.kinds.iter().position(|followed| {
                followed.owned == owned && followed.judge.is_some() == judge.is_some()
            });
            if let Some(at) = held {
                kinds.push(self.kinds.swap_remove(at));
                continue;
            }
            others = true;
            let query = Query {
                context: target.context.clone(),
                resource: resource.clone(),
                format: if judge.is_some() {
                    RowFormat::Table
                } else {
                    RowFormat::Metadata
                },
                namespaces: target.namespace.clone().into_iter().collect(),
                selectors: Selectors::default(),
            };
            kinds.push(Followed {
                rows: hub.rows(query).await,
                owned,
                judge,
                stood: None,
            });
        }
        for gone in std::mem::replace(&mut self.kinds, kinds) {
            others = true;
            let none = Delta::Reset {
                rows: Vec::new(),
                columns: None,
            };
            if gone.is(&PODS) {
                self.pods.pods(&none);
            } else if gone.is(&REPLICA_SETS) {
                self.pods.replica_sets(&none);
            }
        }
        others
    }
}

/// Why the objects of a kind are not all known: the cluster refuses them, or those of some
/// namespaces, or the person may list them in others alone.
fn left_out(kind: &str, stood: &Stood) -> Option<IpcError> {
    if let Some(error) = stood.status.refusal() {
        return Some(error);
    }
    let several = |count: usize| match count {
        1 => "1 namespace".to_owned(),
        count => format!("{count} namespaces"),
    };
    let omitted = (stood.parts.omitted > 0).then(|| {
        let kinds = plural(&kind_words(kind));
        let within = several(stood.parts.omitted as usize);
        IpcError::new(
            ErrorCode::ServerForbidden,
            format!("These credentials may not list {kinds} in {within}."),
        )
    });
    let mut parts = refused(&stood.parts);
    if let Some((namespace, mut error)) = parts.next() {
        let within = match parts.count() {
            0 => format!("the namespace {namespace}"),
            others => several(others + 1),
        };
        let omitted = omitted.map_or_else(String::new, |error| format!("{} ", error.message));
        error.message = format!("{omitted}In {within}: {}", error.message);
        return Some(error);
    }
    omitted
}

fn owners(object: &Value, namespace: Option<&str>) -> Vec<OwnerRef> {
    object["metadata"]["ownerReferences"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|owner| {
            let (group, version) = twigo_kinds::group_version(owner);
            Some(OwnerRef {
                target: ObjectRef {
                    group: group.to_owned(),
                    version: version.to_owned(),
                    kind: owner["kind"].as_str()?.to_owned(),
                    namespace: namespace.map(str::to_owned),
                    name: owner["name"].as_str()?.to_owned(),
                },
                controller: owner["controller"].as_bool() == Some(true),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
