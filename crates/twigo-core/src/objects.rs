//! Open objects (ARCHITECTURE 3.6, 4.3): an Object upstream for each, and
//! while their views show them its events and the objects it owns. The
//! object is described into the Overview document and sent in batches with
//! flow control, as lists are (3.5), by the flush kernel.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, join_all};
use futures::stream::{FuturesUnordered, StreamExt};
use jiff::Timestamp;
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};
use twigo_cache::flush::{Batches, Running};
use twigo_cache::hub::{Delta, Hub, Join, Query, RowFormat, Subscription, Through};
use twigo_cache::metrics::{Kind, Opening, Reader, Sample, Scope, Update};
use twigo_cache::object::{Object, ObjectDecoder};
use twigo_cache::once::{self, Jobs};
use twigo_cache::owners::{Changed, Owners};
use twigo_cache::request::{Collection, Format, Selectors, field_value};
use twigo_cache::store::RowKey;
use twigo_cache::table::{Cell, Column, ColumnKind, Row};
use twigo_describe::{
    Controlled, Fact, Found, Input, Need, Printed, Unwell, absent, usage, waiting,
};
use twigo_extension::Extensions;
use twigo_ipc::{
    Block, ErrorCode, EventList, History, IpcError, MetricsState, ObjectBatch, ObjectEvent,
    ObjectParts, ObjectRef, Overview, PodsJoin, Related, RelatedObject, UnreadKind, Usage,
    ViewState,
};
use twigo_kinds::{EVENTS, Scope as ListScope};
use twigo_kube::client::Clients;

use crate::actions::{kind_words, plural};
use crate::last_line::{self, Instance};
use crate::owned::{OwnedKind, owned_kinds};
use crate::served::{Following, Served};
use crate::usage::{figures, subject};

