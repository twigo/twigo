//! What an MCP client reads (ARCHITECTURE 6.6): each call over the agent's
//! own clients, whose gate lets out only what the person's grant on the
//! context covers, and never waiting for a person.

mod cap;
mod drafting;
mod fields;
mod kinds;
mod releases;
mod schema;
mod secrets;
mod work;

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use jiff::Timestamp;
pub(crate) use kinds::Discoveries;
use serde::Serialize;
use serde_json::{Map, Value};
use twigo_cache::decode::Decode;
use twigo_cache::hub::{allows, authorized_in};
use twigo_cache::meta::Meta;
use twigo_cache::object::{Object, ObjectDecoder};
use twigo_cache::once::{self, Jobs};
use twigo_cache::request::{self, Collection, Format, Selectors};
use twigo_cache::table::{Cell, Column, TableDecoder};
use twigo_cache::view::{DfaFilter, Selector, TextFilter};
use twigo_describe::{Fact, Found, Input, Need, revisions};
use twigo_ipc::mcp::{
    AccessAnswer, AccessArgs, AccessResult, Answer, CHECKS, ContextEntry, ContextsArgs,
    ContextsResult, DescribeArgs, DescribeResult, DiffAction, DiffArgs, Event, EventsArgs,
    EventsResult, FIELD, FILTER, GetArgs, GetResult, GrantEntry, Header, LIMIT, ListArgs,
    ListResult, ListRow, LogBound, LogEntry, LogsArgs, LogsResult, MOST, NAME, NAMESPACE,
    NAMESPACES, OpenArgs, OpenResult, OpenView, REQUIREMENTS, Regarding, SELECTOR, SchemaArgs,
    SchemaResult, TIME, Truncated,
};
use twigo_ipc::{
    Access, BlockReason, Blocked, ContextAccess, DraftId, ErrorCode, EventList, Gvr, IpcError,
    LevelFilter, ListFilters, LogTarget, Mode, Namespaces, ObjectEvent, Opening, RequestClass,
};
use twigo_kinds::{EVENTS, Scope};
use twigo_kube::client::{Actor, Clients};
use twigo_panic::contain;
use twigo_policy::{Attributes, ClientId, ClusterDigest, Grant, McpCall, McpOutcome, McpTarget};
use twigo_redact::HeaderValues;
use twigo_sessions::logs::once::{self as logs, Bound, MAX_LIMIT, Once, Since};
use work::Masked;
pub(crate) use work::Work;

use crate::Core;
use crate::actions;
use crate::objects;
use crate::opening;

/// The reviews of an `access` call that are under way at once.
const REVIEWS: usize = 8;
/// The scopes past a list's limit asked at once whether they hold an item.
const PROBES: usize = 8;

/// One MCP client's reads, in one session of its agent's: each call is a
/// line of the audit log, and so is each call the MCP server refuses before
/// it reaches the core ([`Agent::refused`]). Each answers within the
/// characters an agent's client takes of one result.
pub struct Agent {
    core: Arc<Core>,
    /// None for an agent whose launch named no client Twigo could make.
    client: Option<ClientId>,
    session: u64,
}

/// What a call's audit line says that the call learns as it runs.
#[derive(Default)]
struct Noted {
    label: Option<String>,
    mode: Option<Mode>,
    cluster: Option<ClusterDigest>,
    masked: usize,
    diff: Option<&'static str>,
    draft: Option<DraftId>,
}

/// A call's audit line, written as the call ends, whatever ends it: one
/// whose future is dropped first, as when its agent cancels the request,
/// keeps the outcome it starts with.
struct Line<'a> {
    agent: &'a Agent,
    tool: &'a str,
    context: Option<&'a str>,
    targets: &'a [McpTarget<'a>],
    noted: Noted,
    outcome: McpOutcome,
}

impl Drop for Line<'_> {
    fn drop(&mut self) {
        self.agent.core.policy.audit().mcp(&McpCall {
            client: self.agent.client,
            label: self.noted.label.as_deref(),
            session: self.agent.session,
            tool: self.tool,
            context: self.context,
            cluster: self.noted.cluster,
            mode: self.noted.mode,
            targets: self.targets,
            outcome: self.outcome,
            diff: self.noted.diff,
            draft: self.noted.draft,
        });
    }
}

/// A context an agent reads, with its clients and its grant there.
struct Reach {
    header: Header,
    clients: Clients,
    grant: Grant,
}

impl Core {
    /// The reads of the MCP client `client` in its agent's session `session`;
    /// none where its launch named no client Twigo could make, whose every
    /// call answers that it is not connected.
    pub fn agent(self: &Arc<Self>, client: impl Into<Option<ClientId>>, session: u64) -> Agent {
        Agent {
            core: Arc::clone(self),
            client: client.into(),
            session,
        }
    }
}

/// What a call on `context` answers, which tells the agent to have the
/// person sign in where its clients would wait for them to.
fn signing_in<T>(context: &str, answered: Result<T, IpcError>) -> Result<T, IpcError> {
    answered.map_err(|error| match error.code {
        ErrorCode::CredentialsUntrusted | ErrorCode::CredentialsSignInNeeded => {
            IpcError::new(error.code, format!("sign in to {context} in Twigo"))
        }
        _ => error,
    })
}

/// A request that Twigo could not build of what an agent sent, such as a
/// name past a URI's limit, as the agent's mistake.
fn argued(error: IpcError) -> IpcError {
    match error.code {
        ErrorCode::InternalRequest => IpcError::new(ErrorCode::McpInvalidArgument, error.message),
        _ => error,
    }
}

impl Agent {
    /// The client these reads are for, if its launch named one.
    pub fn client(&self) -> Option<ClientId> {
        self.client
    }

    /// Every context of the catalog, with what this client may read in it.
    /// Nothing connects to answer: a context's cluster is there once Twigo
    /// built its clients. A [`ContextsResult`]'s JSON.
    pub async fn contexts(&self, _args: ContextsArgs) -> Result<Value, IpcError> {
        let items = |read: &Value| items(read, "contexts");
        self.call("contexts", None, &[], items, async |noted| {
            self.listed_contexts(noted).await
        })
        .await
    }

