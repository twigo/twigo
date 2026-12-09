//! The cluster the bench measures at 5,000, 20,000 and 50,000 pods (ARCHITECTURE 3.8), made and
//! checked by `twigo-bench fixture apply|check`.
//!
//! One shape, resized in place: 400 namespaces in three tiers, a hot set of 5,000 pods that the
//! churn restarts at every size, cold pods that make up the rest, and three ServiceAccounts that
//! read 30, 100 and 300 of the namespaces.

mod manifests;
mod shape;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use futures::stream::{self, StreamExt, TryStreamExt};
use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::{Namespace, Node, Pod, ServiceAccount};
use k8s_openapi::api::rbac::v1::{ClusterRoleBinding, RoleBinding, Subject};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{DeleteParams, DynamicObject, ListParams, Patch, PatchParams};
use kube::{Api, Client};
use serde::Serialize;
use tokio::time::Instant;
use twigo_kinds::quantity::Quantity;

use crate::cluster;
use manifests::{BINDING, NAMESPACES_ROLE, Object, READERS_NAMESPACE};
use shape::{HOT, NAMESPACES, Shape, namespace_name};

/// On every pod of the fixture, and on its Deployments and namespaces.
const FIXTURE_LABEL: &str = "bench.twigo.io/fixture";
/// On the hot pods, which the churn restarts.
pub const CHURN_LABEL: &str = "bench.twigo.io/churn";
const MANAGER: &str = "twigo-bench";
const REQUESTS: usize = 64;
const PAGE: u32 = 500;
const PODS_PAGE: u32 = 5_000;
const POLL: Duration = Duration::from_secs(5);
const STALL: Duration = Duration::from_secs(120);
/// The namespaces whose pods are the cluster's own, and the one the harness makes for its sessions.
const OWN: [&str; 3] = ["kube-system", "local-path-storage", "bench-sessions"];

pub struct Options {
    pub kubeconfig: PathBuf,
    pub pods: u32,
}

#[derive(Serialize)]
pub struct Summary {
    pods: u32,
    hot: u32,
    namespaces: usize,
    deployments: usize,
    nodes: usize,
}

impl Summary {
    fn of(shape: &Shape, seen: &Observed) -> Self {
        Self {
            pods: shape.pods,
            hot: HOT,
            namespaces: (0..NAMESPACES)
                .filter(|&index| seen.namespaces.contains(&namespace_name(index)))
                .count(),
            deployments: shape.workloads.len(),
            nodes: seen.nodes.count,
        }
    }
}

struct Nodes {
    count: usize,
    room: u64,
}

struct Seen {
    replicas: i32,
    available: i32,
    /// Whether it carries the fixture's label, which `apply` puts on every Deployment it makes.
    fixture: bool,
}

/// What the readers are made of in a cluster.
struct Readers {
    /// The ServiceAccounts of `bench-readers`.
    accounts: BTreeSet<String>,
    /// The subjects of the RoleBindings of the fixture's namespaces, by namespace and name.
    bindings: BTreeMap<(String, String), BTreeSet<String>>,
    /// The subjects of the ClusterRoleBinding that lets them read namespaces, if it exists.
    cluster_binding: Option<BTreeSet<String>>,
}

/// What a cluster holds, as far as the shape is concerned.
struct Observed {
    nodes: Nodes,
    /// The fixture's namespaces, and `bench-readers`, that exist.
    namespaces: BTreeSet<String>,
    readers: Readers,
    /// The Deployments of the fixture's namespaces, by namespace and name.
    deployments: BTreeMap<(String, String), Seen>,
    /// The fixture's pods in phase Running, and of them those with the churn label.
    running: usize,
    churned: usize,
    /// How many running pods outside the fixture carry the churn label, by namespace.
    strangers: BTreeMap<String, usize>,
    /// How many other running pods are neither the fixture's nor in a namespace of [`OWN`], by
    /// namespace.
    others: BTreeMap<String, usize>,
}

/// One way a cluster differs from the shape, and how far off it is, in pods or objects, so that
/// a cluster coming closer to the shape is told from one that stands still.
struct Mismatch {
    line: String,
    off: u64,
    /// `apply` stops on it at once: it removes none of these, a person does.
    by_hand: bool,
}

impl Mismatch {
    fn new(line: String, off: u64) -> Self {
        Self {
            line,
            off,
            by_hand: false,
        }
    }

    fn by_hand(line: String) -> Self {
        Self {
            line,
            off: 1,
            by_hand: true,
        }
    }
}

pub async fn apply(options: &Options) -> Result<Summary, String> {
    let shape = Shape::new(options.pods)?;
    let client = cluster::connect(&options.kubeconfig, REQUESTS).await?;
    if let Some(short) = short_of_room(&nodes(&client).await?, shape.pods) {
        return Err(short);
    }
    let started = std::time::Instant::now();

    let deployments = deployments(&client).await?;
    let gone = removable(&shape, &deployments);
    eprintln!(
        "removing {} Deployments that this size does not have",
        gone.len()
    );
    stream::iter(gone)
        .map(|(namespace, name)| {
            let api = Api::<Deployment>::namespaced(client.clone(), namespace);
            async move {
                match api.delete(name, &DeleteParams::background()).await {
                    Err(kube::Error::Api(status)) if status.code == 404 => Ok(()),
                    result => result
                        .map(drop)
                        .map_err(|e| format!("deleting {namespace}/{name}: {e}")),
                }
            }
        })
        .buffer_unordered(REQUESTS)
        .try_collect::<()>()
        .await?;

    for stage in manifests::stages(&shape) {
        eprintln!("applying {} objects", stage.len());
        apply_stage(&client, &stage).await?;
    }
    let observed = settle(&shape, async || observe(&client).await).await?;
    eprintln!("applied in {} s", started.elapsed().as_secs());
    print_storage(&client).await;
    Ok(Summary::of(&shape, &observed))
}

