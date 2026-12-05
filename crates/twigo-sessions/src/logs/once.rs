//! Logs read once (ARCHITECTURE 4.6): the last lines of a pod's containers, or of the containers of
//! the pods a workload controls, over the clients the caller gives. Every request goes through
//! them and none follows, so the read holds no subscription, stream or task once it has answered.
//!
//! What it reads is bounded, so that an answer cannot outgrow its caller:
//!
//! - at most `MAX_PODS` pods, the newest by creation, as the tab starts streams for the newest;
//! - per container one request for the newest `tailLines` lines and the first `limitBytes` bytes
//!   of them: the kubelet takes the last lines first, then those since the time asked for, and
//!   cuts the bytes from the oldest of what is left, so the bytes bound drops a container's newest
//!   lines, writing exactly the bytes it was given when it cut ([`ReadLogs`] and its [`write`],
//!   cri-client v1.37.0); a body that reaches the bytes asked for was cut, and its last line, which
//!   the cut may have left in pieces, is dropped;
//! - the bytes of all containers share `BYTES`, 1 MiB, each container taking an equal share;
//! - the newest `limit` entries of those the level and the filter keep, which the caller builds,
//!   so a filter from outside Twigo is a DFA whose search costs the same at each byte.
//!
//! [`ReadLogs`]: https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/cri-client/pkg/logs/logs.go#L316-L333
//! [`write`]: https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/cri-client/pkg/logs/logs.go#L238-L281

use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use futures::{AsyncReadExt, StreamExt, TryStreamExt, stream};
use kube::api::LogParams;
use serde_json::Value;
use twigo_cache::meta::MetaDecoder;
use twigo_cache::object::{Object, ObjectDecoder};
use twigo_cache::once::{self, Jobs};
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_cache::view::DfaFilter;
use twigo_ipc::{ErrorCode, IpcError, Level, LevelFilter, LogTarget};
use twigo_kinds::{PODS, Reach, Scope};
use twigo_kube::client::Clients;
use twigo_kube::errors;

use crate::logs::level::level;
use crate::logs::line;
use crate::logs::plan::containers;
use crate::logs::stream::readable;
use crate::logs::target::target;
use crate::logs::view::keeps_level;
use crate::pods::{Target, controlled_pods, selector_of};

/// The most entries a read returns, and the most lines of a container it judges when the level or
/// the filter drops some.
pub const MAX_LIMIT: usize = 1_000;

/// The most pods a read reads: the tab's ten streams at most, so one workload cannot read a
/// cluster's logs in one call.
const MAX_PODS: usize = 10;

/// What the bodies of all containers hold at most, which the containers share: 1 MiB.
const BYTES: usize = 1 << 20;

/// How many requests of a read are in flight: under the 20 that an actor other than the UI may
/// hold at once (`Budgets::default`), so a read leaves the rest to its other requests.
const PARALLEL: usize = 8;

pub struct Once {
    /// A pod, or a workload of the kinds a logs tab follows. Its `space` is the caller's: the
    /// clients already reach a context.
    pub target: LogTarget,
    /// The container to read in each pod, an init container too; none reads every container of
    /// each pod, its init containers left out.
    pub container: Option<String>,
    pub previous: bool,
    pub since: Option<Since>,
    pub level: LevelFilter,
    /// The lines' filter, in the list filter's dialect, as a logs tab's view takes it.
    pub filter: Option<DfaFilter>,
    /// How many of the newest entries to keep, 1 to [`MAX_LIMIT`].
    pub limit: usize,
}

/// Where the lines start, in whole seconds as the API server takes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Since {
    Ago(Duration),
    At(jiff::Timestamp),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub at: jiff::Timestamp,
    pub pod: String,
    pub container: String,
    pub level: Option<Level>,
    /// Styles dropped.
    pub text: String,
}

/// What cut a read's answer short, so that a caller narrows what it asks for instead of guessing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bound {
    /// The workload has more pods than were read: name one.
    Pods,
    /// A container had more lines than the read asked of it, its newest `limit`, or [`MAX_LIMIT`]
    /// where a level or a filter judges them: narrow with `since`.
    Lines,
    /// A container's share of the read's 1 MiB ended before its lines did: narrow with `since` or
    /// `container`.
    Bytes,
    /// More entries passed than `limit` keeps, the oldest dropped: narrow with `since`, the level or
    /// the filter, or raise `limit`.
    Limit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    /// In time order, the newest `limit` at most.
    pub entries: Vec<Entry>,
    pub pods: Vec<String>,
    /// The pods the target has, which only [`Bound::Pods`] makes more than those read.
    pub pods_total: usize,
    /// Each bound that cut what the server had, in the order of [`Bound`].
    pub truncated: Vec<Bound>,
}