    /// The rows of a kind as the server's printer gives them, read once. A
    /// [`ListResult`]'s JSON.
    pub async fn list(&self, args: ListArgs) -> Result<Value, IpcError> {
        let targets: Vec<McpTarget<'_>> = if args.namespaces.is_empty() {
            vec![target(Some(&args.kind), None, None)]
        } else {
            args.namespaces
                .iter()
                .take(NAMESPACES)
                .map(|namespace| target(Some(&args.kind), Some(namespace), None))
                .collect()
        };
        let items = |read: &Value| items(read, "rows");
        self.call(
            "list",
            Some(&args.context),
            &targets,
            items,
            async |noted| self.listed(&args, noted).await,
        )
        .await
    }

    /// One object as the API server returns it, masked as the object page
    /// shows it, cut to the fields asked for. A [`GetResult`]'s JSON.
    pub async fn get(&self, args: GetArgs) -> Result<Value, IpcError> {
        let targets = [target(
            Some(&args.kind),
            args.namespace.as_deref(),
            Some(&args.name),
        )];
        self.call(
            "get",
            Some(&args.context),
            &targets,
            |_| 1,
            async |noted| self.got(&args, noted).await,
        )
        .await
    }

    /// What Twigo's object page says of one object, read once: what its
    /// describer needs and its events with this client's clients, and no
    /// container's last log line. A [`DescribeResult`]'s JSON.
    pub async fn describe(&self, args: DescribeArgs) -> Result<Value, IpcError> {
        let targets = [target(
            Some(&args.kind),
            args.namespace.as_deref(),
            Some(&args.name),
        )];
        self.call(
            "describe",
            Some(&args.context),
            &targets,
            |_| 1,
            async |noted| self.described(&args, noted).await,
        )
        .await
    }

    /// One object's events, or a namespace's, newest first. An
    /// [`EventsResult`]'s JSON.
    pub async fn events(&self, args: EventsArgs) -> Result<Value, IpcError> {
        let targets = [target(
            args.kind.as_deref(),
            args.namespace.as_deref(),
            args.name.as_deref(),
        )];
        let items = |read: &Value| items(read, "events");
        self.call(
            "events",
            Some(&args.context),
            &targets,
            items,
            async |noted| self.events_read(&args, noted).await,
        )
        .await
    }

    /// The last lines of a pod's containers, or of a workload's pods, read
    /// once with this client's own clients, so the grant decides whether it
    /// reads logs at all. A [`LogsResult`]'s JSON.
    pub async fn logs(&self, args: LogsArgs) -> Result<Value, IpcError> {
        let targets = [target(
            Some(&args.kind),
            Some(&args.namespace),
            Some(&args.name),
        )];
        let items = |read: &Value| items(read, "entries");
        self.call(
            "logs",
            Some(&args.context),
            &targets,
            items,
            async |noted| self.logs_read(&args, noted).await,
        )
        .await
    }

    /// Opens what `args` names in Twigo's window, in the context's space, its
    /// kind as `list` takes it: refused as this client's read would be where
    /// its grant does not cover what the editor reads, so an agent learns by
    /// it nothing it may not read. An [`OpenResult`]'s JSON.
    pub async fn open(&self, args: OpenArgs) -> Result<Value, IpcError> {
        let targets = [target(
            args.kind.as_deref(),
            args.namespace.as_deref(),
            args.name.as_deref(),
        )];
        let items = |opened: &OpenResult| usize::from(opened.opened);
        self.call(
            "open_in_twigo",
            Some(&args.context),
            &targets,
            items,
            async |noted| self.opened(&args, noted).await,
        )
        .await
        .map(cap::json)
    }

    /// A kind's JSON Schema, from the cluster's OpenAPI. A [`SchemaResult`]'s
    /// JSON.
    pub async fn schema(&self, args: SchemaArgs) -> Result<Value, IpcError> {
        let targets = [target(Some(&args.kind), None, None)];
        self.call(
            "schema",
            Some(&args.context),
            &targets,
            |_| 1,
            async |noted| self.schema_read(&args, noted).await,
        )
        .await
    }

    /// Whether RBAC lets the person's credential do each check, as
    /// SelfSubjectAccessReviews of this client's own; what the grant does
    /// not read is refused before any is sent. An [`AccessResult`]'s JSON.
    pub async fn access(&self, args: AccessArgs) -> Result<Value, IpcError> {
        let targets: Vec<McpTarget<'_>> = args
            .checks
            .iter()
            .take(CHECKS)
            .map(|check| McpTarget {
                verb: Some(&check.verb),
                subresource: check.subresource.as_deref(),
                ..target(
                    Some(&check.kind),
                    check.namespace.as_deref(),
                    check.name.as_deref(),
                )
            })
            .collect();
        let items = |read: &Value| items(read, "checks");
        self.call(
            "access",
            Some(&args.context),
            &targets,
            items,
            async |noted| self.reviewed(&args, noted).await,
        )
        .await
    }

    /// Dry-runs the change an agent proposes with its client's clients, and
    /// keeps it as a draft for the person where the server takes it, or finds
    /// conflicts that are the person's to answer. A [`DiffResult`]'s JSON.
    ///
    /// [`DiffResult`]: twigo_ipc::mcp::DiffResult
    pub async fn diff(&self, args: DiffArgs) -> Result<Value, IpcError> {
        let manifest = args.manifest.as_ref();
        let named = |field: &str| manifest?.get("metadata")?.get(field)?.as_str();
        let [kind, namespace, name] = match args.action {
            DiffAction::Create => [
                manifest.and_then(|manifest| manifest.get("kind")?.as_str()),
                named("namespace"),
                named("name"),
            ],
            DiffAction::Update => [
                args.kind.as_deref(),
                args.namespace.as_deref(),
                args.name.as_deref(),
            ],
        }
        .map(|text| text.map(str::to_owned));
        let context = args.context.clone();
        let targets = [target(
            kind.as_deref(),
            namespace.as_deref(),
            name.as_deref(),
        )];
        self.call(
            "diff",
            Some(&context),
            &targets,
            |_| 1,
            async move |noted| self.diffed(args, noted).await,
        )
        .await
    }

    /// Runs a call and records its audit line, with the `items` it answers:
    /// the context named in what it answers where it would wait for the
    /// person to sign in, `mcp.invalid-argument` where a target's names are
    /// past their bounds, before it runs, or it could not form a request,
    /// `internal.panic` where it panicked, and a line that says it was
    /// cancelled where its future is dropped before it ends.
    async fn call<T>(
        &self,
        tool: &str,
        context: Option<&str>,
        targets: &[McpTarget<'_>],
        items: impl FnOnce(&T) -> usize,
        run: impl AsyncFnOnce(&mut Noted) -> Result<T, IpcError>,
    ) -> Result<T, IpcError> {
        let mut line = Line {
            agent: self,
            tool,
            context,
            targets,
            noted: Noted::default(),
            outcome: McpOutcome::Cancelled,
        };
        let answered = match names(targets) {
            Ok(()) => contain("agent call", run(&mut line.noted))
                .await
                .unwrap_or_else(|_| Err(IpcError::panicked("this call"))),
            Err(refused) => Err(refused),
        }
        .map_err(argued);
        let answered = match context {
            Some(context) => signing_in(context, answered),
            None => answered,
        };
        line.outcome = match &answered {
            Ok(result) => McpOutcome::Answered {
                items: count(items(result)),
                masked: count(line.noted.masked),
            },
            Err(IpcError {
                blocked: Some(blocked),
                ..
            }) => McpOutcome::Refused {
                reason: blocked.reason,
            },
            Err(error) => McpOutcome::Failed { code: error.code },
        };
        answered
    }

    /// Records a call of `tool`, on `context` where its arguments name one,
    /// that the MCP server refused with `code` before it reached the core:
    /// one over the client's rate, one whose arguments fit no schema of the
    /// tool's, one for a tool nobody serves, or one of an agent that is not
    /// connected.
    pub fn refused(&self, tool: &str, context: Option<&str>, code: ErrorCode) {
        let mut line = Line {
            agent: self,
            tool,
            context,
            targets: &[],
            noted: Noted::default(),
            outcome: McpOutcome::Failed { code },
        };
        // Notes the client's label where it is connected.
        let _ = self.connected(&mut line.noted);
    }

    /// What `job` returns, run as this client's job, with the masks it counts
    /// noted for the call's audit line.
    async fn work<T: Send + 'static>(
        &self,
        noted: &mut Noted,
        job: impl FnOnce(&mut Masked) -> T + Send + 'static,
    ) -> T {
        let client = self
            .client
            .expect("an agent works only once its client is connected");
        let (done, masked) = self.core.agent_work.masked(client, job).await;
        noted.masked += masked;
        done
    }

    async fn listed_contexts(&self, noted: &mut Noted) -> Result<Value, IpcError> {
        let (_, client) = self.connected(noted)?;
        let catalog = self.core.catalog.contexts().await;
        let env = self.core.proxy_env.borrow().clone();
        let mut seen = HashSet::new();
        let unique: Vec<_> = catalog
            .iter()
            .filter(|context| seen.insert(context.name.as_str()))
            .collect();
        let held = unique
            .iter()
            .copied()
            .filter(|context| client.contexts().contains_key(&context.name));
        let reached = self.core.connections.reached(held, env.as_ref()).await;
        let mut contexts = Vec::with_capacity(unique.len());
        for context in unique {
            let access = self.core.policy.access(&context.name);
            let built = env
                .as_ref()
                .and_then(|env| self.core.connections.current(context, env));
            let grant = client.contexts().get(&context.name).map(|grant| {
                let reached = reached.get(&context.name).copied().flatten();
                GrantEntry {
                    namespaces: grant.namespaces().clone(),
                    logs: grant.logs(),
                    moved: reached != Some(grant.cluster()),
                }
            });
            contexts.push(ContextEntry {
                name: context.name.clone(),
                environment: access.environment,
                mode: access.mode,
                cluster: built.map(|clients| clients.cluster().digest().to_string()),
                grant,
            });
        }
        let frame = ContextsResult {
            contexts: Vec::new(),
            truncated: None,
        };
        self.work(noted, move |masked| {
            cap::first(masked, frame, "contexts", contexts, &[])
        })
        .await
    }

    async fn listed(&self, args: &ListArgs, noted: &mut Noted) -> Result<Value, IpcError> {
        if args.namespaces.len() > NAMESPACES {
            return Err(invalid(format!(
                "give at most {NAMESPACES} namespaces, or none for every one the grant reads"
            )));
        }
        let reach = self.reach(&args.context, noted).await?;
        let limit = limit(args.limit, MOST)?;
        let resource = kinds::resolve(&self.core, &reach.clients, &args.kind)
            .await?
            .resource;
        let scopes = scopes(&resource, &args.namespaces, reach.grant.namespaces())?;
        if releases::are(&resource) {
            if args.label_selector.is_some() || args.field_selector.is_some() {
                return Err(invalid("Helm releases take no selector"));
            }
            let frame = ListResult {
                header: reach.header.clone(),
                kind: resource.name(),
                columns: releases::COLUMNS.map(str::to_owned).to_vec(),
                rows: Vec::new(),
                truncated: None,
            };
            return self.releases(&reach, &scopes, limit, frame, noted).await;
        }
        let selectors = Selectors {
            field: args.field_selector.clone(),
            label: args.label_selector.clone(),
        };
        let listing = Listing {
            reach: &reach,
            resource: &resource,
            scopes: &scopes,
            selectors: &selectors,
            limit,
        };
        let (header, kind) = (reach.header.clone(), resource.name());
        if secrets(&resource) {
            return self.listed_secrets(&listing, header, kind, noted).await;
        }
        let mut decoder = TableDecoder::new(&resource.name());
        let (rows, cut) = self.items(&listing, Format::Table, &mut decoder).await?;
        let columns = Decode::columns(&decoder).cloned();
        let narrow_with = narrowing(resource.namespaced);
        self.work(noted, move |masked| {
            let columns = columns.unwrap_or_else(|| Arc::from([]));
            let shown = shown(&columns);
            let frame = ListResult {
                header,
                kind,
                columns: shown
                    .iter()
                    .map(|&index| columns[index].name.to_string())
                    .collect(),
                rows: Vec::new(),
                truncated: cut.then(|| limited(limit, narrow_with)),
            };
            let rows = rows.iter().map(|row| row_of(&row.meta, &row.cells, &shown));
            let narrow_with = [narrow_with, &["limit"]].concat();
            cap::first(masked, frame, "rows", rows, &narrow_with)
        })
        .await
    }

    /// The first `listing.limit` items of its scopes, one after another, read
    /// in `format`; and whether items were left unread.
    async fn items<D: Decode + Default>(
        &self,
        listing: &Listing<'_>,
        format: Format,
        decoder: &mut D,
    ) -> Result<(Vec<D::Item>, bool), IpcError> {
        let mut scoped = self.weighed(listing, format)?.into_iter();
        let mut items = Vec::new();
        for (path, clients) in scoped.by_ref() {
            let collection = Collection {
                path: &path,
                format,
                selectors: listing.selectors,
            };
            let left = listing.limit - items.len();
            let paged = once::paged_in(&clients, &collection, decoder, left, self).await?;
            items.extend(paged.items);
            if items.len() == listing.limit {
                let cut = paged.cut || self.hold_any::<D>(scoped, listing, format).await?;
                return Ok((items, cut));
            }
        }
        Ok((items, false))
    }

    /// Each scope of `listing` with the clients that list it in `format`,
    /// weighed against the grant and its first page's request formed before
    /// any is sent.
    fn weighed<'r>(
        &self,
        listing: &Listing<'r>,
        format: Format,
    ) -> Result<Vec<(String, Cow<'r, Clients>)>, IpcError> {
        listing
            .scopes
            .iter()
            .map(|scope| {
                let (reach, resource) = (listing.reach, listing.resource);
                self.scoped(reach, resource, scope, format, listing.selectors)
            })
            .collect()
    }

    /// Whether any of the scopes `left` past a list's limit holds an item:
    /// each asked for one, [`PROBES`] at once, until one in their order holds
    /// any. A probe only counts what its page holds, with a decoder of its
    /// own.
    async fn hold_any<D: Decode + Default>(
        &self,
        left: impl Iterator<Item = (String, Cow<'_, Clients>)>,
        listing: &Listing<'_>,
        format: Format,
    ) -> Result<bool, IpcError> {
        let selectors = listing.selectors;
        let probes: Vec<_> = left
            .map(|(path, clients)| async move {
                let collection = Collection {
                    path: &path,
                    format,
                    selectors,
                };
                let paged =
                    once::paged_in(&clients, &collection, &mut D::default(), 1, self).await?;
                Ok::<_, IpcError>(!paged.items.is_empty())
            })
            .collect();
        let mut probes = futures::stream::iter(probes).buffered(PROBES);
        while let Some(holds) = probes.next().await {
            if holds? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn got(&self, args: &GetArgs, noted: &mut Noted) -> Result<Value, IpcError> {
        let reach = self.reach(&args.context, noted).await?;
        let asked = args.fields.clone();
        let fields = self.run(move || fields::parse(&asked)).await?;
        let served = kinds::served(&self.core, &reach.clients).await?;
        let resource = kinds::pick(&served, &args.kind)?.resource;
        let read = match scope(&resource, args.namespace.as_deref())? {
            Scope::Namespace(namespace) if releases::are(&resource) => Got::Release(
                self.release(&reach, &served, &namespace, &args.name)
                    .await?,
            ),
            _ => {
                let path = resource.object_path(args.namespace.as_deref(), &args.name)?;
                let clients = self.clients_for(&reach, &resource, &path)?;
                match actions::find_text(&clients, &path).await? {
                    actions::Found::Object(text) => Got::Object(text),
                    actions::Found::Missing(error) => return Err(error),
                }
            }
        };
        let header = reach.header;
        self.work(noted, move |masked| {
            let object = match read {
                Got::Release(release) => release,
                Got::Object(text) => twigo_redact::for_agent(parsed(&text)?),
            };
            let Value::Object(object) = fields::cut(object, &fields) else {
                return Err(IpcError::new(
                    ErrorCode::AnswerUndecodable,
                    "the server answered with no object",
                ));
            };
            **masked = object.values().map(twigo_redact::masks).sum();
            let frame = GetResult {
                header,
                object: Map::new(),
            };
            cap::whole(
                masked,
                with(frame, "object", Value::Object(object)),
                &["fields"],
            )
        })
        .await
    }

    async fn described(&self, args: &DescribeArgs, noted: &mut Noted) -> Result<Value, IpcError> {
        let reach = self.reach(&args.context, noted).await?;
        let namespace = args.namespace.as_deref();
        let One {
            scope,
            object: Object { meta, json, cells },
            columns,
            ..
        } = self
            .one(
                &reach,
                "describe",
                &args.kind,
                namespace,
                &args.name,
                Format::Object,
            )
            .await?;
        let json = self
            .run(move || {
                let mut json = parsed(json.get())?;
                twigo_redact::mask_for_agent(&mut json);
                Ok::<_, IpcError>(json)
            })
            .await?;
        let events = async {
            match &meta.uid {
                Some(uid) => Some(self.object_events(&reach.clients, &json, uid, &scope).await),
                None => None,
            }
        };
        let extensions = self.core.extensions.current();
        let mut needs = twigo_describe::needs(&json, &extensions);
        let history = revisions::source(&json);
        if let Some(need) = history.as_ref().filter(|need| !needs.contains(need)) {
            needs.push(need.clone());
        }
        let facts = self.facts(&reach.clients, needs);
        let (events, facts) = futures::join!(events, facts);
        let header = reach.header;
        self.work(noted, move |masked| {
            let events = events.map_or_else(EventList::default, event_list);
            let mut headers = HeaderValues::default();
            headers.read(&json);
            let facts: Vec<Fact> = facts
                .into_iter()
                .map(|(need, read)| Fact {
                    need,
                    found: match read {
                        Ok(read) => {
                            let mut objects = values(read);
                            for object in &mut objects {
                                twigo_redact::mask_for_agent(object);
                                headers.read(object);
                            }
                            Found::Listed {
                                objects: Arc::new(objects::by_name(objects)),
                            }
                        }
                        Err(error) => Found::Unavailable {
                            message: error.message,
                        },
                    },
                })
                .collect();
            let printed = objects::printed(&columns, &cells);
            let mut overview = objects::overview(Input {
                object: &json,
                printed: &printed,
                events: &events,
                facts: &facts,
                pods: &[],
                pods_unread: None,
                extensions: &extensions,
                now: Timestamp::now(),
                agent: true,
            });
            let listed = facts.iter().find_map(|fact| match &fact.found {
                Found::Listed { objects } if Some(&fact.need) == history.as_ref() => Some(objects),
                _ => None,
            });
            if let Some(listed) = listed {
                overview
                    .sections
                    .extend(revisions::agents_section(&json, listed));
            }
            **masked = twigo_describe::withheld(&overview);
            let mut overview = cap::json(overview);
            headers.mask(&mut overview);
            let frame = DescribeResult {
                header,
                overview: Map::new(),
            };
            let answer = cap::whole(&mut 0, with(frame, "overview", overview), &[])?;
            **masked += twigo_redact::masks(&answer);
            Ok(answer)
        })
        .await
    }

    async fn events_read(&self, args: &EventsArgs, noted: &mut Noted) -> Result<Value, IpcError> {
        let reach = self.reach(&args.context, noted).await?;
        let limit = limit(args.limit, MOST)?;
        let (scope, selector, narrow_with) = match (&args.kind, &args.name, &args.namespace) {
            (Some(kind), Some(name), namespace) => {
                let One {
                    served,
                    scope,
                    object,
                    ..
                } = self
                    .one(
                        &reach,
                        "events",
                        kind,
                        namespace.as_deref(),
                        name,
                        Format::Metadata,
                    )
                    .await?;
                let uid = object.meta.uid.ok_or_else(|| {
                    IpcError::new(
                        ErrorCode::AnswerUndecodable,
                        "the server answered an object with no uid",
                    )
                })?;
                let (api_version, kind) = (api_version(&served.resource), served.kind);
                let selector = self
                    .run(move || {
                        let mut object = parsed(object.json.get())?;
                        // A read of metadata names it `PartialObjectMetadata`,
                        // and the selector tells a Node by its own kind.
                        object["apiVersion"] = Value::String(api_version);
                        object["kind"] = Value::String(kind);
                        Ok::<_, IpcError>(objects::events_selector(&object, &uid))
                    })
                    .await?;
                (scope, Some(selector), &[][..])
            }
            (None, None, Some(namespace)) => (
                Scope::Namespace(namespace.clone()),
                None,
                &["kind", "name"][..],
            ),
            _ => {
                return Err(invalid(
                    "give one object's kind, name and namespace, or a namespace alone",
                ));
            }
        };
        let read = self
            .read_all(
                &reach.clients,
                &EVENTS.resource().path(&scope),
                Selectors {
                    field: selector,
                    label: None,
                },
            )
            .await?;
        let header = reach.header;
        self.work(noted, move |masked| {
            let mut events: Vec<Event> = values(read)
                .iter()
                .map(|event| Event {
                    regarding: regarding(event),
                    event: twigo_describe::event(event),
                })
                .collect();
            events.sort_by_cached_key(|event| twigo_describe::newness(&event.event));
            let cut = events.len() > limit;
            events.truncate(limit);
            let frame = EventsResult {
                header,
                events: Vec::new(),
                truncated: cut.then(|| limited(limit, narrow_with)),
            };
            let narrow_with = [narrow_with, &["limit"]].concat();
            cap::first(masked, frame, "events", events, &narrow_with)
        })
        .await
    }

    async fn opened(&self, args: &OpenArgs, noted: &mut Noted) -> Result<OpenResult, IpcError> {
        for namespace in &args.namespaces {
            longer("namespace", Some(namespace), NAMESPACE)?;
        }
        let reach = self.reach(&args.context, noted).await?;
        let opening = if args.view == OpenView::Draft {
            self.drafted(args, &reach, noted)?
        } else {
            self.openable(args, &reach).await?
        };
        let label = noted
            .label
            .as_deref()
            .expect("reach notes the client's label");
        let opened = self.core.show(&args.context, &opening, label).await?;
        let message = if opened {
            "opened"
        } else {
            "no Twigo window is open"
        };
        Ok(OpenResult {
            opened,
            message: message.to_owned(),
        })
    }

    /// The opening of a draft this client's `diff` kept on the context, on
    /// the cluster it reaches now.
    fn drafted(
        &self,
        args: &OpenArgs,
        reach: &Reach,
        noted: &mut Noted,
    ) -> Result<Opening, IpcError> {
        let id = args
            .draft
            .ok_or_else(|| invalid("this view needs `draft`, the id `diff` answered"))?;
        let kept = self.core.agents.draft(id).filter(|kept| {
            Some(kept.client) == self.client
                && kept.draft.context == args.context
                && kept.cluster == reach.clients.cluster().digest()
        });
        if kept.is_none() {
            return Err(IpcError::new(
                ErrorCode::DraftGone,
                "this agent has no such draft on this context: it ended, or `diff` kept none",
            ));
        }
        noted.draft = Some(id);
        Ok(Opening::Draft { id })
    }

    /// The opening of what `args` names, once the grant covers each read of
    /// its editor.
    async fn openable(&self, args: &OpenArgs, reach: &Reach) -> Result<Opening, IpcError> {
        let kind = args
            .kind
            .as_deref()
            .ok_or_else(|| invalid("this view needs `kind`"))?;
        if args.namespaces.len() > NAMESPACES {
            return Err(invalid(format!(
                "give at most {NAMESPACES} namespaces, or none for every namespace"
            )));
        }
        filter(args.text.as_deref())?;
        if args.text.as_deref().is_some_and(TextFilter::is_regex) {
            return Err(invalid(
                "a table's text is a substring, never a regex `/…/`",
            ));
        }
        selector(args.label_selector.as_deref())?;
        let resource = kinds::resolve(&self.core, &reach.clients, kind)
            .await?
            .resource;
        let opening = opening(args, &resource)?;
        for read in opening::reads(&opening)? {
            self.weigh(&reach.clients, &read)?;
        }
        Ok(opening)
    }

    async fn logs_read(&self, args: &LogsArgs, noted: &mut Noted) -> Result<Value, IpcError> {
        longer("sinceTime", args.since_time.as_deref(), TIME)?;
        let reach = self.reach(&args.context, noted).await?;
        filter(args.filter.as_deref())?;
        let limit = limit(args.limit, MAX_LIMIT as u32)?;
        let since = match (args.since_seconds, &args.since_time) {
            (None, None) => None,
            (Some(seconds), None) => Some(Since::Ago(Duration::from_secs(seconds))),
            (None, Some(time)) => Some(Since::At(
                time.parse()
                    .map_err(|_| invalid("sinceTime is no RFC 3339 time"))?,
            )),
            (Some(_), Some(_)) => return Err(invalid("give sinceSeconds or sinceTime, not both")),
        };
        let filter = match args.filter.clone() {
            Some(text) => self.run(move || DfaFilter::build(&text)).await?,
            None => None,
        };
        let resource = kinds::resolve(&self.core, &reach.clients, &args.kind)
            .await?
            .resource;
        let ask = Once {
            target: LogTarget {
                space: args.context.clone(),
                gvr: Gvr {
                    group: resource.group,
                    version: resource.version,
                    resource: resource.resource,
                },
                namespace: args.namespace.clone(),
                name: args.name.clone(),
            },
            container: args.container.clone(),
            previous: args.previous,
            since,
            level: args.level.unwrap_or(LevelFilter::All),
            filter,
            limit,
        };
        let fetched = logs::read_once(&reach.clients, ask, self).await?;
        let header = reach.header;
        self.work(noted, move |masked| {
            let read = fetched.read()?;
            let frame = LogsResult {
                header,
                entries: Vec::new(),
                pods: read.pods,
                pods_total: count(read.pods_total),
                truncated: read
                    .truncated
                    .into_iter()
                    .map(|bound| match bound {
                        Bound::Pods => LogBound::Pods,
                        Bound::Lines => LogBound::Lines,
                        Bound::Bytes => LogBound::Bytes,
                        Bound::Limit => LogBound::Limit,
                    })
                    .collect(),
            };
            let entries = read.entries.into_iter().map(|entry| LogEntry {
                at: entry.at.to_string(),
                pod: entry.pod,
                container: entry.container,
                level: entry.level,
                text: entry.text,
            });
            cap::newest(masked, frame, entries)
        })
        .await
    }

    async fn schema_read(&self, args: &SchemaArgs, noted: &mut Noted) -> Result<Value, IpcError> {
        longer("path", args.path.as_deref(), FIELD)?;
        let reach = self.reach(&args.context, noted).await?;
        let served = kinds::resolve(&self.core, &reach.clients, &args.kind).await?;
        let resource = &served.resource;
        if releases::are(resource) {
            return Err(releases::refused("schema"));
        }
        let schema = self
            .core
            .schema_with(
                &reach.clients,
                resource.group.clone(),
                resource.version.clone(),
                served.kind.clone(),
            )
            .await?;
        let header = reach.header;
        let kind = resource.name();
        let api_version = api_version(resource);
        let path = args.path.clone();
        self.work(noted, move |masked| {
            let schema: Map<String, Value> =
                serde_json::from_str(&schema).expect("a JSON Schema the core made is an object");
            let node = schema::node(&schema, path.as_deref())?;
            let read = SchemaResult {
                header,
                kind,
                api_version,
                path: path.unwrap_or_default(),
                r#type: node.kind,
                definition: node.definition,
                description: node.description,
                fields: node.fields,
            };
            cap::whole(masked, cap::json(read), &["path"])
        })
        .await
    }

    async fn reviewed(&self, args: &AccessArgs, noted: &mut Noted) -> Result<Value, IpcError> {
        if args.checks.len() > CHECKS {
            return Err(invalid(format!("ask at most {CHECKS} checks in one call")));
        }
        let reach = self.reach(&args.context, noted).await?;
        let served = kinds::served(&self.core, &reach.clients).await?;
        let mut asked = Vec::with_capacity(args.checks.len());
        for check in &args.checks {
            let resource = kinds::pick(&served, &check.kind)?.resource;
            if !resource.namespaced && check.namespace.is_some() {
                return Err(lives_in_none(&resource));
            }
            let accesses = if releases::are(&resource) {
                releases::needs(check)?
            } else {
                vec![Access {
                    verb: check.verb.clone(),
                    group: resource.group.clone(),
                    resource: resource.resource.clone(),
                    subresource: check.subresource.clone(),
                    name: check.name.clone(),
                }]
            };
            let namespace =
                authorized_in(check.namespace.as_deref(), &accesses[0]).map(str::to_owned);
            if !reach.grant.namespaces().read(namespace.as_deref()) {
                let target = match &namespace {
                    Some(namespace) => format!("{} {} in {namespace}", check.verb, resource.name()),
                    None => format!("{} {}", check.verb, resource.name()),
                };
                let access = self.core.policy.access(&args.context);
                return Err(no_grant(
                    &args.context,
                    &access,
                    RequestClass::Read,
                    "create",
                    &format!("selfsubjectaccessreviews of {target}"),
                ));
            }
            asked.push((namespace, accesses));
        }
        let clients = &reach.clients;
        let answers: Vec<Answer> = futures::stream::iter(asked)
            .map(|(namespace, accesses)| async move {
                let mut answer = Answer::Allowed;
                for access in &accesses {
                    match allows(clients, namespace.as_deref(), access).await {
                        Ok(true) => {}
                        Ok(false) => return Answer::Denied,
                        Err(_) => answer = Answer::Unknown,
                    }
                }
                answer
            })
            .buffered(REVIEWS)
            .collect()
            .await;
        let reviewed = AccessResult {
            header: reach.header,
            checks: args
                .checks
                .iter()
                .cloned()
                .zip(answers)
                .map(|(check, answer)| AccessAnswer { check, answer })
                .collect(),
        };
        self.work(noted, move |masked| {
            cap::whole(masked, cap::json(reviewed), &["checks"])
        })
        .await
    }

    /// This client as the grants' file holds it, else the refusal every
    /// call of a client the person did not connect gets.
    fn connected(&self, noted: &mut Noted) -> Result<(ClientId, twigo_policy::Client), IpcError> {
        let id = self.client.ok_or_else(IpcError::mcp_not_connected)?;
        let client = self.core.policy.client(id).map_err(|_| {
            IpcError::new(
                ErrorCode::GrantsUnreadable,
                "Twigo could not read grants.json, which holds what each agent may read, so no \
                 agent reads through Twigo until the person restores the file or moves it aside \
                 and starts Twigo again",
            )
        })?;
        let client = client.ok_or_else(IpcError::mcp_not_connected)?;
        noted.label = Some(client.label().to_owned());
        Ok((id, client))
    }

    /// `context` with this client's grant on it and its clients, whose gate
    /// lets through what every grant on the cluster they reach reads, the
    /// API's discovery; else the gate's refusal, before anything is sent,
    /// which asks the person for a grant; `context.not-listed` for a context
    /// the catalog does not list.
    async fn reach(&self, context: &str, noted: &mut Noted) -> Result<Reach, IpcError> {
        let (id, client) = self.connected(noted)?;
        self.core.listed(context).await?;
        let access = self.core.policy.access(context);
        noted.mode = Some(access.mode);
        let asked = |refused: Box<Blocked>, reached| {
            self.core.agents.asked(id, client.label(), context, reached);
            IpcError::from(*refused)
        };
        let discovery = opening::read_of("/api")?;
        // No clients are built on a context the client holds no grant on, so
        // one whose clients cannot be built, as its plugin is not trusted,
        // still asks for a grant: the gate of no clients knows no cluster.
        let Some(grant) = client.contexts().get(context).cloned() else {
            let gate = self.core.policy.gate(context, Actor::Mcp(id));
            let refused = gate
                .weigh(&discovery)
                .expect_err("a gate that knows no cluster lets no read of an MCP client through");
            return Err(asked(refused, None));
        };
        let clients = self
            .core
            .clients(context)
            .await
            .map_err(|error| IpcError::from(&error))?
            .actor(Actor::Mcp(id));
        let cluster = clients.cluster().digest();
        noted.cluster = Some(cluster);
        let weighed = clients.gate().weigh(&discovery);
        weighed.map_err(|refused| asked(refused, Some(cluster)))?;
        Ok(Reach {
            header: Header {
                context: context.to_owned(),
                environment: access.environment,
                mode: access.mode,
                cluster: cluster.to_string(),
            },
            clients,
            grant,
        })
    }

    /// The clients that read `path` of `resource` for this client: its own,
    /// which never wait for a person, and for a Secret, whose values they may
    /// never read, its own that let that read through, once the grant covers
    /// it, as the core masks what it answers.
    fn clients_for<'r>(
        &self,
        reach: &'r Reach,
        resource: &twigo_kinds::Resource,
        path: &str,
    ) -> Result<Cow<'r, Clients>, IpcError> {
        if !secrets(resource) {
            return Ok(Cow::Borrowed(&reach.clients));
        }
        let read = self.covered(reach, path)?;
        let steward = self.core.bus.steward();
        Ok(Cow::Owned(reach.clients.masked(steward, &read)))
    }

    /// The read of `path`, refused as the gate would refuse it, but before
    /// anything is sent.
    fn covered(&self, reach: &Reach, path: &str) -> Result<Attributes, IpcError> {
        let read = opening::read_of(path)?;
        self.weigh(&reach.clients, &read)?;
        Ok(read)
    }

    /// Refuses `read` as the gate of `clients`, this client's own, would,
    /// with no audit line: a read of Secrets as the clients that
    /// [`Agent::clients_for`] gives for it would.
    fn weigh(&self, clients: &Clients, read: &Attributes) -> Result<(), IpcError> {
        let masked;
        let gate = if read.class == RequestClass::SecretRead {
            masked = self.core.bus.steward().masked(clients.gate(), read);
            &masked
        } else {
            clients.gate()
        };
        gate.weigh(read)
            .map(drop)
            .map_err(|refused| IpcError::from(*refused))
    }

    /// The path of `resource` in `scope` and the clients that list it in
    /// `format` by `selectors`, once the grant covers it and the request of
    /// its first page forms, so that a list weighs and forms the request of
    /// each scope before it sends any.
    fn scoped<'r>(
        &self,
        reach: &'r Reach,
        resource: &twigo_kinds::Resource,
        scope: &Scope,
        format: Format,
        selectors: &Selectors,
    ) -> Result<(String, Cow<'r, Clients>), IpcError> {
        if let Scope::Namespace(namespace) = scope {
            twigo_kinds::segment(namespace)?;
        }
        let path = resource.path(scope);
        self.covered(reach, &path)?;
        let clients = self.clients_for(reach, resource, &path)?;
        let collection = Collection {
            path: &path,
            format,
            selectors,
        };
        request::list(&collection, MOST, None)
            .map_err(|error| twigo_kube::errors::request(&kube::Error::HttpError(error)))?;
        Ok((path, clients))
    }
}

