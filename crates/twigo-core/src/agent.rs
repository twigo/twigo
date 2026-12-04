//! What an MCP client reads (ARCHITECTURE 6.6): each call over the agent's
//! own clients, whose gate lets out only what the person's grant on the
//! context covers, and never waiting for a person.

mod fields;
mod kinds;

use std::collections::HashSet;
use std::sync::Arc;

use http::Request;
use jiff::Timestamp;
use serde_json::Value;
use twigo_cache::meta::Meta;
use twigo_cache::once;
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_cache::table::{Cell, TableDecoder};
use twigo_ipc::mcp::{
    ContextEntry, ContextsArgs, ContextsResult, GetArgs, GetResult, GrantEntry, GrantedNamespaces,
    Header, LIMIT, ListArgs, ListResult, ListRow, MOST, Truncated,
};
use twigo_ipc::{BlockReason, Blocked, ErrorCode, IpcError, Namespaces, RequestClass};
use twigo_kinds::Scope;
use twigo_kube::client::{Actor, Clients};
use twigo_policy::{ClientId, Grant};

use crate::Core;

/// One MCP client's reads.
pub struct Agent {
    core: Arc<Core>,
    client: ClientId,
}

/// A context an agent reads, with its clients and its grant there.
struct Reach {
    header: Header,
    clients: Clients,
    grant: Grant,
}

impl Core {
    /// The reads of the MCP client `client`.
    pub fn agent(self: &Arc<Self>, client: ClientId) -> Agent {
        Agent {
            core: Arc::clone(self),
            client,
        }
    }

    /// Where the person is told that `client` asked for `context`, on which
    /// it has no grant: nothing tells them yet.
    fn notice_no_grant(&self, _client: ClientId, _context: &str) {}

    /// The MCP client's clients of `context`, over the context's
    /// connections: refused at once where a person would first have to
    /// trust its credential plugin, as a request of theirs is refused where
    /// the plugin would have to ask the person to sign in.
    async fn agent_clients(&self, context: &str, client: ClientId) -> Result<Clients, IpcError> {
        let clients = self
            .clients(context)
            .await
            .map_err(|error| IpcError::from(&error))?;
        Ok(clients.actor(Actor::Mcp(client)))
    }
}

/// What a call on `context` answers, which tells the agent to have the
/// person sign in where its clients would wait for them to.
fn answer<T>(context: &str, answered: Result<T, IpcError>) -> Result<T, IpcError> {
    answered.map_err(|error| match error.code {
        ErrorCode::CredentialsUntrusted | ErrorCode::CredentialsSignInNeeded => {
            IpcError::new(error.code, format!("sign in to {context} in Twigo"))
        }
        _ => error,
    })
}

impl Agent {
    /// Every context of the catalog, with what this client may read in it.
    /// Nothing connects to answer: a context's cluster is there once Twigo
    /// built its clients.
    pub async fn contexts(&self, _args: ContextsArgs) -> Result<ContextsResult, IpcError> {
        let client = self.connected()?;
        let catalog = self.core.catalog.contexts().await;
        let env = self.core.proxy_env.borrow().clone();
        let mut seen = HashSet::new();
        let contexts = catalog
            .iter()
            .filter(|context| seen.insert(context.name.as_str()))
            .map(|context| {
                let access = self.core.policy.access(&context.name);
                let built = env
                    .as_ref()
                    .and_then(|env| self.core.connections.current(context, env));
                ContextEntry {
                    name: context.name.clone(),
                    environment: access.environment,
                    mode: access.mode,
                    cluster: built.map(|clients| clients.cluster().digest().to_string()),
                    grant: client.contexts().get(&context.name).map(granted),
                }
            })
            .collect();
        Ok(ContextsResult { contexts })
    }

    /// The rows of a kind as the server's printer gives them, read once.
    pub async fn list(&self, args: ListArgs) -> Result<ListResult, IpcError> {
        answer(&args.context, self.listed(&args).await)
    }

    /// One object as the API server returns it, masked as the object page
    /// shows it, cut to the fields asked for.
    pub async fn get(&self, args: GetArgs) -> Result<GetResult, IpcError> {
        answer(&args.context, self.got(&args).await)
    }

    async fn listed(&self, args: &ListArgs) -> Result<ListResult, IpcError> {
        let reach = self.reach(&args.context, "list", &args.kind).await?;
        let limit = limit(args.limit)?;
        let resource = kinds::resolve(&self.core, &reach.clients, &args.kind).await?;
        let scopes = scopes(&resource, &args.namespaces, reach.grant.namespaces())?;
        let selectors = Selectors {
            field: args.field_selector.clone(),
            label: args.label_selector.clone(),
        };
        let mut decoder = TableDecoder::new(&resource.name());
        let mut rows = Vec::new();
        let mut cut = false;
        for (index, scope) in scopes.iter().enumerate() {
            let path = resource.path(scope);
            let collection = Collection {
                path: &path,
                format: Format::Table,
                selectors: &selectors,
            };
            let left = limit - rows.len();
            let read = once::paged(&reach.clients, &collection, &mut decoder, left).await?;
            rows.extend(read.items);
            if rows.len() == limit && (read.cut || index + 1 < scopes.len()) {
                cut = true;
                break;
            }
        }
        let columns = twigo_cache::decode::Decode::columns(&decoder)
            .map(|columns| columns.to_vec())
            .unwrap_or_default();
        let shown: Vec<usize> = (0..columns.len())
            .filter(|&index| &*columns[index].format != "name")
            .collect();
        let rows = rows
            .into_iter()
            .map(|row| ListRow {
                namespace: row.meta.namespace.as_deref().map(str::to_owned),
                name: row.meta.name.to_string(),
                cells: shown
                    .iter()
                    .map(|&index| {
                        row.cells
                            .get(index)
                            .map_or(Value::Null, |cell| value(cell, &row.meta))
                    })
                    .collect(),
            })
            .collect();
        Ok(ListResult {
            header: reach.header,
            kind: resource.name(),
            columns: shown
                .iter()
                .map(|&index| columns[index].name.to_string())
                .collect(),
            rows,
            truncated: cut.then(|| Truncated {
                returned: limit as u32,
                narrow_with: narrowing(resource.namespaced),
            }),
        })
    }