#[cfg(test)]
thread_local! {
    /// The objects parsed on this thread, which a test of one runtime counts.
    static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// An open object: dropping it ends its task and its upstreams.
pub struct Opened {
    context: Arc<str>,
    /// What the webview asked for since the task last looked: the parts it shows.
    running: Running<Option<ObjectParts>>,
    latest: Arc<Latest>,
}

/// The object as last listed, for the values a view asks for.
type Latest = Mutex<Option<Arc<Object>>>;

/// Where an open object lives.
pub(crate) struct Target {
    pub context: String,
    pub namespace: Option<String>,
}

/// What the core lends an open object beside the hub.
pub(crate) struct Lent {
    pub last_lines: Arc<last_line::Cache>,
    /// The extensions in use, which its page follows.
    pub extensions: watch::Receiver<Arc<Extensions>>,
    /// The context's discovery, followed anew each time it is asked for.
    pub discovery: Box<dyn Fn() -> Following + Send + Sync>,
}

#[cfg(test)]
impl Default for Lent {
    fn default() -> Self {
        Self {
            last_lines: Arc::default(),
            extensions: watch::channel(Arc::default()).1,
            discovery: Box::new(|| Box::pin(std::future::pending())),
        }
    }
}

/// How often a page that reads the time is made anew.
const AGAIN: Duration = Duration::from_secs(60);

impl Opened {
    pub(crate) fn spawn(
        hub: Hub,
        target: Target,
        object: Subscription<Object>,
        parts: ObjectParts,
        metrics: Option<Opening>,
        lent: Lent,
        send: impl FnMut(ObjectBatch) -> bool + Send + 'static,
    ) -> Self {
        let context = target.context.as_str().into();
        let latest = Arc::new(Latest::default());
        let open = Open::new(
            hub,
            target,
            object,
            parts,
            metrics,
            lent,
            Arc::clone(&latest),
        );
        Self {
            context,
            running: Running::spawn("object", open, send),
            latest,
        }
    }

    /// The context it lives in.
    pub(crate) fn context(&self) -> &str {
        &self.context
    }

    /// The object as last listed, read when asked, after it closes too.
    pub(crate) fn reading(&self) -> Reading {
        Reading(Arc::clone(&self.latest))
    }

    pub fn set_parts(&self, parts: ObjectParts) {
        self.running.ask(|asked| *asked = Some(parts));
    }

    pub fn ack(&self, seq: u32) {
        self.running.ack(seq);
    }

    /// The values of a ConfigMap's keys: None for a key it lacks or holds
    /// as binary data. A Secret's values stay in Rust (ARCHITECTURE 3.6).
    pub fn values(&self, keys: &[String]) -> Result<Vec<Option<String>>, IpcError> {
        values_of(&self.reading().json()?, keys)
    }
}

/// An open object's latest listing.
#[derive(Clone)]
pub(crate) struct Reading(Arc<Latest>);

impl Reading {
    pub(crate) fn json(&self) -> Result<Value, IpcError> {
        let latest = self.0.lock().expect("object lock").clone();
        let object = latest
            .ok_or_else(|| IpcError::new(ErrorCode::ObjectNotListed, "the object is not listed"))?;
        serde_json::from_str(object.json.get()).map_err(|error| {
            IpcError::new(
                ErrorCode::AnswerUndecodable,
                format!("the object does not parse: {error}"),
            )
        })
    }
}

/// A ConfigMap's text values; any other kind's refused, a Secret's above all,
/// and a ConfigMap's that holds a Helm release.
fn values_of(object: &Value, keys: &[String]) -> Result<Vec<Option<String>>, IpcError> {
    if object["apiVersion"] != "v1"
        || object["kind"] != "ConfigMap"
        || twigo_redact::holds_helm_release(object)
    {
        return Err(IpcError::new(
            ErrorCode::ObjectValuesWithheld,
            "only a ConfigMap's values are sent".to_owned(),
        ));
    }
    Ok(keys
        .iter()
        .map(|key| object["data"][key].as_str().map(str::to_owned))
        .collect())
}

/// What a batch should carry once its part is shown.
#[derive(Default)]
struct Dirty {
    overview: bool,
    manifest: bool,
    events: bool,
    related: bool,
    usage: bool,
    history: bool,
}

impl Dirty {
    fn all() -> Self {
        Dirty {
            overview: true,
            manifest: true,
            events: true,
            related: true,
            usage: true,
            history: true,
        }
    }
}

struct Used {
    sample: Option<Arc<Sample>>,
    uid: Option<Arc<str>>,
    state: MetricsState,
    served: bool,
    /// The scope that serves the object has answered or failed once, and the object has stayed
    /// served since: a replaced request leaves it answered, so its figures wait for the new one.
    answered: bool,
    /// The context serves the resource, whether or not the object exists.
    api: bool,
    /// Its APIService exists and lists no resources: discovery knows it without a request.
    stale: bool,
    /// What the scope that serves the object last failed with, said while no answer has come.
    remembered: Option<MetricsState>,
    /// A usage was sent that the webview may still draw.
    offered: bool,
}

impl Used {
    fn new() -> Self {
        Self {
            sample: None,
            uid: None,
            state: MetricsState::Ready,
            served: false,
            answered: false,
            api: false,
            stale: false,
            remembered: None,
            offered: false,
        }
    }

    /// Whether anything the batch carries changed.
    fn read(&mut self, reader: &mut Reader, object: Option<&Object>, shown: bool) -> bool {
        self.read_from(reader, object, shown, Reader::read)
    }

    /// `read` is how the board is read once the reader's scopes are set, which a test replaces
    /// to put an answer between the check and the drain.
    fn read_from(
        &mut self,
        reader: &mut Reader,
        object: Option<&Object>,
        shown: bool,
        read: impl FnOnce(&Reader) -> (bool, Update),
    ) -> bool {
        let kind = reader.kind();
        let api = reader.api();
        let serves = api.columns(kind);
        let served = serves && object.is_some();
        let key = object.map(|object| {
            (
                object.meta.namespace.clone().unwrap_or_default(),
                object.meta.name.clone(),
            )
        });
        let wants = match (&key, shown && served, kind) {
            (Some((namespace, name)), true, Kind::Pods) => HashSet::from([Scope::Named {
                namespace: namespace.clone(),
                name: name.clone(),
            }]),
            (Some(_), true, Kind::Nodes) => HashSet::from([Scope::Cluster]),
            _ => HashSet::new(),
        };
        let reading = !wants.is_empty();
        reader.want_unasked(wants);
        let (settled, update) = read(reader);
        let uid = object.and_then(|object| object.meta.uid.clone());
        // An answer that lands between the check and the drain is in the update, not in `settled`.
        let answered = (served && self.answered && uid == self.uid)
            || (reading && (settled || update.state.is_some()));
        let mut sample = self.sample.clone().filter(|_| uid == self.uid);
        if let Some((namespace, name)) = &key {
            for reset in &update.resets {
                sample = reset.samples.get(namespace, name).cloned();
            }
            // A cluster-wide request that fails tells every key it held that it has none, which
            // says nothing of an object whose own request, asked anew, has not answered.
            for change in &update.changes {
                if change.namespace == *namespace
                    && change.name == *name
                    && (change.sample.is_some() || update.state.is_some())
                {
                    sample = change.sample.clone();
                }
            }
        } else {
            sample = None;
        }
        let state = update.state.unwrap_or(self.state);
        if update.state.is_some_and(|said| said != MetricsState::Ready) {
            sample = None;
        }
        let changed = sample != self.sample
            || state != self.state
            || served != self.served
            || answered != self.answered
            || api.stale() != self.stale
            || update.remembered != self.remembered;
        *self = Self {
            sample,
            uid,
            state,
            served,
            answered,
            api: serves,
            stale: api.stale(),
            remembered: update.remembered,
            offered: self.offered,
        };
        changed
    }

    /// The answer's usage, else what is known without one: a stale API's `unavailable`, then the
    /// failure the scope ended in last, else that the figures are waited for.
    fn said(&self, kind: Kind, object: &Value) -> Usage {
        let subject = subject(kind);
        match (self.answered, self.stale, self.remembered) {
            (true, _, _) => usage(
                subject,
                object,
                self.sample.as_deref().map(figures).as_ref(),
                self.state,
            ),
            (false, true, _) => usage(subject, object, None, MetricsState::Unavailable),
            (false, false, Some(refused)) => usage(subject, object, None, refused),
            (false, false, None) => waiting(subject, object),
        }
    }
}

/// The events, owned objects and facts held for the object with `uid`.
struct Around {
    uid: Arc<str>,
    events: Option<Subscription<Object>>,
    owned: Option<Owns>,
    /// What its describer needs, while the Overview part is asked, which the page
    /// does on every view.
    facts: Option<Vec<Held>>,
    /// The pods of its namespace, while the Overview part is asked, where its kind owns pods.
    pods: Option<PodRows>,
    /// What its revisions are listed from, while the History part is asked.
    revisions: Option<Vec<Held>>,
}

/// What the object owns, followed while the Related part is shown.
#[derive(Default)]
struct Owns {
    /// The context's discovery, followed while an extension says what the object's kind owns.
    served: Option<Served>,
    /// The rows of each kind it may own that the context serves.
    kinds: Vec<(OwnedKind, Result<Subscription<Row>, IpcError>)>,
}

/// What a look at [`Owns`] found.
#[derive(Default)]
struct Looked {
    /// The kinds followed or their rows changed since the last look.
    moved: bool,
    unread: Vec<UnreadKind>,
    listed: bool,
}

impl Owns {
    /// Follows each kind the object may own and reads what changed.
    async fn look(
        &mut self,
        object: &Value,
        set: &Extensions,
        discovery: &(dyn Fn() -> Following + Send + Sync),
        hub: &Hub,
        target: &Target,
    ) -> Looked {
        let (group, _) = twigo_kinds::group_version(object);
        let kind = object["kind"].as_str().unwrap_or_default();
        let said = set.owns(group, kind);
        if said.is_empty() {
            self.served = None;
        } else if self.served.is_none() {
            self.served = Some(Served::new(discovery()));
        }
        let answer = self.served.as_ref().and_then(Served::answer);
        let made = twigo_kinds::by_kind(group, kind).map_or(&[][..], |kind| kind.makes);
        let resources = answer.and_then(Result::ok).unwrap_or_default();
        let wanted = owned_kinds(made, &said, resources, target.namespace.is_some());
        let same = wanted.iter().eq(self.kinds.iter().map(|(kind, _)| kind));
        if !same {
            // The new subscriptions are taken before the old go, so a kind that stays keeps
            // its upstream.
            let mut kinds = Vec::with_capacity(wanted.len());
            for owned in wanted {
                let query = Query {
                    context: target.context.clone(),
                    resource: owned.resource.clone(),
                    format: RowFormat::Metadata,
                    namespaces: target.namespace.clone().into_iter().collect(),
                    selectors: Selectors::default(),
                };
                kinds.push((owned, hub.rows(query).await));
            }
            self.kinds = kinds;
        }
        let mut looked = Looked {
            moved: !same,
            unread: Vec::new(),
            listed: self.served.is_none() || answer.is_some(),
        };
        for (owned, rows) in &self.kinds {
            let refusal = match rows {
                Ok(rows) => {
                    looked.moved |= drained(rows);
                    let refusal = rows.shown_state().refusal();
                    looked.listed &= rows.listed() || refusal.is_some();
                    refusal.or_else(|| left_out(&owned.kind, rows.omitted()))
                }
                Err(error) => Some(error.clone()),
            };
            looked.unread.extend(refusal.map(|error| UnreadKind {
                group: owned.resource.group.clone(),
                kind: owned.kind.clone(),
                error,
            }));
        }
        if let Some(Err(error)) = answer {
            let unknown = said.iter().filter(|said| {
                !self
                    .kinds
                    .iter()
                    .any(|(owned, _)| owned.is(&said.group, &said.kind))
            });
            looked.unread.extend(unknown.map(|said| UnreadKind {
                group: said.group.clone(),
                kind: said.kind.clone(),
                error: error.clone(),
            }));
        }
        looked
    }

    fn owned_by(&self, uid: &str) -> Vec<RelatedObject> {
        let mut owned: Vec<RelatedObject> = self
            .kinds
            .iter()
            .filter_map(|(kind, rows)| Some((kind, rows.as_ref().ok()?)))
            .flat_map(|(kind, rows)| {
                rows.items().into_iter().filter_map(move |row| {
                    let owner = row.meta.owners.iter().find(|owner| &*owner.uid == uid)?;
                    Some(RelatedObject {
                        target: ObjectRef {
                            group: kind.resource.group.clone(),
                            version: kind.resource.version.clone(),
                            kind: kind.kind.clone(),
                            namespace: row.meta.namespace.as_deref().map(str::to_owned),
                            name: row.meta.name.to_string(),
                        },
                        controller: owner.controller,
                    })
                })
            })
            .collect();
        owned.sort_by(|a, b| {
            let (a, b) = (&a.target, &b.target);
            (&a.kind, &a.group, &a.namespace, &a.name).cmp(&(
                &b.kind,
                &b.group,
                &b.namespace,
                &b.name,
            ))
        });
        owned
    }
}

/// Why the objects of a kind are not all known where the person may list it in some namespaces
/// alone.
fn left_out(kind: &str, namespaces: u32) -> Option<IpcError> {
    let kinds = plural(&kind_words(kind));
    let within = match namespaces {
        0 => return None,
        1 => "1 namespace".to_owned(),
        several => format!("{several} namespaces"),
    };
    Some(IpcError::new(
        ErrorCode::ServerForbidden,
        format!("These credentials may not list {kinds} in {within}."),
    ))
}

/// The namespace's pods, and where the page's kind has pods a ReplicaSet may have replaced its
/// ReplicaSets, read through the hub's join as a list of the kind reads them, and which of the
/// pods fail or wait.
struct PodRows {
    join: Join,
    owners: Owners,
    /// The uids of the controllers whose pods the page tells of: its object and the object's
    /// ReplicaSets.
    watched: HashSet<Arc<str>>,
    /// The uids of the pods of `watched` that neither fail nor wait, as the page last told them.
    well: HashSet<Arc<str>>,
    /// Whether the page was not told yet, or what the pods say changed since it was last told, and
    /// what the join reads was not yet listed or refused to tell it.
    unsent: bool,
    /// Why the pods were not read, as the page last read it.
    unread: Option<String>,
}

/// What the page tells its describer of the pods of its namespace.
#[derive(Debug, Clone, Default, PartialEq)]
struct Pods {
    controlled: Vec<Controlled>,
    /// Why they were not read: the refusal's message.
    unread: Option<String>,
}

/// A need of the object's describer, followed, and what it found so far.
struct Held {
    need: Need,
    /// The hub's refusal, which `found` then says.
    objects: Result<Subscription<Object>, IpcError>,
    found: Option<Found>,
}

struct Open {
    hub: Hub,
    target: Target,
    object: Subscription<Object>,
    parts: ObjectParts,
    opening: Option<Opening>,
    latest: Arc<Latest>,
    metrics: Option<Reader>,
    status: Option<ViewState>,
    exists: bool,
    dirty: Dirty,
    current: Option<Arc<Object>>,
    parsed: Option<Arc<Value>>,
    columns: Option<Arc<[Column]>>,
    around: Option<Around>,
    events: Arc<EventList>,
    related: Related,
    facts: Vec<Fact>,
    /// The pods of its workload's namespace that fail or wait once they are read, or why they
    /// were not.
    pods: Pods,
    /// Its revisions once listed, for the History part.
    history: Option<History>,
    last_lines: LastLines,
    used: Used,
    extensions: watch::Receiver<Arc<Extensions>>,
    /// The set the page is made with.
    set: Arc<Extensions>,
    discovery: Box<dyn Fn() -> Following + Send + Sync>,
    /// When a page that reads the time is due again.
    again: Option<Instant>,
}

impl Open {
    fn new(
        hub: Hub,
        target: Target,
        object: Subscription<Object>,
        parts: ObjectParts,
        opening: Option<Opening>,
        lent: Lent,
        latest: Arc<Latest>,
    ) -> Self {
        let Lent {
            last_lines,
            mut extensions,
            discovery,
        } = lent;
        let set = Arc::clone(&extensions.borrow_and_update());
        Self {
            hub,
            target,
            object,
            parts,
            opening,
            latest,
            metrics: None,
            status: None,
            exists: false,
            dirty: Dirty::all(),
            current: None,
            parsed: None,
            columns: None,
            around: None,
            events: Arc::default(),
            related: Related::default(),
            facts: Vec::new(),
            pods: Pods::default(),
            history: None,
            last_lines: LastLines::new(last_lines),
            used: Used::new(),
            extensions,
            set,
            discovery,
            again: None,
        }
    }

    /// Takes the set now in use, and makes the page again where it says something else of the
    /// object's kind.
    fn take_extensions(&mut self) {
        let set = Arc::clone(&self.extensions.borrow_and_update());
        if let Some(object) = &self.parsed {
            let said = |set| {
                twigo_describe::kinds(object, set)
                    .map(Arc::as_ptr)
                    .collect::<Vec<_>>()
            };
            self.dirty.overview |= said(&set) != said(&self.set);
        }
        self.set = set;
    }
}

impl Batches for Open {
    type Asked = Option<ObjectParts>;
    type Batch = ObjectBatch;

    fn take(&mut self, asked: Option<ObjectParts>) -> bool {
        if let Some(asked) = asked {
            self.dirty.overview |= asked.overview && !self.parts.overview;
            self.dirty.manifest |= asked.manifest && !self.parts.manifest;
            self.dirty.events |= asked.events && !self.parts.events;
            self.dirty.related |= asked.related && !self.parts.related;
            self.dirty.usage |= asked.usage && !self.parts.usage;
            self.dirty.history |= asked.history && !self.parts.history;
            self.parts = asked;
        }
        false
    }

    async fn wake(&mut self) {
        let again = self.again;
        let due = async {
            match again {
                Some(again) => sleep_until(again).await,
                None => std::future::pending().await,
            }
        };
        let extensions = &mut self.extensions;
        let changed = async {
            if extensions.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        let served = self
            .around
            .as_mut()
            .and_then(|held| held.owned.as_mut())
            .and_then(|owns| owns.served.as_mut());
        let discovered = async {
            match served {
                Some(served) => served.changed().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = self.last_lines.arrive() => self.dirty.overview = true,
            () = due => {
                self.again = None;
                self.dirty.overview = true;
            }
            () = changed => self.take_extensions(),
            () = discovered => {}
        }
    }

    async fn batch(&mut self, seq: u32) -> Option<ObjectBatch> {
        let state = self.object.shown_state();
        let changed = match self.object.drain() {
            Delta::Reset {
                rows,
                columns: read,
            } => {
                self.columns = read.or_else(|| self.object.columns());
                self.current = rows.into_iter().next();
                true
            }
            Delta::Changed { upserted, removed } => {
                if let Some(last) = upserted.into_iter().last() {
                    self.current = Some(last);
                    true
                } else if !removed.is_empty() {
                    self.current = None;
                    true
                } else {
                    false
                }
            }
        };
        if changed {
            self.columns = self.object.columns().or(self.columns.take());
            *self.latest.lock().expect("object lock") = self.current.clone();
            #[cfg(test)]
            PARSES.with(|parses| parses.set(parses.get() + 1));
            self.parsed = self
                .current
                .as_deref()
                .and_then(|object| serde_json::from_str(object.json.get()).ok())
                .map(Arc::new);
            self.dirty = Dirty {
                events: self.dirty.events,
                related: self.dirty.related,
                history: self.dirty.history,
                ..Dirty::all()
            };
        }

        let wants_events = self.parts.overview || self.parts.events;
        let uid = self
            .current
            .as_ref()
            .and_then(|object| object.meta.uid.clone());
        if self.around.as_ref().map(|held| &held.uid) != uid.as_ref() {
            self.around = None;
            self.events = Arc::default();
            self.related = Related::default();
            self.facts = Vec::new();
            self.pods = Pods::default();
            self.history = None;
            self.dirty.overview = true;
            self.dirty.events = true;
            self.dirty.related = true;
            self.dirty.history = true;
        }
        if let (Some(uid), Some(json)) = (&uid, &self.parsed) {
            let held = self.around.get_or_insert_with(|| Around {
                uid: uid.clone(),
                events: None,
                owned: None,
                facts: None,
                pods: None,
                revisions: None,
            });
            if wants_events && held.events.is_none() {
                held.events = events_of(&self.hub, &self.target, json, uid).ok();
            } else if !wants_events && held.events.is_some() {
                held.events = None;
            }
            if !self.parts.related {
                held.owned = None;
            }
            if let Some(subscription) = &held.events {
                let unavailable = subscription.shown_state().refusal();
                let whole = subscription.listed();
                if drained(subscription)
                    || unavailable != self.events.unavailable
                    || whole != self.events.listed
                {
                    let mut listed: Vec<ObjectEvent> = subscription
                        .items()
                        .iter()
                        .filter_map(|event| serde_json::from_str(event.json.get()).ok())
                        .map(|event: Value| twigo_describe::event(&event))
                        .collect();
                    twigo_describe::newest_first(&mut listed);
                    self.events = Arc::new(EventList {
                        events: listed,
                        listed: whole,
                        unavailable,
                    });
                    self.dirty.overview = true;
                    self.dirty.events = true;
                }
            }
            let wanted = self.parts.overview.then(|| {
                let mut needs = twigo_describe::needs(json, &self.set);
                needs.extend(twigo_describe::pod_needs(json));
                needs
            });
            if let Some(found) =
                follow_needs(&mut held.facts, wanted, &self.hub, &self.target).await
            {
                self.facts = found;
                self.dirty.overview = true;
            }
            if let Some(pods) = follow_pods(
                &mut held.pods,
                self.parts.overview,
                json,
                uid,
                &self.hub,
                &self.target,
            )
            .filter(|pods| *pods != self.pods)
            {
                self.pods = pods;
                self.dirty.overview = true;
            }
            let source = self.parts.history.then(|| {
                twigo_describe::revisions::source(json)
                    .into_iter()
                    .collect()
            });
            let listed = follow_needs(&mut held.revisions, source, &self.hub, &self.target).await;
            if let Some(revisions) = held
                .revisions
                .as_deref()
                .filter(|_| listed.is_some() || changed)
            {
                self.history = history(json, revisions);
                self.dirty.history = true;
            }
            let anew = self.parts.related && held.owned.is_none();
            if anew {
                held.owned = Some(Owns::default());
            }
            let looked = match &mut held.owned {
                Some(owns) => {
                    owns.look(json, &self.set, &*self.discovery, &self.hub, &self.target)
                        .await
                }
                None => Looked::default(),
            };
            if anew
                || looked.moved
                || changed
                || looked.unread != self.related.unavailable
                || looked.listed != self.related.listed
            {
                self.related = Related {
                    owners: owners(json, self.target.namespace.as_deref()),
                    owned: held
                        .owned
                        .as_ref()
                        .map(|owns| owns.owned_by(uid))
                        .unwrap_or_default(),
                    unavailable: looked.unread,
                    listed: looked.listed,
                };
                self.dirty.related = true;
            }
        }

        if let Some(pending) = &mut self.opening
            && let Some(reader) = pending.now_or_never()
        {
            self.metrics = Some(reader);
            self.opening = None;
        }
        if let Some(reader) = &mut self.metrics {
            self.dirty.usage |= self
                .used
                .read(reader, self.current.as_deref(), self.parts.usage);
        }
        let usage_shown = self.parts.usage && self.used.served;
        let usage_withdrawn = self.parts.usage && self.used.offered && !self.used.api;
        let status_changed = self.status.as_ref() != Some(&state);
        let due = status_changed
            || (self.parts.overview && self.dirty.overview)
            || (self.parts.manifest && self.dirty.manifest)
            || (self.parts.events && self.dirty.events)
            || (self.parts.related && self.dirty.related)
            || (usage_shown && self.dirty.usage)
            || usage_withdrawn
            || (self.parts.history && self.dirty.history);
        if !due {
            return None;
        }
        let printed = match (&self.current, &self.columns) {
            (Some(object), Some(columns)) => printed(columns, &object.cells),
            _ => Vec::new(),
        };
        let used_by = self.metrics.as_ref().map(Reader::kind);
        let shown = Shown {
            parts: self.parts,
            dirty: &self.dirty,
            object: self.parsed.as_ref(),
            printed: &printed,
            events: &self.events,
            related: &self.related,
            facts: &self.facts,
            pods: &self.pods,
            history: self.history.as_ref(),
            extensions: &self.set,
            usage: if usage_withdrawn {
                Some(absent())
            } else {
                used_by
                    .zip(self.parsed.as_ref())
                    .filter(|_| usage_shown && self.dirty.usage)
                    .map(|(kind, object)| self.used.said(kind, object))
            },
        };
        let mut batch = shown.batch(seq, state.clone()).await;
        if let (Some(_), Some(json)) = (&batch.overview, &self.parsed) {
            let timed = twigo_describe::speaking(json, &self.set).any(|kind| kind.uses_now());
            self.again = timed.then(|| Instant::now() + AGAIN);
        }
        if let Some(sent) = &batch.usage {
            self.used.offered = sent.state != MetricsState::Absent;
        }
        if let (Some(overview), Some(json), Some(uid)) = (&mut batch.overview, &self.parsed, &uid) {
            self.last_lines
                .fill(overview, json, uid, &self.hub, &self.target);
        }
        self.dirty.overview &= !self.parts.overview;
        self.dirty.manifest &= !self.parts.manifest;
        self.dirty.events &= !self.parts.events;
        self.dirty.related &= !self.parts.related;
        self.dirty.usage &= !usage_shown;
        self.dirty.history &= !self.parts.history;
        self.status = Some(state);
        self.exists = batch.exists;
        Some(batch)
    }

    fn ended(&mut self, seq: u32, _asked: &mut Option<ObjectParts>) -> ObjectBatch {
        ObjectBatch {
            seq,
            status: ViewState::Error {
                error: IpcError::panicked("this object's page"),
            },
            exists: self.exists,
            overview: None,
            manifest: None,
            events: None,
            related: None,
            usage: None,
            history: None,
        }
    }
}

/// The last lines of the instances that a pod's findings name, which the core reads once each
/// for every page and attention that shows them (`last_line::Cache`); the reads are polled here,
/// so they end with the page.
struct LastLines {
    cache: Arc<last_line::Cache>,
    asked: HashSet<Instance>,
    pending: FuturesUnordered<BoxFuture<'static, Instance>>,
}

impl LastLines {
    fn new(cache: Arc<last_line::Cache>) -> Self {
        Self {
            cache,
            asked: HashSet::new(),
            pending: FuturesUnordered::new(),
        }
    }

    /// Gives each container finding with a previous instance the last line
    /// read, and asks for those not read yet.
    fn fill(
        &mut self,
        overview: &mut Overview,
        pod: &Value,
        uid: &str,
        hub: &Hub,
        target: &Target,
    ) {
        let findings = overview
            .sections
            .iter_mut()
            .flat_map(|section| &mut section.blocks)
            .filter_map(|block| match block {
                Block::Diagnostics { findings } => Some(findings),
                _ => None,
            })
            .flatten();
        for finding in findings {
            let Some(logs) = finding.logs.as_mut().filter(|logs| logs.previous) else {
                continue;
            };
            let instance = Instance {
                context: target.context.clone(),
                uid: uid.into(),
                container: logs.container.clone(),
                restarts: restarts(pod, &logs.container),
                running: status(pod, &logs.container)
                    .is_some_and(|status| status["state"]["running"].is_object()),
            };
            if let Some(line) = self.cache.of(&instance) {
                logs.last_line = line;
                continue;
            }
            let (Some(namespace), Some(name)) =
                (&target.namespace, pod["metadata"]["name"].as_str())
            else {
                continue;
            };
            if self.asked.insert(instance.clone()) {
                let read = self.cache.read(hub, instance.clone(), namespace, name);
                self.pending.push(
                    async move {
                        drop(read.await);
                        instance
                    }
                    .boxed(),
                );
            }
        }
    }

    /// Completes once a read has answered, which a later [`LastLines::fill`] shows; a read the
    /// cluster did not answer for now is asked again at the next fill. Pending while none is on
    /// its way.
    async fn arrive(&mut self) {
        loop {
            let Some(instance) = self.pending.next().await else {
                return std::future::pending().await;
            };
            self.asked.remove(&instance);
            if self.cache.of(&instance).is_some() {
                return;
            }
        }
    }
}

fn status<'a>(pod: &'a Value, container: &str) -> Option<&'a Value> {
    ["containerStatuses", "initContainerStatuses"]
        .iter()
        .flat_map(|key| pod["status"][key].as_array().into_iter().flatten())
        .find(|status| status["name"] == container)
}

fn restarts(pod: &Value, container: &str) -> u64 {
    status(pod, container)
        .and_then(|status| status["restartCount"].as_u64())
        .unwrap_or_default()
}

/// What a batch is made of.
struct Shown<'a> {
    parts: ObjectParts,
    dirty: &'a Dirty,
    object: Option<&'a Arc<Value>>,
    printed: &'a [Printed],
    events: &'a Arc<EventList>,
    related: &'a Related,
    facts: &'a [Fact],
    pods: &'a Pods,
    history: Option<&'a History>,
    usage: Option<Usage>,
    extensions: &'a Arc<Extensions>,
}