pub async fn check(options: &Options) -> Result<Summary, String> {
    let shape = Shape::new(options.pods)?;
    let client = cluster::connect(&options.kubeconfig, REQUESTS).await?;
    let observed = observe(&client).await?;
    let found = mismatches(&shape, &observed);
    if !found.is_empty() {
        return Err(format!(
            "the cluster is not the shape for {} pods:\n{}",
            shape.pods,
            listed(&found)
        ));
    }
    Ok(Summary::of(&shape, &observed))
}

/// The first of `found`, a line each, for a message.
fn listed(found: &[Mismatch]) -> String {
    let mut lines: Vec<String> = found
        .iter()
        .take(20)
        .map(|mismatch| format!("  {}", mismatch.line))
        .collect();
    if found.len() > lines.len() {
        lines.push(format!("  and {} more", found.len() - lines.len()));
    }
    lines.join("\n")
}

/// Every way `seen` differs from `shape`: what `check` fails on, and what `apply` waits out.
fn mismatches(shape: &Shape, seen: &Observed) -> Vec<Mismatch> {
    let mut found: Vec<Mismatch> = short_of_room(&seen.nodes, shape.pods)
        .map(|line| Mismatch::new(line, 1))
        .into_iter()
        .collect();
    for namespace in fixture_namespaces().filter(|name| !seen.namespaces.contains(name)) {
        found.push(Mismatch::new(format!("{namespace}: no such namespace"), 1));
    }
    found.extend(reader_mismatches(shape, &seen.readers));
    for workload in &shape.workloads {
        let key = (namespace_name(workload.namespace), workload.name.clone());
        let at = format!("{}/{}", key.0, key.1);
        match seen.deployments.get(&key) {
            None => found.push(Mismatch::new(format!("{at}: no such Deployment"), 1)),
            Some(deployment) if i64::from(deployment.replicas) != i64::from(workload.replicas) => {
                found.push(Mismatch::new(
                    format!(
                        "{at}: {} replicas, the shape has {}",
                        deployment.replicas, workload.replicas
                    ),
                    i64::from(deployment.replicas).abs_diff(i64::from(workload.replicas)),
                ));
            }
            Some(deployment) if deployment.available != deployment.replicas => {
                found.push(Mismatch::new(
                    format!(
                        "{at}: {} of {} replicas available",
                        deployment.available, deployment.replicas
                    ),
                    i64::from(deployment.available).abs_diff(i64::from(deployment.replicas)),
                ));
            }
            Some(_) => {}
        }
    }
    for (namespace, name, stray) in strays(shape, &seen.deployments) {
        let line = format!("{namespace}/{name}: a Deployment the shape does not have");
        found.push(if stray.fixture {
            Mismatch::new(line, 1)
        } else {
            Mismatch::by_hand(format!(
                "{line}, and not the fixture's (it lacks the label {FIXTURE_LABEL}=true): remove it by hand"
            ))
        });
    }
    if seen.running != shape.pods as usize {
        found.push(Mismatch::new(
            format!(
                "{} fixture pods run, the shape has {}",
                seen.running, shape.pods
            ),
            seen.running.abs_diff(shape.pods as usize) as u64,
        ));
    }
    for (namespace, pods) in &seen.strangers {
        found.push(Mismatch::by_hand(format!(
            "{namespace}: {pods} running pods carry the churn label and are not the fixture's, so the churn restarts them too: remove them by hand"
        )));
    }
    for (namespace, pods) in &seen.others {
        found.push(Mismatch::by_hand(format!(
            "{namespace}: {pods} running pods are not the fixture's, and a list of every namespace shows them too: remove them by hand"
        )));
    }
    if seen.churned != HOT as usize {
        found.push(Mismatch::new(
            format!(
                "{} running pods carry the churn label, the shape has {HOT}",
                seen.churned
            ),
            seen.churned.abs_diff(HOT as usize) as u64,
        ));
    }
    found
}

/// The namespaces of the shape: the 400 that hold pods, and the readers'.
fn fixture_namespaces() -> impl Iterator<Item = String> {
    (0..NAMESPACES)
        .map(namespace_name)
        .chain([READERS_NAMESPACE.to_owned()])
}

/// How a subject of a binding is written in what is compared.
fn subject(kind: &str, namespace: Option<&str>, name: &str) -> String {
    match namespace {
        Some(namespace) => format!("{kind}:{namespace}/{name}"),
        None => format!("{kind}:{name}"),
    }
}

fn account(name: &str) -> String {
    subject("ServiceAccount", Some(READERS_NAMESPACE), name)
}