impl Agent {
    /// The object `name` of `kind` in `namespace` as `tool` reads it: its
    /// kind resolved and refused where it is the Helm releases, which `tool`
    /// reads none of, and the object read in `format` with the clients for
    /// it as a list of its name, as kubectl's describe reads it.
    async fn one(
        &self,
        reach: &Reach,
        tool: &str,
        kind: &str,
        namespace: Option<&str>,
        name: &str,
        format: Format,
    ) -> Result<One, IpcError> {
        let served = kinds::resolve(&self.core, &reach.clients, kind).await?;
        if releases::are(&served.resource) {
            return Err(releases::refused(tool));
        }
        let scope = scope(&served.resource, namespace)?;
        let path = served.resource.path(&scope);
        let clients = self.clients_for(reach, &served.resource, &path)?;
        let mut decoder = ObjectDecoder::new();
        let read = once::named(&clients, &path, format, name, &mut decoder, self).await?;
        let object = read.ok_or_else(|| {
            IpcError::new(
                ErrorCode::ServerNotFound,
                format!("{} {name} not found", served.resource.name()),
            )
        })?;
        let columns = decoder.columns().cloned().unwrap_or_else(|| Arc::from([]));
        Ok(One {
            served,
            scope,
            object,
            columns,
        })
    }