struct Wanted {
    pod: String,
    container: String,
    /// Its pod has it, and its status shows no instance of it to read.
    idle: bool,
}

/// What a body's lines gave.
struct Judged {
    entries: Vec<Entry>,
    lines: bool,
    bytes: bool,
}

/// The bodies a read fetched, whose lines [`Fetched::read`] judges.
pub struct Fetched {
    bodies: Vec<Body>,
    level: LevelFilter,
    filter: Option<DfaFilter>,
    limit: usize,
    /// The lines asked of each container.
    tail_lines: Option<i64>,
    pods: Vec<String>,
    pods_total: usize,
}

/// One container's body.
struct Body {
    pod: String,
    container: String,
    bytes: Vec<u8>,
    /// It reached the bytes asked of it.
    cut: bool,
}

/// Fetches the last lines of `ask.target`'s containers once, as the logs tab would show them. A
/// container with no instance to read, as one that waits to start or has no previous instance, is
/// left out while another of the read has one; where none has, a read of `previous` says that no
/// instance is there, and any other asks the server, whose answer says why. A container a pod lacks
/// is asked of the server too. Any request that fails, the gate's refusal among them, ends the read
/// with its error. What it makes of the pods it reads runs as jobs of `jobs`.
pub async fn read_once(
    clients: &Clients,
    ask: Once,
    jobs: &impl Jobs,
) -> Result<Fetched, IpcError> {
    let Once {
        target: asked,
        container,
        previous,
        since,
        level,
        filter,
        limit,
    } = ask;
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(IpcError::new(
            ErrorCode::InternalRequest,
            format!("a read keeps 1 to {MAX_LIMIT} entries, not {limit}"),
        ));
    }
    let judges = level != LevelFilter::All || filter.is_some();
    let target = target(&asked)?;
    let (pods, pods_total) = pods_of(clients, &target, jobs).await?;
    let names: Vec<String> = pods.iter().map(|pod| pod.meta.name.to_string()).collect();
    let named = container.clone();
    let wanted = jobs
        .run(move || wanted(&pods, named.as_deref(), previous))
        .await;
    let busy: Vec<&Wanted> = wanted.iter().filter(|wanted| !wanted.idle).collect();
    let reads = if busy.is_empty() {
        if previous && !wanted.is_empty() {
            return Err(IpcError::new(
                ErrorCode::LogsNoPrevious,
                format!(
                    "no container of {} {} has a previous instance",
                    target.resource.name(),
                    target.name
                ),
            ));
        }
        wanted.iter().collect()
    } else {
        busy
    };

    let mut asks = LogParams {
        previous,
        timestamps: true,
        tail_lines: Some(count(if judges { MAX_LIMIT } else { limit })),
        limit_bytes: Some(count(BYTES / reads.len().max(1))),
        ..LogParams::default()
    };
    match since {
        Some(Since::Ago(ago)) => {
            asks.since_seconds = Some(i64::try_from(ago.as_secs().max(1)).unwrap_or(i64::MAX));
        }
        Some(Since::At(at)) => asks.since_time = Some(at),
        None => {}
    }
    let mut fetches = Vec::with_capacity(reads.len());
    for wanted in &reads {
        fetches.push(fetch(clients, &target.namespace, wanted, &asks));
    }
    let bodies = stream::iter(fetches)
        .buffered(PARALLEL)
        .try_collect()
        .await?;
    Ok(Fetched {
        bodies,
        level,
        filter,
        limit,
        tail_lines: asks.tail_lines,
        pods: names,
        pods_total,
    })
}

impl Fetched {
    /// The newest `limit` entries of the lines the level and the filter keep, in time order: the
    /// work of the read on up to 1 MiB of lines, which its caller runs where it wants. A line
    /// without the runtime's timestamp ends the read with its text.
    pub fn read(self) -> Result<Read, IpcError> {
        let mut truncated = Vec::new();
        if self.pods_total > MAX_PODS {
            truncated.push(Bound::Pods);
        }
        let mut entries = Vec::new();
        let (mut lines, mut bytes) = (false, false);
        for body in self.bodies {
            let judged = judge(body, self.level, self.filter.as_ref(), self.tail_lines)?;
            entries.extend(judged.entries);
            lines |= judged.lines;
            bytes |= judged.bytes;
        }
        if lines {
            truncated.push(Bound::Lines);
        }
        if bytes {
            truncated.push(Bound::Bytes);
        }
        entries.sort_by(|a, b| {
            a.at.cmp(&b.at)
                .then_with(|| a.pod.cmp(&b.pod))
                .then_with(|| a.container.cmp(&b.container))
        });
        if entries.len() > self.limit {
            truncated.push(Bound::Limit);
            entries.drain(..entries.len() - self.limit);
        }
        Ok(Read {
            entries,
            pods: self.pods,
            pods_total: self.pods_total,
            truncated,
        })
    }
}