fn joined(subjects: &BTreeSet<String>) -> String {
    subjects
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The readers' ServiceAccounts, the RoleBindings that give them their namespaces and the
/// ClusterRoleBinding that lets them read namespaces, each with the subjects the shape gives it.
fn reader_mismatches(shape: &Shape, seen: &Readers) -> Vec<Mismatch> {
    let mut found = Vec::new();
    for reader in &shape.readers {
        if !seen.accounts.contains(&reader.name) {
            found.push(Mismatch::new(
                format!(
                    "{READERS_NAMESPACE}/{}: no such ServiceAccount",
                    reader.name
                ),
                1,
            ));
        }
    }
    let wanted: BTreeMap<(String, String), BTreeSet<String>> = shape
        .bindings()
        .into_iter()
        .map(|(namespace, readers)| {
            let key = (namespace_name(namespace), BINDING.to_owned());
            (key, readers.into_iter().map(account).collect())
        })
        .collect();
    for (key, subjects) in &wanted {
        let at = format!("{}/{}", key.0, key.1);
        match seen.bindings.get(key) {
            None => found.push(Mismatch::new(format!("{at}: no such RoleBinding"), 1)),
            Some(bound) if bound != subjects => found.push(Mismatch::new(
                format!(
                    "{at}: a RoleBinding of {}, the shape has {}",
                    joined(bound),
                    joined(subjects)
                ),
                1,
            )),
            Some(_) => {}
        }
    }
    for (namespace, name) in seen
        .bindings
        .keys()
        .filter(|key| !wanted.contains_key(*key))
    {
        found.push(Mismatch::by_hand(format!(
            "{namespace}/{name}: a RoleBinding the shape does not have: remove it by hand"
        )));
    }
    let everyone: BTreeSet<String> = shape
        .readers
        .iter()
        .map(|reader| account(&reader.name))
        .collect();
    match &seen.cluster_binding {
        None => found.push(Mismatch::new(
            format!("{NAMESPACES_ROLE}: no such ClusterRoleBinding"),
            1,
        )),
        Some(bound) if *bound != everyone => found.push(Mismatch::new(
            format!(
                "{NAMESPACES_ROLE}: a ClusterRoleBinding of {}, the shape has {}",
                joined(bound),
                joined(&everyone)
            ),
            1,
        )),
        Some(_) => {}
    }
    found
}

fn short_of_room(nodes: &Nodes, pods: u32) -> Option<String> {
    (nodes.room < u64::from(pods)).then(|| {
        format!(
            "the {} kwok nodes have room for {} pods, fewer than the {pods} asked for (bench/cluster.sh up, with TWIGO_BENCH_NODES)",
            nodes.count, nodes.room
        )
    })
}

/// The Deployments of the fixture's namespaces that the shape does not have.
fn strays<'a>(
    shape: &Shape,
    deployments: &'a BTreeMap<(String, String), Seen>,
) -> Vec<(&'a str, &'a str, &'a Seen)> {
    let known: HashSet<(String, String)> = shape
        .workloads
        .iter()
        .map(|workload| (namespace_name(workload.namespace), workload.name.clone()))
        .collect();
    deployments
        .iter()
        .filter(|(key, _)| !known.contains(*key))
        .map(|((namespace, name), seen)| (namespace.as_str(), name.as_str(), seen))
        .collect()
}

/// What `apply` deletes: the strays that are the fixture's own.
fn removable<'a>(
    shape: &Shape,
    deployments: &'a BTreeMap<(String, String), Seen>,
) -> Vec<(&'a str, &'a str)> {
    strays(shape, deployments)
        .into_iter()
        .filter(|(_, _, stray)| stray.fixture)
        .map(|(namespace, name, _)| (namespace, name))
        .collect()
}

async fn observe(client: &Client) -> Result<Observed, String> {
    let nodes = nodes(client).await?;
    let namespaces = namespaces(client).await?;
    let readers = readers(client).await?;
    let deployments = deployments(client).await?;
    let pods = pods(client).await?;
    Ok(Observed {
        nodes,
        namespaces,
        readers,
        deployments,
        running: pods.running,
        churned: pods.churned,
        strangers: pods.strangers,
        others: pods.others,
    })
}

async fn nodes(client: &Client) -> Result<Nodes, String> {
    let params = ListParams::default().labels("type=kwok");
    let nodes = Api::<Node>::all(client.clone())
        .list(&params)
        .await
        .map_err(|e| format!("listing the kwok nodes: {e}"))?;
    let room = nodes.items.iter().filter_map(pods_allowed).sum();
    Ok(Nodes {
        count: nodes.items.len(),
        room,
    })
}

/// What the API server prints of a node's `pods` is `1k` for a thousand.
fn pods_allowed(node: &Node) -> Option<u64> {
    let pods = node.status.as_ref()?.allocatable.as_ref()?.get("pods")?;
    u64::try_from(Quantity::parse(&pods.0)?.value()).ok()
}