    /// Every object of the collection at `path` that `selectors` pick, read once.
    async fn read_all(
        &self,
        clients: &Clients,
        path: &str,
        selectors: Selectors,
    ) -> Result<Vec<Object>, IpcError> {
        let collection = Collection {
            path,
            format: Format::Object,
            selectors: &selectors,
        };
        let mut decoder = ObjectDecoder::new();
        let read = once::paged_in(clients, &collection, &mut decoder, usize::MAX, self).await?;
        Ok(read.items)
    }

    /// The object's events, read as the object page reads them.
    async fn object_events(
        &self,
        clients: &Clients,
        object: &Value,
        uid: &str,
        scope: &Scope,
    ) -> Result<Vec<Object>, IpcError> {
        let path = EVENTS.resource().path(scope);
        let selector = objects::events_selector(object, uid);
        let selectors = Selectors {
            field: Some(selector),
            label: None,
        };
        self.read_all(clients, &path, selectors).await
    }

    /// What each need of a describer reads, as the object page reads it, all
    /// at once.
    async fn facts(
        &self,
        clients: &Clients,
        needs: Vec<Need>,
    ) -> Vec<(Need, Result<Vec<Object>, IpcError>)> {
        let reads = needs.into_iter().map(|need| async move {
            let scope = need
                .namespace
                .clone()
                .map_or(Scope::Cluster, Scope::Namespace);
            let path = need.resource.path(&scope);
            let selectors = Selectors {
                field: need.field_selector.clone(),
                label: need.label_selector.clone(),
            };
            let read = self.read_all(clients, &path, selectors).await;
            (need, read)
        });
        futures::future::join_all(reads).await
    }
}