fn count(number: usize) -> i64 {
    i64::try_from(number).unwrap_or(i64::MAX)
}

fn asked(found: usize, most: Option<i64>) -> bool {
    most.is_some_and(|most| count(found) >= most)
}

/// The newest [`MAX_PODS`] pods of `target`, in the order of their names, read whole, and how many
/// it has: a workload's pods are listed as their metadata, and only those kept are read whole. A
/// pod gone before it is read whole is left out.
async fn pods_of(
    clients: &Clients,
    target: &Target,
    jobs: &impl Jobs,
) -> Result<(Vec<Object>, usize), IpcError> {
    let namespace = Scope::Namespace(target.namespace.clone());
    let pods_path = PODS.resource().path(&namespace);
    let object = once::named(
        clients,
        &target.resource.path(&namespace),
        Format::Object,
        &target.name,
        &mut ObjectDecoder::new(),
        jobs,
    )
    .await?
    .ok_or_else(|| target.gone())?;
    if target.reach == Reach::Pod {
        return Ok((vec![object], 1));
    }
    let controlled = match target.reach {
        Reach::Through(kind) => {
            let collection = Collection {
                path: &kind.resource().path(&namespace),
                format: Format::Metadata,
                selectors: Selectors::NONE,
            };
            let rows =
                once::paged_in(clients, &collection, &mut MetaDecoder, usize::MAX, jobs).await?;
            Some(rows.items.into_iter().map(Arc::new).collect::<Vec<_>>())
        }
        Reach::Pod | Reach::Owns => None,
    };
    let Some(selector) = selector_of(&object, || controlled.clone()).flatten() else {
        return Ok((Vec::new(), 0));
    };
    let picked = Selectors {
        field: None,
        label: (!selector.is_empty()).then_some(selector),
    };
    let collection = Collection {
        path: &pods_path,
        format: Format::Metadata,
        selectors: &picked,
    };
    let listed = once::paged_in(clients, &collection, &mut MetaDecoder, usize::MAX, jobs).await?;
    let mut pods = controlled_pods(
        &object,
        controlled.as_deref(),
        listed.items.into_iter().map(Arc::new).collect(),
    );
    let total = pods.len();
    pods.sort_by(|a, b| {
        b.meta
            .created
            .cmp(&a.meta.created)
            .then_with(|| a.meta.name.cmp(&b.meta.name))
    });
    pods.truncate(MAX_PODS);
    pods.sort_by(|a, b| a.meta.name.cmp(&b.meta.name));
    let names: Vec<Box<str>> = pods.iter().map(|pod| pod.meta.name.clone()).collect();
    let read: Vec<Option<Object>> = stream::iter(names)
        .map(|name| whole(clients, &pods_path, name, jobs))
        .buffered(PARALLEL)
        .try_collect()
        .await?;
    Ok((read.into_iter().flatten().collect(), total))
}

/// The pod `name` of the collection at `path`, read whole; none where it is gone.
async fn whole(
    clients: &Clients,
    path: &str,
    name: Box<str>,
    jobs: &impl Jobs,
) -> Result<Option<Object>, IpcError> {
    let mut decoder = ObjectDecoder::new();
    once::named(clients, path, Format::Object, &name, &mut decoder, jobs).await
}