async fn namespaces(client: &Client) -> Result<BTreeSet<String>, String> {
    let api = Api::<Namespace>::all(client.clone());
    let wanted: HashSet<String> = fixture_namespaces().collect();
    let mut found = BTreeSet::new();
    cluster::for_each(
        ListParams::default().limit(PAGE),
        async |params| api.list_metadata(params).await,
        |namespace| {
            if let Some(name) = namespace.metadata.name.filter(|name| wanted.contains(name)) {
                found.insert(name);
            }
        },
    )
    .await
    .map_err(|e| format!("listing the namespaces: {e}"))?;
    Ok(found)
}

async fn readers(client: &Client) -> Result<Readers, String> {
    let accounts_api = Api::<ServiceAccount>::namespaced(client.clone(), READERS_NAMESPACE);
    let mut accounts = BTreeSet::new();
    cluster::for_each(
        ListParams::default().limit(PAGE),
        async |params| accounts_api.list_metadata(params).await,
        |account| accounts.extend(account.metadata.name),
    )
    .await
    .map_err(|e| format!("listing the ServiceAccounts of {READERS_NAMESPACE}: {e}"))?;

    let bindings_api = Api::<RoleBinding>::all(client.clone());
    let fixture: HashSet<String> = fixture_namespaces().collect();
    let mut bindings = BTreeMap::new();
    cluster::for_each(
        ListParams::default().limit(PAGE),
        async |params| bindings_api.list(params).await,
        |binding: RoleBinding| {
            let (Some(namespace), Some(name)) = (binding.metadata.namespace, binding.metadata.name)
            else {
                return;
            };
            if fixture.contains(&namespace) {
                bindings.insert((namespace, name), subject_set(binding.subjects));
            }
        },
    )
    .await
    .map_err(|e| format!("listing the RoleBindings: {e}"))?;

    let cluster_binding = Api::<ClusterRoleBinding>::all(client.clone())
        .get_opt(NAMESPACES_ROLE)
        .await
        .map_err(|e| format!("reading the ClusterRoleBinding {NAMESPACES_ROLE}: {e}"))?
        .map(|binding| subject_set(binding.subjects));
    Ok(Readers {
        accounts,
        bindings,
        cluster_binding,
    })
}

fn subject_set(subjects: Option<Vec<Subject>>) -> BTreeSet<String> {
    subjects
        .unwrap_or_default()
        .iter()
        .map(|s| subject(&s.kind, s.namespace.as_deref(), &s.name))
        .collect()
}

async fn deployments(client: &Client) -> Result<BTreeMap<(String, String), Seen>, String> {
    let api = Api::<Deployment>::all(client.clone());
    let fixture: HashSet<String> = (0..NAMESPACES).map(namespace_name).collect();
    let mut found = BTreeMap::new();
    cluster::for_each(
        ListParams::default().limit(PAGE),
        async |params| api.list(params).await,
        |deployment: Deployment| {
            let ours = is_true(&deployment.metadata, FIXTURE_LABEL);
            let (Some(namespace), Some(name)) =
                (deployment.metadata.namespace, deployment.metadata.name)
            else {
                return;
            };
            if fixture.contains(&namespace) {
                let replicas = deployment.spec.replicas.unwrap_or(1);
                let available = deployment
                    .status
                    .and_then(|status| status.available_replicas)
                    .unwrap_or(0);
                found.insert(
                    (namespace, name),
                    Seen {
                        replicas,
                        available,
                        fixture: ours,
                    },
                );
            }
        },
    )
    .await
    .map_err(|e| format!("listing the Deployments: {e}"))?;
    Ok(found)
}

struct Pods {
    running: usize,
    churned: usize,
    strangers: BTreeMap<String, usize>,
    others: BTreeMap<String, usize>,
}

/// Whether `label` is `true` on an object.
fn is_true(metadata: &ObjectMeta, label: &str) -> bool {
    metadata
        .labels
        .as_ref()
        .is_some_and(|labels| labels.get(label).is_some_and(|value| value == "true"))
}

/// The running pods of the fixture, and those that are not its own: the ones the churn would
/// restart, and the ones outside the namespaces of [`OWN`]. Counted from their metadata alone.
async fn pods(client: &Client) -> Result<Pods, String> {
    let api = Api::<Pod>::all(client.clone());
    let running = |selector: String| {
        ListParams::default()
            .labels(&selector)
            .fields("status.phase=Running")
            .limit(PODS_PAGE)
    };
    let mut counted = Pods {
        running: 0,
        churned: 0,
        strangers: BTreeMap::new(),
        others: BTreeMap::new(),
    };
    cluster::for_each(
        running(format!("{FIXTURE_LABEL}=true")),
        async |params| api.list_metadata(params).await,
        |pod| {
            counted.running += 1;
            counted.churned += usize::from(is_true(&pod.metadata, CHURN_LABEL));
        },
    )
    .await
    .map_err(|e| format!("listing the fixture's pods: {e}"))?;
    cluster::for_each(
        running(format!("{FIXTURE_LABEL}!=true")),
        async |params| api.list_metadata(params).await,
        |pod| {
            let Some(namespace) = pod.metadata.namespace.clone() else {
                return;
            };
            let kind = if is_true(&pod.metadata, CHURN_LABEL) {
                &mut counted.strangers
            } else if OWN.contains(&namespace.as_str()) {
                return;
            } else {
                &mut counted.others
            };
            *kind.entry(namespace).or_default() += 1;
        },
    )
    .await
    .map_err(|e| format!("listing the pods that are not the fixture's: {e}"))?;
    Ok(counted)
}