/// An agent's jobs are its client's ([`Work`]).
impl Jobs for Agent {
    async fn run<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static) -> T {
        let client = self
            .client
            .expect("an agent works only once its client is connected");
        self.core.agent_work.run(client, job).await
    }
}

/// One object as [`Agent::one`] read it, with the columns of the cells the
/// server printed for it.
struct One {
    served: kinds::Served,
    scope: Scope,
    object: Object,
    columns: Arc<[Column]>,
}

/// What a `get` read: a Helm release as Twigo says it, or an object as the
/// server's text.
enum Got {
    Release(Value),
    Object(String),
}

/// How many items the list `field` of a result holds.
fn items(read: &Value, field: &str) -> usize {
    read[field].as_array().map_or(0, Vec::len)
}

/// `frame` as JSON with `value` in its `field`, moved there rather than
/// copied as a part of the frame would be.
fn with(frame: impl Serialize, field: &str, value: Value) -> Value {
    let mut result = cap::json(frame);
    result[field] = value;
    result
}

/// What a list reads: a kind, in each of its scopes, up to a limit.
struct Listing<'a> {
    reach: &'a Reach,
    resource: &'a twigo_kinds::Resource,
    scopes: &'a [Scope],
    selectors: &'a Selectors,
    limit: usize,
}