impl Shown<'_> {
    /// Carries each part that is shown and changed since it was last sent.
    async fn batch(&self, seq: u32, status: ViewState) -> ObjectBatch {
        let Shown {
            parts,
            dirty,
            object,
            printed,
            events,
            related,
            facts,
            pods,
            history,
            usage,
            extensions,
        } = self;
        let shown = match object {
            Some(object) if parts.overview && dirty.overview => {
                Some(page(object, printed, events, facts, pods, extensions).await)
            }
            _ => None,
        };
        ObjectBatch {
            seq,
            status,
            exists: object.is_some(),
            overview: shown,
            manifest: object
                .filter(|_| parts.manifest && dirty.manifest)
                .map(|object| twigo_redact::for_view(Value::clone(object)).to_string()),
            events: (parts.events && dirty.events).then(|| EventList::clone(events)),
            related: (parts.related && dirty.related).then(|| (*related).clone()),
            usage: usage.clone(),
            history: history.filter(|_| parts.history && dirty.history).cloned(),
        }
    }
}

/// The Overview of an object, as the object page shows it and an MCP client
/// reads it.
pub(crate) fn overview(input: Input<'_>) -> Overview {
    let mut overview = twigo_describe::describe(input);
    overview.header.generated = twigo_cache::meta::generated_in(&input.object["metadata"]);
    overview
}