    async fn got(&self, args: &GetArgs) -> Result<GetResult, IpcError> {
        let reach = self.reach(&args.context, "get", &args.kind).await?;
        let fields = fields::parse(&args.fields)?;
        let resource = kinds::resolve(&self.core, &reach.clients, &args.kind).await?;
        let path = object_path(&resource, args.namespace.as_deref(), &args.name)?;
        let request = Request::get(path)
            .body(Vec::new())
            .expect("a path that parsed builds a request");
        let object: Value = reach
            .clients
            .api
            .request(request)
            .await
            .map_err(|error| twigo_kube::errors::request(&error))?;
        let object = twigo_redact::for_view(object);
        let Value::Object(object) = fields::cut(object, &fields) else {
            return Err(IpcError::new(
                ErrorCode::AnswerUndecodable,
                "the server answered with no object",
            ));
        };
        Ok(GetResult {
            header: reach.header,
            object,
        })
    }

    /// This client as the grants' file holds it, else the refusal every
    /// call of a client the person did not connect gets.
    fn connected(&self) -> Result<twigo_policy::Client, IpcError> {
        let clients = self.core.policy.clients().ok();
        clients
            .and_then(|mut clients| clients.remove(&self.client))
            .ok_or_else(|| {
                IpcError::new(
                    ErrorCode::McpNotConnected,
                    "this agent is not connected to Twigo; connect it in Twigo's settings",
                )
            })
    }

    /// `context` with this client's grant on it and its clients, which
    /// reach the cluster the grant was given on; else the policy's refusal,
    /// sent before anything else, naming what the call would `verb` of
    /// `target`.
    async fn reach(&self, context: &str, verb: &str, target: &str) -> Result<Reach, IpcError> {
        let client = self.connected()?;
        let access = self.core.policy.access(context);
        let no_grant = || {
            self.core.notice_no_grant(self.client, context);
            IpcError::from(Blocked {
                context: context.to_owned(),
                mode: access.mode,
                source: access.source.clone(),
                class: RequestClass::Read,
                reason: BlockReason::NoGrant,
                verb: verb.to_owned(),
                target: target.to_owned(),
            })
        };
        let Some(grant) = client.contexts().get(context).cloned() else {
            return Err(no_grant());
        };
        let clients = self.core.agent_clients(context, self.client).await?;
        let cluster = clients.cluster().digest();
        if grant.cluster() != cluster {
            return Err(no_grant());
        }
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
}

fn granted(grant: &Grant) -> GrantEntry {
    GrantEntry {
        namespaces: match grant.namespaces() {
            Namespaces::All => GrantedNamespaces::All,
            Namespaces::Only(namespaces) => {
                GrantedNamespaces::Only(namespaces.iter().cloned().collect())
            }
        },
        logs: grant.logs(),
    }
}

/// What an agent's argument says wrong.
fn invalid(message: impl Into<String>) -> IpcError {
    IpcError::new(ErrorCode::McpInvalidArgument, message)
}

/// How many a read returns at most.
fn limit(asked: Option<u32>) -> Result<usize, IpcError> {
    match asked.unwrap_or(LIMIT) {
        0 => Err(invalid("a limit is at least 1")),
        limit if limit > MOST => Err(invalid(format!("a limit is at most {MOST}"))),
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
            return Err(invalid(format!(
                "{} live in no namespace: give none",
                resource.name()
            )));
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

/// The path of one object, its namespace given exactly where its kind
/// lives in one.
fn object_path(
    resource: &twigo_kinds::Resource,
    namespace: Option<&str>,
    name: &str,
) -> Result<String, IpcError> {
    match (resource.namespaced, namespace) {
        (true, None) => Err(invalid(format!(
            "{} live in namespaces: give one",
            resource.name()
        ))),
        (false, Some(_)) => Err(invalid(format!(
            "{} live in no namespace: give none",
            resource.name()
        ))),
        _ => resource
            .object_path(namespace, name)
            .map_err(|error| invalid(error.message)),
    }
}

/// The arguments that narrow a read of a kind.
fn narrowing(namespaced: bool) -> Vec<String> {
    let namespaces = namespaced.then_some("namespaces");
    namespaces
        .into_iter()
        .chain(["labelSelector", "fieldSelector"])
        .map(str::to_owned)
        .collect()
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