/// Whether `resource` is the core's Secrets, whose values an agent never
/// reads.
fn secrets(resource: &twigo_kinds::Resource) -> bool {
    resource.group.is_empty() && resource.resource == "secrets"
}

fn target<'a>(
    kind: Option<&'a str>,
    namespace: Option<&'a str>,
    name: Option<&'a str>,
) -> McpTarget<'a> {
    McpTarget {
        verb: None,
        kind,
        subresource: None,
        namespace,
        name,
    }
}

fn count(items: usize) -> u32 {
    u32::try_from(items).unwrap_or(u32::MAX)
}

/// The policy's refusal of what no grant of this client's on `context`
/// reads, before it is sent.
fn no_grant(
    context: &str,
    access: &ContextAccess,
    class: RequestClass,
    verb: &str,
    target: &str,
) -> IpcError {
    IpcError::from(Blocked {
        context: context.to_owned(),
        mode: access.mode,
        source: access.source.clone(),
        class,
        reason: BlockReason::NoGrant,
        verb: verb.to_owned(),
        target: target.to_owned(),
    })
}

/// What an agent's argument says wrong.
fn invalid(message: impl Into<String>) -> IpcError {
    IpcError::new(ErrorCode::McpInvalidArgument, message)
}

/// Refuses a kind, a namespace or a name of `targets` longer than any that
/// Kubernetes names, before anything looks it up or echoes it.
fn names(targets: &[McpTarget<'_>]) -> Result<(), IpcError> {
    for target in targets {
        longer("kind", target.kind, NAME)?;
        longer("namespace", target.namespace, NAMESPACE)?;
        longer("name", target.name, NAME)?;
    }
    Ok(())
}

fn longer(what: &str, text: Option<&str>, most: usize) -> Result<(), IpcError> {
    match text {
        Some(text) if text.chars().count() > most => {
            Err(invalid(format!("a {what} is at most {most} characters")))
        }
        _ => Ok(()),
    }
}

/// Refuses a filter longer than [`FILTER`], as its regex's parse costs time
/// for each character before any bound of its build refuses it.
fn filter(text: Option<&str>) -> Result<(), IpcError> {
    longer("filter", text, FILTER)
}

/// Refuses a label selector longer than [`SELECTOR`] or of more than
/// [`REQUIREMENTS`] requirements, as the window matches each against every
/// row of its table; one that does not parse is the window's to refuse.
fn selector(text: Option<&str>) -> Result<(), IpcError> {
    let Some(text) = text else {
        return Ok(());
    };
    longer("label selector", Some(text), SELECTOR)?;
    match Selector::parse(text) {
        Ok(selector) if selector.requirements() > REQUIREMENTS => Err(invalid(format!(
            "a label selector holds at most {REQUIREMENTS} requirements"
        ))),
        _ => Ok(()),
    }
}

/// How many a read returns at most, `most` at most.
fn limit(asked: Option<u32>, most: u32) -> Result<usize, IpcError> {
    match asked.unwrap_or(LIMIT) {
        0 => Err(invalid("a limit is at least 1")),
        limit if limit > most => Err(invalid(format!("a limit is at most {most}"))),
        limit => Ok(limit as usize),
    }
}

/// Where a list reads: the namespaces asked, else every one the grant
/// reads, the whole cluster for a grant on all of them.
fn scopes(
    resource: &twigo_kinds::Resource,
    asked: &[String],
    granted: &Namespaces,
) -> Result<Vec<Scope>, IpcError> {
    if !resource.namespaced {
        if !asked.is_empty() {
            return Err(lives_in_none(resource));
        }
        return Ok(vec![Scope::Cluster]);
    }
    if !asked.is_empty() {
        let mut namespaces = asked.to_vec();
        namespaces.sort();
        namespaces.dedup();
        return Ok(namespaces.into_iter().map(Scope::Namespace).collect());
    }
    Ok(match granted {
        Namespaces::All => vec![Scope::Cluster],
        Namespaces::Only(namespaces) => namespaces.iter().cloned().map(Scope::Namespace).collect(),
    })
}

/// Where one object lives: its namespace, given exactly where its kind
/// lives in one.
fn scope(resource: &twigo_kinds::Resource, namespace: Option<&str>) -> Result<Scope, IpcError> {
    match (resource.namespaced, namespace) {
        (true, Some(namespace)) => Ok(Scope::Namespace(namespace.to_owned())),
        (false, None) => Ok(Scope::Cluster),
        (true, None) => Err(invalid(format!(
            "{} live in namespaces: give one",
            resource.name()
        ))),
        (false, Some(_)) => Err(lives_in_none(resource)),
    }
}

/// What `args` opens of `resource`: a Helm release's views where it is the
/// releases, else the view `args.view` names.
fn opening(args: &OpenArgs, resource: &twigo_kinds::Resource) -> Result<Opening, IpcError> {
    let gvr = || Gvr {
        group: resource.group.clone(),
        version: resource.version.clone(),
        resource: resource.resource.clone(),
    };
    let needed = |value: &Option<String>, name: &str| {
        value
            .clone()
            .ok_or_else(|| invalid(format!("this view needs `{name}`")))
    };
    let filters = || ListFilters {
        namespaces: args.namespaces.clone(),
        text: args.text.clone(),
        labels: args.label_selector.clone(),
        health: args.health,
    };
    Ok(match (args.view, releases::are(resource)) {
        (OpenView::Object, false) => Opening::Object {
            gvr: gvr(),
            namespace: match scope(resource, args.namespace.as_deref())? {
                Scope::Namespace(namespace) => Some(namespace),
                Scope::Cluster => None,
            },
            name: needed(&args.name, "name")?,
        },
        (OpenView::List, false) if !resource.namespaced && !args.namespaces.is_empty() => {
            return Err(lives_in_none(resource));
        }
        (OpenView::List, false) => Opening::List {
            gvr: gvr(),
            filters: filters(),
        },
        (OpenView::Logs, false) => Opening::Logs {
            gvr: gvr(),
            namespace: needed(&args.namespace, "namespace")?,
            name: needed(&args.name, "name")?,
        },
        (OpenView::Object, true) => Opening::Helm {
            namespace: needed(&args.namespace, "namespace")?,
            name: needed(&args.name, "name")?,
            revision: args.revision,
        },
        (OpenView::List, true) => Opening::HelmList(filters()),
        (OpenView::Logs, true) => return Err(invalid("a Helm release has no logs")),
        (OpenView::Draft, _) => unreachable!("a draft opens by its id"),
    })
}

fn lives_in_none(resource: &twigo_kinds::Resource) -> IpcError {
    invalid(format!(
        "{} live in no namespace: give none",
        resource.name()
    ))
}

fn parsed(object: &str) -> Result<Value, IpcError> {
    serde_json::from_str(object).map_err(|_| {
        IpcError::new(
            ErrorCode::AnswerUndecodable,
            "the server answered an object that is no JSON",
        )
    })
}

/// Each of `objects` that is JSON, parsed.
fn values(objects: Vec<Object>) -> Vec<Value> {
    objects
        .iter()
        .filter_map(|object| serde_json::from_str(object.json.get()).ok())
        .collect()
}

/// The events read as the object page lists them, newest first.
fn event_list(read: Result<Vec<Object>, IpcError>) -> EventList {
    match read {
        Ok(read) => {
            let mut events: Vec<ObjectEvent> =
                values(read).iter().map(twigo_describe::event).collect();
            twigo_describe::newest_first(&mut events);
            EventList {
                events,
                listed: true,
                unavailable: None,
            }
        }
        Err(error) => EventList {
            events: Vec::new(),
            listed: false,
            unavailable: Some(error),
        },
    }
}

/// `apps/v1`, or `v1` for the core group, as an object of `resource` names
/// its version.
fn api_version(resource: &twigo_kinds::Resource) -> String {
    if resource.group.is_empty() {
        resource.version.clone()
    } else {
        format!("{}/{}", resource.group, resource.version)
    }
}

fn regarding(event: &Value) -> Regarding {
    let regarding = &event["regarding"];
    let text = |value: &Value| value.as_str().map(str::to_owned);
    Regarding {
        kind: text(&regarding["kind"]).unwrap_or_default(),
        namespace: text(&regarding["namespace"]),
        name: text(&regarding["name"]).unwrap_or_default(),
    }
}

/// The arguments that narrow a read of a kind.
fn narrowing(namespaced: bool) -> &'static [&'static str] {
    if namespaced {
        &["namespaces", "labelSelector", "fieldSelector"]
    } else {
        &["labelSelector", "fieldSelector"]
    }
}