/// [`overview`] for the object page, made on the blocking pool, since the expressions of an
/// extension may take 100 ms of their thread and more.
async fn page(
    object: &Arc<Value>,
    printed: &[Printed],
    events: &Arc<EventList>,
    facts: &[Fact],
    pods: &Pods,
    extensions: &Arc<Extensions>,
) -> Overview {
    let (object, printed, events) = (Arc::clone(object), printed.to_vec(), Arc::clone(events));
    let (facts, pods, extensions) = (facts.to_vec(), pods.clone(), Arc::clone(extensions));
    twigo_panic::blocking(move || {
        overview(Input {
            object: &object,
            printed: &printed,
            events: &events,
            facts: &facts,
            pods: &pods.controlled,
            pods_unread: pods.unread.as_deref(),
            extensions: &extensions,
            now: Timestamp::now(),
            agent: false,
        })
    })
    .await
}

/// Holds the namespace's pods through the hub's join while the Overview part is asked, for an
/// object of a kind that owns pods, and says those of the object and of its ReplicaSets by
/// controller, those that fail or wait and for a Deployment the uids of the others: when which fail
/// or wait changes, and for a Deployment at any change of one of those pods, once what the join
/// reads has listed or been refused, so a pod that fails and that its ReplicaSet replaced is no
/// pod of theirs that fails; or why they were not read, where the cluster refused them or the
/// ReplicaSets. None until then, and nothing where its kind owns no pods.
fn follow_pods(
    held: &mut Option<PodRows>,
    shown: bool,
    object: &Value,
    uid: &str,
    hub: &Hub,
    target: &Target,
) -> Option<Pods> {
    let (group, _) = twigo_kinds::group_version(object);
    let joined = object["kind"]
        .as_str()
        .and_then(|kind| twigo_kinds::by_kind(group, kind))
        .and_then(|kind| Some((kind, Through::of(group, kind.plural)?)));
    let (Some(namespace), Some((kind, through))) =
        (target.namespace.as_ref().filter(|_| shown), joined)
    else {
        return held.take().map(|_| Pods::default());
    };
    let pods = held.get_or_insert_with(|| {
        let rows = Query {
            context: target.context.clone(),
            resource: kind.resource(),
            format: RowFormat::Table,
            namespaces: vec![namespace.clone()],
            selectors: Selectors::default(),
        };
        PodRows {
            join: hub.join(&rows, through),
            owners: Owners::default(),
            watched: HashSet::from([uid.into()]),
            well: HashSet::new(),
            unsent: true,
            unread: None,
        }
    });
    let read = pods.join.read();
    let mut changed = Changed::new();
    if let Some(replica_sets) = &read.replica_sets {
        changed.extend(pods.owners.replica_sets(replica_sets));
        if moved(replica_sets) {
            let watched = std::iter::once(uid.into())
                .chain(
                    pods.owners
                        .replica_sets_of(uid)
                        .filter_map(|replica_set| replica_set.meta.uid.clone()),
                )
                .collect();
            pods.unsent |= watched != pods.watched;
            pods.watched = watched;
        }
    }
    if let Some(delta) = &read.pods {
        changed.extend(pods.owners.pods(delta));
    }
    let unread = match read.state {
        PodsJoin::Refused { error } => Some(error.message),
        PodsJoin::RefusedIn { namespaces, error } if namespaces.contains(namespace) => {
            Some(error.message)
        }
        PodsJoin::Read | PodsJoin::PastShare | PodsJoin::RefusedIn { .. } => None,
    };
    pods.unsent |= unread != pods.unread;
    pods.unread = unread;
    let counts_events = object["kind"] == "Deployment";
    let stirred = counts_events
        && match &read.pods {
            Some(Delta::Reset { .. }) => true,
            Some(Delta::Changed { upserted, removed }) => {
                upserted.iter().any(|pod| {
                    twigo_cache::owners::controller(&pod.meta)
                        .is_some_and(|controller| pods.watched.contains(controller))
                        || pod
                            .meta
                            .uid
                            .as_ref()
                            .is_some_and(|uid| pods.well.contains(uid))
                }) || removed
                    .iter()
                    .any(|key| matches!(key, RowKey::Uid(uid) if pods.well.contains(uid)))
            }
            None => false,
        };
    pods.unsent |= stirred || changed.iter().any(|uid| pods.watched.contains(uid));
    (pods.unsent && read.settled).then(|| {
        pods.unsent = false;
        if let Some(unread) = &pods.unread {
            pods.well = HashSet::new();
            return Pods {
                controlled: Vec::new(),
                unread: Some(unread.clone()),
            };
        }
        let running = if counts_events {
            pods.join
                .pods()
                .map(Subscription::items)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let told = controlled(&pods.owners, &running, |uid| pods.watched.contains(uid));
        pods.well = told
            .iter()
            .flat_map(|told| &told.well)
            .map(|uid| uid.as_str().into())
            .collect();
        Pods {
            controlled: told,
            unread: None,
        }
    })
}

/// The pods that fail or wait, by controller, as the describers read them, and the uids of the
/// pods of `rows` that do neither, for the controllers that `watched` says.
pub fn controlled(
    owners: &Owners,
    rows: &[Arc<Row>],
    watched: impl Fn(&str) -> bool,
) -> Vec<Controlled> {
    let mut unwell: HashMap<&str, Vec<Unwell>> = HashMap::new();
    for (uid, controller, restarts) in owners.unwell() {
        if watched(controller) {
            unwell.entry(controller).or_default().push(Unwell {
                uid: uid.to_owned(),
                restarts,
            });
        }
    }
    let mut well: HashMap<&str, Vec<String>> = HashMap::new();
    for pod in rows {
        if let (Some(uid), Some(controller)) =
            (&pod.meta.uid, twigo_cache::owners::controller(&pod.meta))
            && watched(controller)
            && !owners.is_unwell(uid)
        {
            well.entry(controller).or_default().push(uid.to_string());
        }
    }
    let mut controlled: Vec<Controlled> = owners
        .tallies()
        .filter(|(uid, _)| watched(uid))
        .map(|(uid, tally)| Controlled {
            controller: uid.to_owned(),
            failing: tally.failing,
            waiting: tally.waiting,
            status: tally
                .failing_status()
                .map(|(status, count)| (status.to_owned(), count)),
            pods: unwell.remove(uid).unwrap_or_default(),
            well: well.remove(uid).unwrap_or_default(),
        })
        .collect();
    controlled.extend(well.into_iter().map(|(uid, well)| Controlled {
        controller: uid.to_owned(),
        failing: 0,
        waiting: 0,
        status: None,
        pods: Vec::new(),
        well,
    }));
    controlled.sort_by(|a, b| a.controller.cmp(&b.controller));
    for controlled in &mut controlled {
        controlled.pods.sort_by(|a, b| a.uid.cmp(&b.uid));
        controlled.well.sort();
    }
    controlled
}

pub(crate) fn moved<T>(delta: &Delta<T>) -> bool {
    match delta {
        Delta::Reset { .. } => true,
        Delta::Changed { upserted, removed } => !upserted.is_empty() || !removed.is_empty(),
    }
}

/// Drains a subscription, saying whether anything changed.
fn drained<T: twigo_cache::store::Item>(subscription: &Subscription<T>) -> bool {
    moved(&subscription.drain())
}

/// The cells the server printed for the object, as text: Name, Namespace
/// and Age are the metadata section's, and empty cells and the printers'
/// `<none>` say nothing.
pub fn printed(columns: &[Column], cells: &[Cell]) -> Vec<Printed> {
    columns
        .iter()
        .zip(cells)
        .filter(|(column, _)| {
            column.kind != ColumnKind::Age
                && &*column.format != "name"
                && !column.name.eq_ignore_ascii_case("namespace")
        })
        .filter_map(|(column, cell)| {
            let value = match cell {
                Cell::Null | Cell::Age => return None,
                Cell::Bool(value) => value.to_string(),
                Cell::Int(value) => value.to_string(),
                Cell::Number(value) => value.to_string(),
                Cell::Text(text) if text.is_empty() || &**text == "<none>" => return None,
                Cell::Text(text) => text.to_string(),
            };
            Some(Printed {
                column: column.name.to_string(),
                value,
            })
        })
        .collect()
}

/// The object's events through events.k8s.io, whose field selectors read
/// `regarding.*` as `involvedObject.*` (kubernetes v1.37.0,
/// `pkg/apis/events/v1/conversion.go`). A node's come by kind and name,
/// since the kubelet reports its name as its uid; a mirror pod's by the uid
/// of the pod it mirrors, as kubectl describe reads them.
fn events_of(
    hub: &Hub,
    target: &Target,
    object: &Value,
    uid: &str,
) -> Result<Subscription<Object>, IpcError> {
    hub.selected(
        &target.context,
        EVENTS.resource(),
        target.namespace.clone(),
        Selectors {
            field: Some(events_selector(object, uid)),
            label: None,
        },
    )
}

pub(crate) fn events_selector(object: &Value, uid: &str) -> String {
    if object["apiVersion"] == "v1" && object["kind"] == "Node" {
        format!(
            "regarding.kind=Node,regarding.name={}",
            field_value(object["metadata"]["name"].as_str().unwrap_or_default())
        )
    } else {
        let mirrored = object["metadata"]["annotations"]["kubernetes.io/config.mirror"].as_str();
        regarding(mirrored.unwrap_or(uid))
    }
}

pub(crate) fn regarding(uid: &str) -> String {
    format!("regarding.uid={}", field_value(uid))
}

/// Follows each need; one the hub refuses, as when it names no resource
/// it can request, is unavailable at once.
fn needs_of(hub: &Hub, target: &Target, needs: Vec<Need>) -> Vec<Held> {
    needs
        .into_iter()
        .map(|need| {
            let objects = hub.selected(
                &target.context,
                need.resource.clone(),
                need.namespace.clone(),
                Selectors {
                    field: need.field_selector.clone(),
                    label: need.label_selector.clone(),
                },
            );
            let found = objects.as_ref().err().map(|error| Found::Unavailable {
                message: error.message.clone(),
            });
            Held {
                need,
                objects,
                found,
            }
        })
        .collect()
}

/// Holds the needs `wanted` while the Overview part is asked, which the page
/// does on every view, None letting them go, and reads what they found: the
/// facts when they changed, or when the needs are held anew, so what a need the
/// hub refused already says goes out at once.
async fn follow_needs(
    held: &mut Option<Vec<Held>>,
    wanted: Option<Vec<Need>>,
    hub: &Hub,
    target: &Target,
) -> Option<Vec<Fact>> {
    let Some(wanted) = wanted else {
        *held = None;
        return None;
    };
    let current = held
        .as_ref()
        .is_some_and(|held| held.iter().map(|held| &held.need).eq(wanted.iter()));
    let anew = !current;
    if anew {
        *held = Some(needs_of(hub, target, wanted));
    }
    let needs = held.as_mut()?;
    (found(needs).await || anew).then(|| facts_of(needs))
}

/// What the needs found so far, for the describer.
fn facts_of(needs: &[Held]) -> Vec<Fact> {
    needs
        .iter()
        .filter_map(|held| {
            Some(Fact {
                need: held.need.clone(),
                found: held.found.clone()?,
            })
        })
        .collect()
}

/// Reads what each need found since the last look, saying whether any
/// changed.
async fn found(needs: &mut [Held]) -> bool {
    join_all(needs.iter_mut().map(look)).await.contains(&true)
}

/// Reads what one need found since the last look, saying whether that
/// changed: its objects once listed, or why they cannot be. They are parsed on the blocking pool,
/// since what an extension reads may be all the pods of a cluster.
async fn look(held: &mut Held) -> bool {
    let Ok(objects) = &held.objects else {
        return false;
    };
    let moved = drained(objects);
    let found = if let Some(message) = objects.shown_state().refusal() {
        Some(Found::Unavailable {
            message: message.message,
        })
    } else if objects.listed() {
        if !moved && matches!(held.found, Some(Found::Listed { .. })) {
            return false;
        }
        let items = objects.items();
        let parsed = twigo_panic::blocking(move || {
            let parsed = items
                .iter()
                .filter_map(|object| serde_json::from_str(object.json.get()).ok());
            by_name(parsed.collect())
        });
        Some(Found::Listed {
            objects: Arc::new(parsed.await),
        })
    } else {
        None
    };
    let changed = found != held.found;
    if changed {
        held.found = found;
    }
    changed
}

/// A workload's revisions as its one source found them: none until it is
/// listed, and why not where the cluster refuses it.
fn history(workload: &Value, source: &[Held]) -> Option<History> {
    let held = source.first()?;
    let refused = match &held.objects {
        Ok(objects) => objects.shown_state().refusal(),
        Err(error) => Some(error.clone()),
    };
    match (refused, &held.found) {
        (Some(problem), _) => Some(History {
            revisions: Vec::new(),
            problem: Some(problem),
        }),
        (None, Some(Found::Listed { objects })) => Some(History {
            revisions: twigo_describe::revisions::revisions(workload, objects),
            problem: None,
        }),
        (None, _) => None,
    }
}

/// Every object of the collection at `path` that `selectors` pick, read once with its whole
/// JSON, each page decoded as a job of `jobs`.
pub(crate) async fn read_whole(
    clients: &Clients,
    path: &str,
    selectors: Selectors,
    jobs: &impl Jobs,
) -> Result<Vec<Object>, IpcError> {
    let collection = Collection {
        path,
        format: Format::Object,
        selectors: &selectors,
    };
    let mut decoder = ObjectDecoder::new();
    let read = once::paged_in(clients, &collection, &mut decoder, usize::MAX, jobs).await?;
    Ok(read.items)
}

/// What each of a describer's needs reads once, all at once.
pub(crate) async fn read_needs(
    clients: &Clients,
    needs: Vec<Need>,
    jobs: &impl Jobs,
) -> Vec<(Need, Result<Vec<Object>, IpcError>)> {
    let reads = needs.into_iter().map(|need| async move {
        let scope = need
            .namespace
            .clone()
            .map_or(ListScope::Cluster, ListScope::Namespace);
        let path = need.resource.path(&scope);
        let selectors = Selectors {
            field: need.field_selector.clone(),
            label: need.label_selector.clone(),
        };
        let read = read_whole(clients, &path, selectors, jobs).await;
        (need, read)
    });
    join_all(reads).await
}

/// What the read of `need` found, as a describer takes it: its objects, each
/// shown to `seen` first, in [`by_name`]'s order.
pub(crate) fn fact(
    need: Need,
    read: Result<Vec<Object>, IpcError>,
    seen: impl FnMut(&mut Value),
) -> Fact {
    let found = match read {
        Ok(read) => {
            let mut objects = values(read);
            objects.iter_mut().for_each(seen);
            Found::Listed {
                objects: Arc::new(by_name(objects)),
            }
        }
        Err(error) => Found::Unavailable {
            message: error.message,
        },
    };
    Fact { need, found }
}

/// Each of `objects` that is JSON, parsed.
pub(crate) fn values(objects: Vec<Object>) -> Vec<Value> {
    objects
        .iter()
        .filter_map(|object| serde_json::from_str(object.json.get()).ok())
        .collect()
}

/// Objects in the order the describers' fixtures record them, by namespace
/// and name, rather than the store's, which a relist reshuffles.
pub(crate) fn by_name(mut objects: Vec<Value>) -> Vec<Value> {
    objects.sort_by(|a, b| {
        let key = |object: &Value| {
            (
                object["metadata"]["namespace"].as_str().map(str::to_owned),
                object["metadata"]["name"].as_str().map(str::to_owned),
            )
        };
        key(a).cmp(&key(b))
    });
    objects
}

fn owners(object: &Value, namespace: Option<&str>) -> Vec<RelatedObject> {
    object["metadata"]["ownerReferences"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|owner| {
            let (group, version) = twigo_kinds::group_version(owner);
            Some(RelatedObject {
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
mod crashing;
#[cfg(test)]
mod extended;
#[cfg(test)]
mod metered;
#[cfg(test)]
mod owning;

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::sync::mpsc;
    use twigo_ipc::ErrorKind;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn an_open_object_is_parsed_when_it_changes_and_not_while_it_rests() {
        let (fake, (hub, _clients), object) = listed_object();
        let (sender, mut batches) = mpsc::unbounded_channel();
        let opened = Opened::spawn(
            hub,
            target(),
            object,
            ObjectParts {
                overview: true,
                manifest: true,
                events: false,
                related: false,
                usage: false,
                history: false,
            },
            None,
            Lent::default(),
            move |batch| sender.send(batch).is_ok(),
        );
        let rest = async |batches: &mut mpsc::UnboundedReceiver<ObjectBatch>| {
            while let Ok(Some(batch)) =
                tokio::time::timeout(std::time::Duration::from_secs(1), batches.recv()).await
            {
                opened.ack(batch.seq);
            }
            let rested = PARSES.with(|parses| parses.get());
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            assert_eq!(PARSES.with(|parses| parses.get()), rested);
            rested
        };
        let listed = rest(&mut batches).await;

        fake.put(
            "",
            "pods",
            Some("a"),
            json!({ "kind": "Pod", "apiVersion": "v1", "metadata": { "name": "p1", "namespace": "a", "labels": { "app": "web" } } }),
        );
        assert_eq!(rest(&mut batches).await, listed + 1);
    }

    fn listed_object() -> (
        twigo_cache::fake::Fake,
        (Hub, Arc<twigo_kube::client::Clients>),
        Subscription<Object>,
    ) {
        let fake = twigo_cache::fake::Fake::default();
        fake.add("pods", Some("a"), "p1");
        let (hub, clients) = fake.hub(twigo_kube::client::Budgets::default());
        let object = hub
            .object(
                "kind-test",
                twigo_kinds::PODS.resource(),
                Some("a".to_owned()),
                "p1",
            )
            .unwrap();
        (fake, (hub, clients), object)
    }

    fn target() -> Target {
        Target {
            context: "kind-test".to_owned(),
            namespace: Some("a".to_owned()),
        }
    }

    const SHOWN: ObjectParts = ObjectParts {
        overview: true,
        manifest: true,
        events: true,
        related: true,
        usage: false,
        history: false,
    };

    const HIDDEN: ObjectParts = ObjectParts {
        overview: false,
        manifest: false,
        events: false,
        related: false,
        usage: false,
        history: false,
    };

    #[tokio::test(start_paused = true)]
    async fn a_part_shown_again_goes_again() {
        let (_fake, (hub, _clients), object) = listed_object();
        let (sender, mut batches) = mpsc::unbounded_channel();
        let opened = Opened::spawn(
            hub,
            target(),
            object,
            SHOWN,
            None,
            Lent::default(),
            move |batch| sender.send(batch).is_ok(),
        );
        let mut settle = async || {
            let mut sent = Vec::new();
            while let Ok(Some(batch)) =
                tokio::time::timeout(std::time::Duration::from_secs(1), batches.recv()).await
            {
                opened.ack(batch.seq);
                sent.push(batch);
            }
            sent
        };
        settle().await;
        opened.set_parts(HIDDEN);
        settle().await;
        opened.set_parts(SHOWN);
        let again = settle().await;
        assert!(
            again.iter().any(|batch| batch.manifest.is_some())
                && again.iter().any(|batch| batch.related.is_some()),
            "{again:?}"
        );

        opened.set_parts(ObjectParts {
            overview: false,
            ..SHOWN
        });
        settle().await;
        opened.set_parts(SHOWN);
        let again = settle().await;
        assert!(again.iter().any(|batch| batch.overview.is_some()));

        opened.set_parts(ObjectParts {
            events: false,
            ..SHOWN
        });
        settle().await;
        opened.set_parts(SHOWN);
        let again = settle().await;
        assert!(again.iter().any(|batch| batch.events.is_some()));
    }

    fn stamped(line: &str) -> String {
        format!("2026-12-04T10:00:00.000000000Z {line}\n")
    }

    fn pod_restarted(restarts: u64) -> Value {
        json!({
            "metadata": { "name": "api-0" },
            "status": { "containerStatuses": [{ "name": "api", "restartCount": restarts }] },
        })
    }

    fn crashed_overview() -> Overview {
        Overview {
            header: twigo_ipc::Header::default(),
            sections: vec![twigo_ipc::Section {
                id: "core.diagnostics".to_owned(),
                title: "Diagnostics".to_owned(),
                summary: Vec::new(),
                tone: None,
                fold: twigo_ipc::Fold::Open,
                blocks: vec![Block::Diagnostics {
                    findings: vec![twigo_ipc::Finding {
                        tone: twigo_ipc::Tone::Danger,
                        title: "Container api keeps crashing".to_owned(),
                        detail: Vec::new(),
                        message: None,
                        logs: Some(twigo_ipc::FindingLogs {
                            container: "api".to_owned(),
                            previous: true,
                            last_line: None,
                        }),
                    }],
                }],
            }],
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_last_line_that_is_read_sends_the_overview_again() {
        let (fake, (hub, _clients), object) = listed_object();
        fake.log(stamped("panic: boom"));
        let mut open = Open::new(
            hub,
            target(),
            object,
            SHOWN,
            None,
            Lent::default(),
            Arc::default(),
        );
        open.dirty = Dirty::default();
        open.last_lines.fill(
            &mut crashed_overview(),
            &pod_restarted(3),
            "5c2f",
            &open.hub,
            &open.target,
        );
        open.wake().await;
        assert!(open.dirty.overview);
        let mut shown = crashed_overview();
        open.last_lines.fill(
            &mut shown,
            &pod_restarted(3),
            "5c2f",
            &open.hub,
            &open.target,
        );
        assert_eq!(line_of(&shown).as_deref(), Some("panic: boom"));
    }

    fn crashing_pod(touched: &str) -> Value {
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "name": "api-0",
                "namespace": "a",
                "uid": "5c2f",
                "labels": { "touched": touched },
            },
            "status": {
                "containerStatuses": [{
                    "name": "api",
                    "restartCount": 3,
                    "state": { "waiting": { "reason": "CrashLoopBackOff" } },
                    "lastState": { "terminated": { "exitCode": 2 } },
                }],
            },
        })
    }

    fn line_of(overview: &Overview) -> Option<String> {
        overview
            .sections
            .iter()
            .flat_map(|section| &section.blocks)
            .find_map(|block| match block {
                Block::Diagnostics { findings } => findings
                    .iter()
                    .find_map(|finding| finding.logs.as_ref())
                    .and_then(|logs| logs.last_line.clone()),
                _ => None,
            })
    }

    #[tokio::test(start_paused = true)]
    async fn a_last_line_the_cluster_did_not_answer_for_now_is_read_again_by_the_page() {
        let fake = twigo_cache::fake::Fake::default();
        fake.put("", "pods", Some("a"), crashing_pod("no"));
        fake.log(stamped("panic: boom"));
        let log = "/api/v1/namespaces/a/pods/api-0/log".to_owned();
        fake.state().no_endpoints.insert(log);
        let (hub, _clients) = fake.hub(twigo_kube::client::Budgets::default());
        let object = hub
            .object(
                "kind-test",
                twigo_kinds::PODS.resource(),
                Some("a".to_owned()),
                "api-0",
            )
            .unwrap();
        let (sender, mut batches) = mpsc::unbounded_channel();
        let opened = Opened::spawn(
            hub,
            target(),
            object,
            ObjectParts {
                overview: true,
                ..HIDDEN
            },
            None,
            Lent::default(),
            move |batch| sender.send(batch).is_ok(),
        );
        let mut lines = async || {
            let mut seen = Vec::new();
            while let Ok(Some(batch)) =
                tokio::time::timeout(std::time::Duration::from_secs(30), batches.recv()).await
            {
                opened.ack(batch.seq);
                seen.extend(batch.overview.as_ref().map(line_of));
            }
            seen
        };
        assert!(lines().await.iter().all(Option::is_none));
        let refused = fake.count("/log");
        assert!(refused >= 1);

        fake.state().no_endpoints.clear();
        fake.put("", "pods", Some("a"), crashing_pod("yes"));
        let seen = lines().await;
        assert_eq!(
            seen.last(),
            Some(&Some("panic: boom".to_owned())),
            "{seen:?}"
        );
        assert_eq!(fake.count("/log"), refused + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_object_that_panics_ends_with_a_batch_that_says_so_after_those_it_sent() {
        let (_fake, (hub, _clients), object) = listed_object();
        let opening: Opening = Box::pin(async {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            panic!("a metrics bug")
        });
        let (sender, mut batches) = mpsc::unbounded_channel();
        let opened = Opened::spawn(
            hub,
            target(),
            object,
            HIDDEN,
            Some(opening),
            Lent::default(),
            move |batch| sender.send(batch).is_ok(),
        );
        let mut sent = Vec::new();
        let last = loop {
            let batch = batches.recv().await.unwrap();
            if matches!(batch.status, ViewState::Error { .. }) {
                break batch;
            }
            opened.ack(batch.seq);
            sent.push((batch.seq, batch.exists));
        };
        let &(seq, exists) = sent.last().expect("it sent batches before it panicked");
        assert!(exists, "listed");
        assert_eq!((last.seq, last.exists), (seq + 1, exists));
        let ViewState::Error { error } = &last.status else {
            unreachable!()
        };
        assert_eq!(error.code, ErrorCode::InternalPanic);
    }

    #[tokio::test]
    async fn an_open_secret_sends_neither_its_values_nor_their_base64() {
        let secret = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": "db",
                "namespace": "payments",
                "uid": "5c2f",
                "annotations": {
                    "kubectl.kubernetes.io/last-applied-configuration":
                        "{\"data\":{\"password\":\"aHVudGVyMg==\"}}",
                },
                "managedFields": [{ "manager": "kubectl", "fieldsV1": { "f:data": {} } }],
            },
            "type": "Opaque",
            "data": { "password": "aHVudGVyMg==" },
        });
        let related = Related::default();
        let shown = Shown {
            parts: ObjectParts {
                overview: true,
                manifest: true,
                events: true,
                related: true,
                usage: false,
                history: false,
            },
            dirty: &Dirty::all(),
            object: Some(&Arc::new(secret)),
            printed: &[Printed {
                column: "Type".to_owned(),
                value: "Opaque".to_owned(),
            }],
            events: &Arc::default(),
            related: &related,
            facts: &[],
            pods: &Pods::default(),
            usage: None,
            history: None,
            extensions: &Arc::default(),
        };
        let batch = shown.batch(1, ViewState::Ready).await;
        assert!(batch.overview.is_some() && batch.manifest.is_some());
        let sent = serde_json::to_string(&batch).unwrap();
        assert!(sent.contains("password"), "the key is sent: {sent}");
        assert!(
            !sent.contains("hunter2") && !sent.contains("aHVudGVyMg"),
            "{sent}"
        );
    }

    #[tokio::test]
    async fn an_open_pods_header_says_where_its_name_was_generated_as_its_row_does() {
        let pod = json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "name": "api-7f9c8d6b5-x2kq9",
                "namespace": "payments",
                "generateName": "api-7f9c8d6b5-",
                "labels": { "pod-template-hash": "7f9c8d6b5" },
            },
        });
        let related = Related::default();
        let batch = Shown {
            parts: ObjectParts {
                overview: true,
                manifest: false,
                events: false,
                related: false,
                usage: false,
                history: false,
            },
            dirty: &Dirty::all(),
            object: Some(&Arc::new(pod)),
            printed: &[],
            events: &Arc::default(),
            related: &related,
            facts: &[],
            pods: &Pods::default(),
            usage: None,
            history: None,
            extensions: &Arc::default(),
        }
        .batch(1, ViewState::Ready)
        .await;
        assert_eq!(batch.overview.unwrap().header.generated, Some(4));
    }

    #[test]
    fn values_come_from_a_config_map_only() {
        let keys = [
            "password".to_owned(),
            "mode".to_owned(),
            "logo.png".to_owned(),
        ];
        let secret = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "data": { "password": "aHVudGVyMg==" },
        });
        let refused = values_of(&secret, &keys).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::Forbidden);
        let config = json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "data": { "mode": "fast" },
            "binaryData": { "logo.png": "iVBORw0KGgo=" },
        });
        assert_eq!(
            values_of(&config, &keys).unwrap(),
            [None, Some("fast".to_owned()), None]
        );
    }

    #[tokio::test]
    async fn a_config_map_that_holds_a_helm_release_shows_its_size_and_withholds_it() {
        let release = json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": "sh.helm.release.v1.gamma.v1",
                "namespace": "fmt-c",
                "labels": { "owner": "helm", "name": "gamma", "version": "1" },
                "annotations": {
                    "kubectl.kubernetes.io/last-applied-configuration":
                        "{\"data\":{\"release\":\"H4sIAAAAAAAC/5RU227bOBD9\"}}",
                },
            },
            "data": { "release": "H4sIAAAAAAAC/5RU227bOBD9" },
        });
        let related = Related::default();
        let batch = Shown {
            parts: ObjectParts {
                overview: true,
                manifest: true,
                events: false,
                related: false,
                usage: false,
                history: false,
            },
            dirty: &Dirty::all(),
            object: Some(&Arc::new(release.clone())),
            printed: &[],
            events: &Arc::default(),
            related: &related,
            facts: &[],
            pods: &Pods::default(),
            usage: None,
            history: None,
            extensions: &Arc::default(),
        }
        .batch(1, ViewState::Ready)
        .await;
        let manifest = batch.manifest.unwrap();
        assert!(
            manifest.contains("\"release\":\"<24 bytes>\""),
            "{manifest}"
        );
        let sent = serde_json::to_string(&batch.overview).unwrap();
        assert!(
            !sent.contains("H4sI") && !manifest.contains("H4sI"),
            "{sent}"
        );
        let refused = values_of(&release, &["release".to_owned()]).unwrap_err();
        assert_eq!(refused.code, ErrorCode::ObjectValuesWithheld);
    }

    #[tokio::test]
    async fn a_need_the_hub_refuses_reaches_the_describer_when_held() {
        let connect: twigo_cache::hub::Connect = Arc::new(|_context| {
            Box::pin(async {
                Err(twigo_cache::hub::ConnectError::new(
                    IpcError::new(ErrorCode::ConnectOther, "no cluster".to_owned()),
                    twigo_kube::errors::Class::Refused,
                ))
            })
        });
        let hub = Hub::new(connect);
        let target = Target {
            context: "kind-test".to_owned(),
            namespace: None,
        };
        let need = Need {
            resource: twigo_kinds::REPLICA_SETS.resource(),
            namespace: Some("a/b".to_owned()),
            field_selector: None,
            label_selector: None,
        };
        let mut held = None;
        let facts = follow_needs(&mut held, Some(vec![need.clone()]), &hub, &target)
            .await
            .expect("the refusal goes out when the need is held");
        let [
            Fact {
                need: found_for,
                found: Found::Unavailable { message },
            },
        ] = &facts[..]
        else {
            panic!("an unavailable fact: {facts:?}");
        };
        assert_eq!(found_for, &need);
        assert!(message.contains("a/b"), "{message}");
        assert_eq!(
            follow_needs(&mut held, Some(vec![need]), &hub, &target).await,
            None,
            "nothing new the next time"
        );
        assert_eq!(follow_needs(&mut held, None, &hub, &target).await, None);
        assert!(held.is_none(), "let go once the Overview hides");
    }

    #[tokio::test(start_paused = true)]
    async fn a_crashed_containers_last_line_is_read_once_per_restart() {
        let fake = twigo_cache::fake::Fake::default();
        fake.log(stamped("panic: boom"));
        let (hub, _clients) = fake.hub(twigo_kube::client::Budgets::default());
        let target = Target {
            context: "kind-test".to_owned(),
            namespace: Some("shop".to_owned()),
        };
        let mut lines = LastLines::new(Arc::default());
        let mut shown = crashed_overview();
        lines.fill(&mut shown, &pod_restarted(3), "5c2f", &hub, &target);
        assert_eq!(line_of(&shown), None);
        lines.arrive().await;

        let mut shown = crashed_overview();
        lines.fill(&mut shown, &pod_restarted(3), "5c2f", &hub, &target);
        assert_eq!(line_of(&shown).as_deref(), Some("panic: boom"));
        assert_eq!(fake.count("/log"), 1, "read once");

        let mut shown = crashed_overview();
        lines.fill(&mut shown, &pod_restarted(4), "5c2f", &hub, &target);
        assert_eq!(line_of(&shown), None);
        lines.arrive().await;
        assert_eq!(fake.count("/log"), 2, "read again after a restart");
    }

    #[test]
    fn events_are_selected_by_uid_a_node_by_name_and_a_mirror_pod_by_its_pod() {
        let pod = json!({ "apiVersion": "v1", "kind": "Pod", "metadata": { "name": "web" } });
        assert_eq!(events_selector(&pod, "5c2f"), "regarding.uid=5c2f");
        let mirror = json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "annotations": { "kubernetes.io/config.mirror": "a,b=c" } },
        });
        assert_eq!(events_selector(&mirror, "5c2f"), r"regarding.uid=a\,b\=c");
        let node = json!({ "apiVersion": "v1", "kind": "Node", "metadata": { "name": "n=1" } });
        assert_eq!(
            events_selector(&node, "9d1e"),
            r"regarding.kind=Node,regarding.name=n\=1"
        );
    }
}