fn wanted(pods: &[Object], named: Option<&str>, previous: bool) -> Vec<Wanted> {
    pods.iter()
        .filter_map(|pod| {
            let json: Value = serde_json::from_str(pod.json.get()).ok()?;
            let has = containers(&json);
            let picked: Vec<String> = match named {
                Some(name) => vec![name.to_owned()],
                None => json["spec"]["containers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|container| container["name"].as_str().map(str::to_owned))
                    .collect(),
            };
            Some(
                picked
                    .into_iter()
                    .map(|container| Wanted {
                        pod: pod.meta.name.to_string(),
                        idle: has.contains(&container) && !readable(&json, &container, previous),
                        container,
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .flatten()
        .collect()
}

async fn fetch(
    clients: &Clients,
    namespace: &str,
    wanted: &Wanted,
    asks: &LogParams,
) -> Result<Body, IpcError> {
    let params = LogParams {
        container: Some(wanted.container.clone()),
        ..asks.clone()
    };
    let path = PODS
        .resource()
        .path(&Scope::Namespace(namespace.to_owned()));
    let request = kube::core::Request::new(path)
        .logs(&wanted.pod, &params)
        .map_err(|error| {
            IpcError::new(
                ErrorCode::InternalRequest,
                format!("could not build the log request: {error}"),
            )
        })?;
    let body = clients
        .api
        .request_stream(request)
        .await
        .map_err(|error| errors::request(&error))?;
    let mut body = pin!(body);
    let mut bytes = Vec::new();
    body.read_to_end(&mut bytes).await.map_err(|error| {
        IpcError::new(
            ErrorCode::ConnectLost,
            format!("the log's body broke: {error}"),
        )
    })?;
    Ok(Body {
        pod: wanted.pod.clone(),
        container: wanted.container.clone(),
        cut: asked(bytes.len(), params.limit_bytes),
        bytes,
    })
}

/// The entries of `body` that `level_filter` and `filter` keep, and whether it held more lines than
/// `tail_lines` or was cut at its bytes.
fn judge(
    body: Body,
    level_filter: LevelFilter,
    filter: Option<&DfaFilter>,
    tail_lines: Option<i64>,
) -> Result<Judged, IpcError> {
    let bytes = &body.bytes;
    let whole = match bytes.iter().rposition(|byte| *byte == b'\n') {
        Some(end) if body.cut => &bytes[..=end],
        None if body.cut => &[],
        _ => &bytes[..],
    };
    let mut entries = Vec::new();
    let mut lines = 0;
    for raw in whole
        .split(|byte| *byte == b'\n')
        .filter(|raw| !raw.is_empty())
    {
        lines += 1;
        let parsed = line::parse(raw);
        let Some(at) = parsed.at else {
            return Err(IpcError::new(ErrorCode::LogsStreamFailed, parsed.text));
        };
        let level = level(&parsed.text);
        if keeps_level(level_filter, level)
            && filter.is_none_or(|filter| filter.keeps(&parsed.text))
        {
            entries.push(Entry {
                at: jiff::Timestamp::from_nanosecond(i128::from(at))
                    .expect("an i64's nanoseconds are a time"),
                pod: body.pod.clone(),
                container: body.container.clone(),
                level,
                text: parsed.text,
            });
        }
    }
    Ok(Judged {
        entries,
        lines: asked(lines, tail_lines),
        bytes: body.cut,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicBool, Ordering};

    use serde_json::json;
    use twigo_ipc::{Gvr, Namespaces};
    use twigo_kube::client::Actor;
    use twigo_policy::{Policy, Steward};

    use super::*;
    use crate::logs::fake::{Fake, NAMESPACE};

    const SECOND: i64 = 1_000_000_000;
    const T0: i64 = 1_793_700_000 * SECOND;

    fn target(group: &str, resource: &str, name: &str) -> LogTarget {
        LogTarget {
            space: "kind-test".to_owned(),
            gvr: Gvr {
                group: group.to_owned(),
                version: "v1".to_owned(),
                resource: resource.to_owned(),
            },
            namespace: NAMESPACE.to_owned(),
            name: name.to_owned(),
        }
    }

    fn ask(target: LogTarget) -> Once {
        Once {
            target,
            container: None,
            previous: false,
            since: None,
            level: LevelFilter::All,
            filter: None,
            limit: 100,
        }
    }

    fn deployment() -> LogTarget {
        target("apps", "deployments", "web")
    }

    fn pod(name: &str) -> LogTarget {
        target("", "pods", name)
    }

    fn pod_json(name: &str, age: i64, owner: Option<(&str, &str)>, containers: &[&str]) -> Value {
        let created = jiff::Timestamp::from_second(1_793_700_000 + age).unwrap();
        let mut pod = json!({
            "metadata": {
                "name": name,
                "uid": format!("uid-{name}"),
                "labels": { "app": "web" },
                "creationTimestamp": created.to_string(),
            },
            "spec": {
                "containers": containers.iter().map(|c| json!({ "name": c })).collect::<Vec<_>>(),
            },
            "status": {
                "containerStatuses": containers.iter().map(|c| json!({
                    "name": c,
                    "containerID": format!("containerd://{name}-{c}"),
                    "state": { "running": {} },
                })).collect::<Vec<_>>(),
            },
        });
        if let Some((kind, uid)) = owner {
            pod["metadata"]["ownerReferences"] = json!([{
                "apiVersion": "apps/v1", "kind": kind, "name": uid, "uid": uid, "controller": true,
            }]);
        }
        pod
    }

    fn web(fake: &Fake) {
        fake.object(
            "apps",
            "deployments",
            json!({
                "metadata": { "name": "web", "uid": "d-web" },
                "spec": { "selector": { "matchLabels": { "app": "web" } } },
            }),
        );
        fake.object(
            "apps",
            "replicasets",
            json!({ "metadata": {
                "name": "web-1",
                "uid": "rs-web-1",
                "ownerReferences": [{
                    "apiVersion": "apps/v1", "kind": "Deployment", "name": "web",
                    "uid": "d-web", "controller": true,
                }],
            } }),
        );
    }

    fn running(fake: &Fake, name: &str, age: i64, containers: &[&str]) {
        fake.pod(pod_json(
            name,
            age,
            Some(("ReplicaSet", "rs-web-1")),
            containers,
        ));
        for container in containers {
            fake.serve(name, container, Some("run"), None);
        }
    }

    fn write(fake: &Fake, pod: &str, container: &str, at: i64, text: &str) {
        fake.write(pod, container, "run", T0 + at * SECOND, text);
    }

    fn texts(read: &Read) -> Vec<&str> {
        read.entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect()
    }

    struct Here;

    impl Jobs for Here {
        fn run<T: Send + 'static>(
            &self,
            job: impl FnOnce() -> T + Send + 'static,
        ) -> impl Future<Output = T> + Send {
            std::future::ready(job())
        }
    }

    async fn read(fake: &Fake, ask: Once) -> Result<Read, IpcError> {
        let clients = fake.clients_through(twigo_kube::client::Gate::unrestricted());
        read_through(&clients, ask).await
    }

    async fn read_through(clients: &Clients, ask: Once) -> Result<Read, IpcError> {
        tokio::time::timeout(Duration::from_secs(5), read_once(clients, ask, &Here))
            .await
            .expect("a read ends with the logs it has, whatever a follow would do")?
            .read()
    }

    #[tokio::test]
    async fn a_workloads_pods_are_read_once_and_merged_in_time_order() {
        let fake = Fake::default();
        web(&fake);
        running(&fake, "web-1-a", 1, &["app"]);
        running(&fake, "web-1-b", 2, &["app"]);
        fake.pod(pod_json("stranger", 3, None, &["app"]));
        fake.serve("stranger", "app", Some("run"), None);
        write(&fake, "web-1-a", "app", 1, "a1");
        write(&fake, "web-1-b", "app", 2, "b2");
        write(&fake, "web-1-a", "app", 3, "a3");
        write(&fake, "web-1-b", "app", 4, "level=warn b4");
        write(&fake, "stranger", "app", 5, "stranger");

        let read = read(&fake, ask(deployment())).await.unwrap();

        assert_eq!(texts(&read), ["a1", "b2", "a3", "level=warn b4"]);
        assert_eq!(read.pods, ["web-1-a", "web-1-b"]);
        assert_eq!(read.pods_total, 2);
        assert_eq!(read.truncated, []);
        assert_eq!(
            read.entries[3],
            Entry {
                at: jiff::Timestamp::from_nanosecond(i128::from(T0 + 4 * SECOND)).unwrap(),
                pod: "web-1-b".to_owned(),
                container: "app".to_owned(),
                level: Some(Level::Warn),
                text: "level=warn b4".to_owned(),
            }
        );
        let reads = fake.reads();
        assert_eq!(reads.len(), 2);
        for (_, query) in reads {
            assert_eq!(query.get("timestamps").map(String::as_str), Some("true"));
            assert_eq!(query.get("container").map(String::as_str), Some("app"));
            assert!(!query.contains_key("follow"), "{query:?}");
        }
        assert_eq!(fake.requests("watch=true"), 0);
    }

    #[tokio::test]
    async fn the_newest_limit_of_the_entries_are_kept_in_time_order() {
        let fake = Fake::default();
        web(&fake);
        running(&fake, "web-1-a", 1, &["app"]);
        running(&fake, "web-1-b", 2, &["app"]);
        write(&fake, "web-1-a", "app", 1, "a1");
        write(&fake, "web-1-b", "app", 2, "b2");
        write(&fake, "web-1-a", "app", 3, "a3");
        write(&fake, "web-1-b", "app", 4, "b4");

        let read = read(
            &fake,
            Once {
                limit: 3,
                ..ask(deployment())
            },
        )
        .await
        .unwrap();

        assert_eq!(texts(&read), ["b2", "a3", "b4"]);
        assert_eq!(read.truncated, [Bound::Limit]);
    }

    #[tokio::test]
    async fn a_container_with_more_lines_than_asked_of_it_says_so() {
        let fake = Fake::default();
        web(&fake);
        running(&fake, "web-1-a", 1, &["app"]);
        for at in 1..=5 {
            write(&fake, "web-1-a", "app", at, &format!("line {at}"));
        }

        let read = read(
            &fake,
            Once {
                limit: 3,
                ..ask(deployment())
            },
        )
        .await
        .unwrap();

        assert_eq!(texts(&read), ["line 3", "line 4", "line 5"]);
        assert_eq!(read.truncated, [Bound::Lines]);
    }

    #[tokio::test]
    async fn the_level_and_the_filter_keep_the_lines_a_logs_view_keeps() {
        let fake = Fake::default();
        web(&fake);
        running(&fake, "web-1-a", 1, &["app"]);
        for (at, text) in [
            (1, "level=info started"),
            (2, "level=warn slow query"),
            (3, "level=error boom"),
            (4, "level=warn healthz slow"),
            (5, "slow without a level"),
        ] {
            write(&fake, "web-1-a", "app", at, text);
        }

        let read = read(
            &fake,
            Once {
                level: LevelFilter::Warn,
                filter: DfaFilter::build("!healthz").unwrap(),
                ..ask(deployment())
            },
        )
        .await
        .unwrap();

        assert_eq!(texts(&read), ["level=warn slow query", "level=error boom"]);
        assert_eq!(
            read.entries
                .iter()
                .map(|entry| entry.level)
                .collect::<Vec<_>>(),
            [Some(Level::Warn), Some(Level::Error)]
        );
    }

    #[tokio::test]
    async fn a_level_or_a_filter_judges_more_lines_than_the_limit_keeps() {
        let fake = Fake::default();
        web(&fake);
        running(&fake, "web-1-a", 1, &["app"]);
        for at in 1..=300 {
            let text = if at % 100 == 0 { "error" } else { "fine" };
            write(&fake, "web-1-a", "app", at, &format!("{text} {at}"));
        }

        let read = read(
            &fake,
            Once {
                filter: DfaFilter::build("error").unwrap(),
                limit: 2,
                ..ask(deployment())
            },
        )
        .await
        .unwrap();

        assert_eq!(texts(&read), ["error 200", "error 300"]);
        assert_eq!(read.truncated, [Bound::Limit]);
        let asked = &fake.reads()[0].1;
        assert_eq!(asked.get("tailLines").map(String::as_str), Some("1000"));
    }

    #[tokio::test]
    async fn the_containers_share_a_mebibyte_and_a_body_that_reaches_it_was_cut() {
        let fake = Fake::default();
        web(&fake);
        let line = "é".repeat(51_200);
        running(&fake, "web-1-a", 1, &["app"]);
        for at in 1..=12 {
            write(&fake, "web-1-a", "app", at, &line);
        }
        let read_one = read(&fake, ask(deployment())).await.unwrap();
        assert_eq!(read_one.entries.len(), 10);
        assert_eq!(read_one.entries[9].at.as_second(), 1_793_700_000 + 10);
        assert_eq!(read_one.truncated, [Bound::Bytes]);

        let fake = Fake::default();
        web(&fake);
        let line = "x".repeat(200 << 10);
        running(&fake, "web-1-a", 1, &["app", "proxy"]);
        for container in ["app", "proxy"] {
            for at in 1..=3 {
                write(&fake, "web-1-a", container, at, &line);
            }
        }
        let read_two = read(&fake, ask(deployment())).await.unwrap();
        assert_eq!(read_two.entries.len(), 4);
        assert_eq!(read_two.truncated, [Bound::Bytes]);
        let asked: Vec<_> = fake
            .reads()
            .into_iter()
            .map(|(_, query)| query["limitBytes"].clone())
            .collect();
        assert_eq!(asked, ["524288", "524288"]);
    }

    #[tokio::test]
    async fn a_workload_with_more_than_ten_pods_reads_the_newest_ten() {
        let fake = Fake::default();
        web(&fake);
        for number in 0..12 {
            let name = format!("web-1-{number:02}");
            running(&fake, &name, number, &["app"]);
            write(&fake, &name, "app", number, &format!("from {number}"));
        }

        let read = read(&fake, ask(deployment())).await.unwrap();

        let names: Vec<String> = (2..12).map(|number| format!("web-1-{number:02}")).collect();
        assert_eq!(read.pods, names);
        assert_eq!(read.pods_total, 12);
        assert_eq!(read.truncated, [Bound::Pods]);
        assert_eq!(read.entries.len(), 10);
        assert_eq!(read.entries[0].text, "from 2");
        assert_eq!(fake.requests("pods?labelSelector="), 1);
        assert_eq!(fake.requests("pods?includeObject=Object"), 10);
    }

    struct Deleting {
        fake: Fake,
        pod: &'static str,
        deleted: AtomicBool,
    }

    impl Jobs for Deleting {
        fn run<T: Send + 'static>(
            &self,
            job: impl FnOnce() -> T + Send + 'static,
        ) -> impl Future<Output = T> + Send {
            if self.fake.requests("pods?labelSelector=") > 0
                && !self.deleted.swap(true, Ordering::SeqCst)
            {
                self.fake.delete(self.pod);
            }
            std::future::ready(job())
        }
    }

    #[tokio::test]
    async fn a_pod_gone_between_the_list_and_its_whole_read_is_left_out_of_a_workloads_logs() {
        let fake = Fake::default();
        web(&fake);
        running(&fake, "web-1-a", 1, &["app"]);
        running(&fake, "web-1-b", 2, &["app"]);
        write(&fake, "web-1-a", "app", 1, "a1");
        write(&fake, "web-1-b", "app", 2, "b2");
        let clients = fake.clients_through(twigo_kube::client::Gate::unrestricted());
        let jobs = Deleting {
            fake: fake.clone(),
            pod: "web-1-b",
            deleted: AtomicBool::new(false),
        };

        let read = read_once(&clients, ask(deployment()), &jobs)
            .await
            .unwrap()
            .read()
            .unwrap();

        assert_eq!(texts(&read), ["a1"]);
        assert_eq!(read.pods, ["web-1-a"]);
        assert_eq!(fake.requests("pods?includeObject=Object"), 2);
    }

    #[tokio::test]
    async fn a_cron_jobs_pods_are_those_of_the_jobs_it_controls() {
        let fake = Fake::default();
        fake.object(
            "batch",
            "cronjobs",
            json!({
                "metadata": { "name": "nightly", "uid": "c-nightly" },
                "spec": { "jobTemplate": {} },
            }),
        );
        for (job, uid, owner) in [
            ("nightly-1", "job-n1", Some("c-nightly")),
            ("other-1", "job-o1", None),
        ] {
            let mut object = json!({ "metadata": { "name": job, "uid": uid } });
            if let Some(owner) = owner {
                object["metadata"]["ownerReferences"] = json!([{
                    "apiVersion": "batch/v1", "kind": "CronJob", "name": "nightly",
                    "uid": owner, "controller": true,
                }]);
            }
            fake.object("batch", "jobs", object);
            let name = format!("{job}-pod");
            let mut pod = pod_json(&name, 1, Some(("Job", uid)), &["app"]);
            pod["metadata"]["labels"] = json!({ "batch.kubernetes.io/controller-uid": uid });
            fake.pod(pod);
            fake.serve(&name, "app", Some("run"), None);
            write(&fake, &name, "app", 1, job);
        }

        let read = read(&fake, ask(target("batch", "cronjobs", "nightly")))
            .await
            .unwrap();

        assert_eq!(texts(&read), ["nightly-1"]);
    }

    #[tokio::test]
    async fn previous_and_since_reach_each_request() {
        let fake = Fake::default();
        let mut crashed = pod_json("web-1-a", 1, None, &["app"]);
        crashed["status"]["containerStatuses"][0]["lastState"] =
            json!({ "terminated": { "containerID": "containerd://before" } });
        fake.pod(crashed);
        fake.serve("web-1-a", "app", Some("now"), Some("before"));
        fake.write("web-1-a", "app", "before", T0 + SECOND, "old 1");
        fake.write("web-1-a", "app", "before", T0 + 3 * SECOND, "old 3");
        fake.write("web-1-a", "app", "now", T0 + 4 * SECOND, "new 4");

        let at = jiff::Timestamp::from_nanosecond(i128::from(T0 + 2 * SECOND)).unwrap();
        let read = read(
            &fake,
            Once {
                previous: true,
                since: Some(Since::At(at)),
                ..ask(pod("web-1-a"))
            },
        )
        .await
        .unwrap();
        assert_eq!(texts(&read), ["old 3"]);
        let query = &fake.reads()[0].1;
        assert_eq!(query.get("previous").map(String::as_str), Some("true"));
        assert_eq!(query.get("sinceTime"), Some(&at.to_string()));
        assert!(!query.contains_key("sinceSeconds"));

        for (ago, seconds) in [(Duration::from_secs(300), "300"), (Duration::ZERO, "1")] {
            read_with(&fake, ago).await;
            let query = fake.reads().pop().unwrap().1;
            assert_eq!(query.get("sinceSeconds").map(String::as_str), Some(seconds));
            assert!(!query.contains_key("sinceTime"));
        }
    }

    async fn read_with(fake: &Fake, ago: Duration) {
        read(
            fake,
            Once {
                since: Some(Since::Ago(ago)),
                ..ask(pod("web-1-a"))
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_refused_log_request_ends_the_read_with_the_refusal() {
        for logs in [false, true] {
            let fake = Fake::default();
            fake.pod(pod_json("web-1-a", 1, None, &["app"]));
            fake.serve("web-1-a", "app", Some("run"), None);
            write(&fake, "web-1-a", "app", 1, "a line");
            let policy = Policy::open();
            let steward = Steward::of(&policy);
            let agent = steward.make_client("agent").unwrap();
            let clients = fake.clients_through(policy.gate("kind-test", Actor::Mcp(agent)));
            let namespaces = Namespaces::Only(BTreeSet::from([NAMESPACE.to_owned()]));
            steward
                .give(
                    agent,
                    "kind-test",
                    clients.cluster().digest(),
                    namespaces,
                    logs,
                )
                .unwrap();

            let read = read_through(&clients, ask(pod("web-1-a"))).await;

            if logs {
                assert_eq!(texts(&read.unwrap()), ["a line"]);
            } else {
                assert_eq!(read.unwrap_err().code, ErrorCode::PolicyBlocked);
                assert_eq!(fake.reads(), []);
                assert_eq!(fake.requests("fieldSelector"), 1);
            }
        }
    }

    #[tokio::test]
    async fn a_workload_leaves_out_the_containers_that_have_nothing_to_read() {
        let fake = Fake::default();
        web(&fake);
        running(&fake, "web-1-a", 1, &["app"]);
        write(&fake, "web-1-a", "app", 1, "a1");
        let mut waiting = pod_json("web-1-b", 2, Some(("ReplicaSet", "rs-web-1")), &["app"]);
        waiting["status"]["containerStatuses"] =
            json!([{ "name": "app", "state": { "waiting": { "reason": "ContainerCreating" } } }]);
        fake.pod(waiting);

        let first = read(&fake, ask(deployment())).await.unwrap();

        assert_eq!(texts(&first), ["a1"]);
        assert_eq!(fake.reads().len(), 1);
        assert_eq!(first.pods, ["web-1-a", "web-1-b"]);

        let error = read_pod_of(&fake, "web-1-b", false).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::ServerInvalid);
        assert_eq!(fake.reads().len(), 2);

        let error = read_pod_of(&fake, "web-1-a", true).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::LogsNoPrevious);
        assert_eq!(fake.reads().len(), 2);
    }

    #[tokio::test]
    async fn a_named_container_that_one_pod_lacks_ends_the_read_with_the_servers_answer() {
        let fake = Fake::default();
        web(&fake);
        running(&fake, "web-1-a", 1, &["app", "sidecar"]);
        running(&fake, "web-1-b", 2, &["app"]);
        write(&fake, "web-1-a", "sidecar", 1, "from the sidecar");

        let ask = Once {
            container: Some("sidecar".to_owned()),
            ..ask(deployment())
        };

        assert_eq!(
            read(&fake, ask).await.unwrap_err().code,
            ErrorCode::ServerInvalid
        );
    }

    async fn read_pod_of(fake: &Fake, name: &str, previous: bool) -> Result<Read, IpcError> {
        read(
            fake,
            Once {
                previous,
                ..ask(pod(name))
            },
        )
        .await
    }

    #[tokio::test]
    async fn what_cannot_be_read_is_refused_with_the_sessions_errors() {
        let fake = Fake::default();
        fake.pod(pod_json("web-1-a", 1, None, &["app"]));
        for (ask, code) in [
            (
                ask(target("", "services", "web")),
                ErrorCode::LogsUnsupportedTarget,
            ),
            (
                Once {
                    limit: 0,
                    ..ask(pod("web-1-a"))
                },
                ErrorCode::InternalRequest,
            ),
            (
                Once {
                    limit: MAX_LIMIT + 1,
                    ..ask(pod("web-1-a"))
                },
                ErrorCode::InternalRequest,
            ),
        ] {
            assert_eq!(read(&fake, ask).await.unwrap_err().code, code);
        }
        assert_eq!(fake.requests(""), 0);

        let gone = read(&fake, ask(pod("web-2-z"))).await.unwrap_err();
        assert_eq!(gone.code, ErrorCode::TargetGone);
    }
}