/// What a read that stopped at its `limit` with items left says.
fn limited(limit: usize, narrow_with: &[&str]) -> Truncated {
    Truncated {
        returned: limit as u32,
        narrow_with: narrow_with.iter().map(|&name| name.to_owned()).collect(),
        cap: None,
    }
}

/// Which of `columns` a list shows: all but the name, which each row says.
fn shown(columns: &[Column]) -> Vec<usize> {
    (0..columns.len())
        .filter(|&index| &*columns[index].format != "name")
        .collect()
}

/// A list's row of the object of `meta`, with its cells of the columns
/// `shown`.
fn row_of(meta: &Meta, cells: &[Cell], shown: &[usize]) -> ListRow {
    ListRow {
        namespace: meta.namespace.as_deref().map(str::to_owned),
        name: meta.name.to_string(),
        cells: shown
            .iter()
            .map(|&index| {
                cells
                    .get(index)
                    .map_or(Value::Null, |cell| value(cell, meta))
            })
            .collect(),
        object: None,
    }
}

/// A row's cell as JSON: an age as when the object was made, RFC 3339.
fn value(cell: &Cell, meta: &Meta) -> Value {
    match cell {
        Cell::Null => Value::Null,
        Cell::Age => meta
            .created
            .and_then(|millis| Timestamp::from_millisecond(millis).ok())
            .map_or(Value::Null, |at| Value::String(at.to_string())),
        Cell::Bool(value) => Value::Bool(*value),
        Cell::Int(value) => Value::from(*value),
        Cell::Number(value) => {
            serde_json::Number::from_f64(*value).map_or(Value::Null, Value::Number)
        }
        Cell::Text(text) => Value::String(text.to_string()),
    }
}