async fn apply_stage(client: &Client, objects: &[Object]) -> Result<(), String> {
    let params = PatchParams::apply(MANAGER).force();
    stream::iter(objects)
        .map(|object| {
            let api: Api<DynamicObject> = match &object.namespace {
                Some(namespace) => {
                    Api::namespaced_with(client.clone(), namespace, &object.resource)
                }
                None => Api::all_with(client.clone(), &object.resource),
            };
            let params = &params;
            async move {
                api.patch(&object.name, params, &Patch::Apply(&object.body))
                    .await
                    .map(drop)
                    .map_err(|e| format!("applying {} {}: {e}", object.resource.kind, object.name))
            }
        })
        .buffer_unordered(REQUESTS)
        .try_collect::<()>()
        .await
}

/// Polls `observe` until the cluster is the shape, and fails when it has come no closer to it for
/// `STALL`: by pods running, or by Deployments whose replicas become available, whichever way.
/// It fails at once on what only a person can change.
async fn settle(
    shape: &Shape,
    mut observe: impl AsyncFnMut() -> Result<Observed, String>,
) -> Result<Observed, String> {
    let mut closest = u64::MAX;
    let mut since = Instant::now();
    loop {
        let seen = observe().await?;
        let found = mismatches(shape, &seen);
        if found.is_empty() {
            return Ok(seen);
        }
        let (by_hand, found): (Vec<Mismatch>, Vec<Mismatch>) =
            found.into_iter().partition(|mismatch| mismatch.by_hand);
        if !by_hand.is_empty() {
            return Err(format!(
                "the cluster cannot become the shape for {} pods until this is changed by hand:\n{}",
                shape.pods,
                listed(&by_hand)
            ));
        }
        eprintln!(
            "{} of {} pods run; differences from the shape: {}",
            seen.running,
            shape.pods,
            found.len()
        );
        let distance = found.iter().map(|mismatch| mismatch.off).sum();
        if distance < closest {
            (closest, since) = (distance, Instant::now());
        } else if since.elapsed() >= STALL {
            return Err(format!(
                "the cluster has come no closer to the shape for {} pods in {} s:\n{}",
                shape.pods,
                STALL.as_secs(),
                listed(&found)
            ));
        }
        tokio::time::sleep(POLL).await;
    }
}

/// What the API server says it stores, for the numbers that a size costs.
async fn print_storage(client: &Client) {
    let request = http::Request::get("/metrics")
        .body(Vec::new())
        .expect("a valid request");
    match client.request_text(request).await {
        Ok(text) => {
            let value = |series| {
                sample(&text, series).map_or("not reported".to_owned(), |v| format!("{v:.0}"))
            };
            eprintln!(
                "apiserver_storage_size_bytes {}, the pods' size estimate {} bytes",
                value("apiserver_storage_size_bytes{"),
                value(r#"apiserver_resource_size_estimate_bytes{group="",resource="pods"}"#),
            );
        }
        Err(error) => eprintln!("the API server's /metrics: {error}"),
    }
}

/// The value of the first sample of Prometheus `text` whose line starts with `series`.
fn sample(text: &str, series: &str) -> Option<f64> {
    text.lines()
        .find(|line| line.starts_with(series))?
        .rsplit(' ')
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn exact(shape: &Shape) -> Observed {
        Observed {
            nodes: Nodes {
                count: 60,
                room: 60_000,
            },
            namespaces: fixture_namespaces().collect(),
            readers: Readers {
                accounts: shape.readers.iter().map(|r| r.name.clone()).collect(),
                bindings: shape
                    .bindings()
                    .into_iter()
                    .map(|(namespace, readers)| {
                        let key = (namespace_name(namespace), BINDING.to_owned());
                        (key, readers.into_iter().map(account).collect())
                    })
                    .collect(),
                cluster_binding: Some(shape.readers.iter().map(|r| account(&r.name)).collect()),
            },
            deployments: shape
                .workloads
                .iter()
                .map(|w| {
                    let replicas = w.replicas as i32;
                    let seen = Seen {
                        replicas,
                        available: replicas,
                        fixture: true,
                    };
                    ((namespace_name(w.namespace), w.name.clone()), seen)
                })
                .collect(),
            running: shape.pods as usize,
            churned: HOT as usize,
            strangers: BTreeMap::new(),
            others: BTreeMap::new(),
        }
    }

    fn shapes() -> impl Iterator<Item = Shape> {
        shape::SIZES
            .into_iter()
            .map(|pods| Shape::new(pods).unwrap())
    }

    fn lines(found: &[Mismatch]) -> Vec<&str> {
        found
            .iter()
            .map(|mismatch| mismatch.line.as_str())
            .collect()
    }

    #[test]
    fn the_exact_shape_has_no_mismatch() {
        for shape in shapes() {
            assert!(
                mismatches(&shape, &exact(&shape)).is_empty(),
                "at {}",
                shape.pods
            );
        }
    }

    #[test]
    fn a_deployment_scaled_by_hand_is_named() {
        let shape = Shape::new(20_000).unwrap();
        let mut seen = exact(&shape);
        let cold = shape.workloads.iter().find(|w| !w.hot).unwrap();
        let key = (namespace_name(cold.namespace), cold.name.clone());
        seen.deployments.get_mut(&key).unwrap().replicas += 1;
        let found = mismatches(&shape, &seen);
        assert_eq!(found.len(), 1);
        assert!(
            found[0].line.starts_with(&format!("{}/{}:", key.0, key.1)),
            "{:?}",
            lines(&found)
        );
    }

    #[test]
    fn a_deployment_that_is_not_available_is_named() {
        let shape = Shape::new(5_000).unwrap();
        let mut seen = exact(&shape);
        seen.deployments
            .get_mut(&(namespace_name(3), "hot-3".to_owned()))
            .unwrap()
            .available = 600;
        assert_eq!(
            lines(&mismatches(&shape, &seen)),
            ["scale-003/hot-3: 600 of 625 replicas available"]
        );
    }

    #[test]
    fn a_missing_deployment_is_named() {
        let shape = Shape::new(5_000).unwrap();
        let mut seen = exact(&shape);
        seen.deployments
            .remove(&(namespace_name(3), "hot-3".to_owned()));
        assert_eq!(
            lines(&mismatches(&shape, &seen)),
            ["scale-003/hot-3: no such Deployment"]
        );
    }

    fn with_stray(seen: &mut Observed, fixture: bool) {
        seen.deployments.insert(
            (namespace_name(200), "left-over".to_owned()),
            Seen {
                replicas: 1,
                available: 1,
                fixture,
            },
        );
    }

    #[test]
    fn a_stray_deployment_of_the_fixture_is_named_and_apply_removes_it() {
        let shape = Shape::new(5_000).unwrap();
        let mut seen = exact(&shape);
        with_stray(&mut seen, true);
        assert_eq!(
            lines(&mismatches(&shape, &seen)),
            ["scale-200/left-over: a Deployment the shape does not have"]
        );
        assert_eq!(
            removable(&shape, &seen.deployments),
            [("scale-200", "left-over")]
        );
    }

    #[test]
    fn a_deployment_that_is_not_the_fixtures_is_named_and_never_removed() {
        let shape = Shape::new(5_000).unwrap();
        let mut seen = exact(&shape);
        with_stray(&mut seen, false);
        let found = mismatches(&shape, &seen);
        assert_eq!(found.len(), 1);
        assert!(found[0].by_hand);
        assert!(
            found[0]
                .line
                .starts_with("scale-200/left-over: a Deployment the shape does not have"),
            "{:?}",
            lines(&found)
        );
        assert!(removable(&shape, &seen.deployments).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn apply_stops_at_once_on_a_deployment_that_is_not_the_fixtures() {
        let shape = Shape::new(5_000).unwrap();
        let started = Instant::now();
        let error = settle(&shape, async || {
            let mut seen = exact(&shape);
            with_stray(&mut seen, false);
            Ok(seen)
        })
        .await
        .err()
        .unwrap();
        assert!(error.contains("scale-200/left-over"), "{error}");
        assert!(started.elapsed() < POLL);
    }

    #[test]
    fn the_cold_deployments_of_a_larger_size_are_removed_at_5000() {
        let (large, small) = (Shape::new(20_000).unwrap(), Shape::new(5_000).unwrap());
        let seen = exact(&large);
        let cold = large.workloads.iter().filter(|w| !w.hot).count();
        assert!(cold > 0);
        assert_eq!(removable(&small, &seen.deployments).len(), cold);
    }

    #[test]
    fn one_hot_pod_short_is_a_mismatch() {
        let shape = Shape::new(50_000).unwrap();
        let mut seen = exact(&shape);
        seen.churned = 4_999;
        assert_eq!(
            lines(&mismatches(&shape, &seen)),
            ["4999 running pods carry the churn label, the shape has 5000"]
        );
    }

    #[test]
    fn churned_pods_outside_the_fixture_are_named_with_their_namespace() {
        let shape = Shape::new(20_000).unwrap();
        let mut seen = exact(&shape);
        seen.strangers.insert("bench".to_owned(), 100);
        let found = mismatches(&shape, &seen);
        assert_eq!(found.len(), 1);
        assert!(found[0].by_hand);
        assert!(
            found[0].line.starts_with(
                "bench: 100 running pods carry the churn label and are not the fixture's"
            ),
            "{:?}",
            lines(&found)
        );
    }

    #[test]
    fn other_pods_outside_the_clusters_own_namespaces_are_named_with_their_namespace() {
        let shape = Shape::new(20_000).unwrap();
        let mut seen = exact(&shape);
        seen.others.insert("bench".to_owned(), 5_000);
        let found = mismatches(&shape, &seen);
        assert_eq!(found.len(), 1);
        assert!(found[0].by_hand);
        assert!(
            found[0]
                .line
                .starts_with("bench: 5000 running pods are not the fixture's"),
            "{:?}",
            lines(&found)
        );
    }

    #[tokio::test]
    async fn pods_that_are_not_the_fixtures_are_counted_by_what_they_disturb() {
        let service = tower::service_fn(|request: http::Request<kube::client::Body>| {
            let foreign = request
                .uri()
                .query()
                .is_some_and(|query| query.contains("fixture%21%3Dtrue"));
            let pod = |namespace: &str, name: &str, labels: serde_json::Value| json!({ "metadata": { "namespace": namespace, "name": name, "labels": labels } });
            let items = if foreign {
                json!([
                    pod("kube-system", "kindnet", json!({ "app": "kindnet" })),
                    pod("kube-system", "odd", json!({ CHURN_LABEL: "true" })),
                    pod("bench-sessions", "shell", json!({})),
                    pod("bench", "bench-1", json!({ "app": "bench" })),
                    pod("bench", "bench-2", json!({ "app": "bench" })),
                ])
            } else {
                json!([])
            };
            let list = json!({
                "apiVersion": "meta.k8s.io/v1",
                "kind": "PartialObjectMetadataList",
                "metadata": {},
                "items": items,
            });
            async move {
                Ok::<_, std::convert::Infallible>(http::Response::new(kube::client::Body::from(
                    list.to_string().into_bytes(),
                )))
            }
        });
        let found = pods(&Client::new(service, "default")).await.unwrap();
        assert_eq!(found.running, 0);
        assert_eq!(
            found.strangers,
            BTreeMap::from([("kube-system".to_owned(), 1)])
        );
        assert_eq!(found.others, BTreeMap::from([("bench".to_owned(), 2)]));
    }

    #[test]
    fn a_missing_namespace_is_named_and_not_counted() {
        let shape = Shape::new(5_000).unwrap();
        let mut seen = exact(&shape);
        seen.namespaces.remove("scale-042");
        assert_eq!(
            lines(&mismatches(&shape, &seen)),
            ["scale-042: no such namespace"]
        );
        assert_eq!(Summary::of(&shape, &seen).namespaces, 399);
        assert_eq!(Summary::of(&shape, &exact(&shape)).namespaces, 400);
    }

    #[test]
    fn a_missing_readers_namespace_or_service_account_is_named() {
        let shape = Shape::new(5_000).unwrap();
        let mut seen = exact(&shape);
        seen.namespaces.remove(READERS_NAMESPACE);
        seen.readers.accounts.remove("reader-100");
        assert_eq!(
            lines(&mismatches(&shape, &seen)),
            [
                "bench-readers: no such namespace",
                "bench-readers/reader-100: no such ServiceAccount"
            ]
        );
    }

    fn a_binding(shape: &Shape) -> (String, String) {
        let namespace = *shape.bindings().keys().nth(7).unwrap();
        (namespace_name(namespace), BINDING.to_owned())
    }

    #[test]
    fn a_missing_role_binding_is_named() {
        let shape = Shape::new(5_000).unwrap();
        let mut seen = exact(&shape);
        let key = a_binding(&shape);
        seen.readers.bindings.remove(&key);
        assert_eq!(
            lines(&mismatches(&shape, &seen)),
            [format!("{}/{}: no such RoleBinding", key.0, key.1)]
        );
    }

    #[test]
    fn a_role_binding_with_a_subject_too_few_too_many_or_wrong_is_named() {
        let shape = Shape::new(5_000).unwrap();
        let key = a_binding(&shape);
        let right = exact(&shape).readers.bindings[&key].clone();
        let mut too_few = right.clone();
        too_few.pop_first();
        let mut too_many = right.clone();
        too_many.insert(subject("User", None, "alice"));
        let mut wrong = too_few.clone();
        wrong.insert(subject("ServiceAccount", Some("default"), "reader-30"));
        for bound in [too_few, too_many, wrong] {
            let mut seen = exact(&shape);
            seen.readers.bindings.insert(key.clone(), bound);
            let found = mismatches(&shape, &seen);
            assert_eq!(found.len(), 1, "{:?}", lines(&found));
            assert!(
                found[0]
                    .line
                    .starts_with(&format!("{}/{}: a RoleBinding of", key.0, key.1)),
                "{:?}",
                lines(&found)
            );
        }
    }

    #[test]
    fn a_role_binding_the_shape_does_not_have_is_left_to_a_person() {
        let shape = Shape::new(5_000).unwrap();
        let mut seen = exact(&shape);
        seen.readers.bindings.insert(
            ("scale-399".to_owned(), "other".to_owned()),
            BTreeSet::new(),
        );
        let found = mismatches(&shape, &seen);
        assert_eq!(found.len(), 1);
        assert!(found[0].by_hand);
        assert!(
            found[0]
                .line
                .starts_with("scale-399/other: a RoleBinding the shape does not have")
        );
    }

    #[test]
    fn the_cluster_role_binding_must_name_all_three_readers() {
        let shape = Shape::new(5_000).unwrap();
        let mut seen = exact(&shape);
        seen.readers.cluster_binding = None;
        assert_eq!(
            lines(&mismatches(&shape, &seen)),
            ["bench-readers-namespaces: no such ClusterRoleBinding"]
        );
        seen.readers.cluster_binding.replace(BTreeSet::from([
            account("reader-30"),
            account("reader-100"),
        ]));
        let found = mismatches(&shape, &seen);
        assert_eq!(found.len(), 1);
        assert!(
            found[0]
                .line
                .starts_with("bench-readers-namespaces: a ClusterRoleBinding of")
        );
        seen.readers.cluster_binding.replace(BTreeSet::from([
            account("reader-30"),
            account("reader-100"),
            account("another"),
        ]));
        assert_eq!(mismatches(&shape, &seen).len(), 1);
    }

    #[test]
    fn running_pods_other_than_the_pod_count_are_a_mismatch() {
        let shape = Shape::new(20_000).unwrap();
        let mut seen = exact(&shape);
        seen.running = 20_001;
        assert_eq!(
            lines(&mismatches(&shape, &seen)),
            ["20001 fixture pods run, the shape has 20000"]
        );
    }

    #[test]
    fn nodes_with_room_for_fewer_pods_than_the_size_are_a_mismatch() {
        let shape = Shape::new(50_000).unwrap();
        let mut seen = exact(&shape);
        seen.nodes = Nodes {
            count: 24,
            room: 24_000,
        };
        let found = mismatches(&shape, &seen);
        assert_eq!(found.len(), 1);
        assert!(
            found[0]
                .line
                .starts_with("the 24 kwok nodes have room for 24000 pods"),
            "{:?}",
            lines(&found)
        );
    }

    fn running_with(shape: &Shape, running: usize, unavailable: i32) -> Observed {
        let mut seen = exact(shape);
        seen.running = running;
        seen.deployments
            .get_mut(&(namespace_name(3), "hot-3".to_owned()))
            .unwrap()
            .available -= unavailable;
        seen
    }

    #[tokio::test(start_paused = true)]
    async fn a_cluster_that_stops_coming_closer_fails_after_120_seconds() {
        let shape = Shape::new(5_000).unwrap();
        let started = Instant::now();
        let mut running = 0;
        let result = settle(&shape, async || {
            running = (running + 100).min(300);
            Ok(running_with(&shape, running, 0))
        })
        .await;
        assert!(
            result
                .err()
                .unwrap()
                .contains("300 fixture pods run, the shape has 5000")
        );
        assert!(started.elapsed() >= STALL && started.elapsed() < STALL + 3 * POLL);
    }

    #[tokio::test(start_paused = true)]
    async fn pods_at_the_count_with_deployments_unavailable_are_not_the_end() {
        let shape = Shape::new(5_000).unwrap();
        let mut unavailable = [3, 2, 1, 0].into_iter();
        settle(&shape, async || {
            Ok(running_with(&shape, 5_000, unavailable.next().unwrap()))
        })
        .await
        .unwrap();
        assert_eq!(unavailable.next(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn deployments_that_become_available_count_as_coming_closer_however_long_it_takes() {
        let shape = Shape::new(5_000).unwrap();
        let started = Instant::now();
        let mut unavailable = 100;
        settle(&shape, async || {
            unavailable -= 1;
            Ok(running_with(&shape, 5_000, unavailable))
        })
        .await
        .unwrap();
        assert!(started.elapsed() > 4 * STALL);
    }

    #[tokio::test(start_paused = true)]
    async fn deployments_that_stay_unavailable_fail_after_120_seconds_and_are_named() {
        let shape = Shape::new(5_000).unwrap();
        let started = Instant::now();
        let error = settle(&shape, async || Ok(running_with(&shape, 5_000, 25)))
            .await
            .err()
            .unwrap();
        assert!(
            error.contains("scale-003/hot-3: 600 of 625 replicas available"),
            "{error}"
        );
        assert!(started.elapsed() >= STALL && started.elapsed() < STALL + 3 * POLL);
    }

    #[tokio::test(start_paused = true)]
    async fn a_count_that_falls_toward_the_shape_counts_as_coming_closer() {
        let shape = Shape::new(5_000).unwrap();
        let mut running = 5_000 + 200;
        settle(&shape, async || {
            running -= 1;
            Ok(running_with(&shape, running, 0))
        })
        .await
        .unwrap();
    }

    #[test]
    fn a_node_allows_the_pods_the_server_prints_in_its_shorthand() {
        let node = |pods: &str| -> Node {
            serde_json::from_value(serde_json::json!({
                "metadata": { "name": "kwok-node-0" },
                "status": { "allocatable": { "cpu": "64", "pods": pods } },
            }))
            .unwrap()
        };
        assert_eq!(pods_allowed(&node("1k")), Some(1_000));
        assert_eq!(pods_allowed(&node("1000")), Some(1_000));
    }

    #[test]
    fn a_sample_is_read_by_its_series() {
        let text = "# TYPE apiserver_storage_size_bytes gauge
apiserver_storage_size_bytes{storage_cluster_id=\"etcd-0\"} 2.56e+08
apiserver_resource_size_estimate_bytes{group=\"\",resource=\"pods\"} 4318
apiserver_resource_size_estimate_bytes{group=\"apps\",resource=\"deployments\"} 9000
";
        assert_eq!(
            sample(text, "apiserver_storage_size_bytes{"),
            Some(256_000_000.0)
        );
        assert_eq!(
            sample(
                text,
                r#"apiserver_resource_size_estimate_bytes{group="",resource="pods"}"#
            ),
            Some(4318.0)
        );
        assert_eq!(sample(text, "apiserver_missing{"), None);
    }
}
