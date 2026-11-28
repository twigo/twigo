//! A forward's streams against a kind cluster: how a pod's port that
//! nothing listens on answers, and that one that does stays silent. The pod
//! runs CoreDNS from the image kind's node holds, whose `health` plugin
//! answers HTTP on a port, so nothing is pulled. They need a kubelet, so
//! they refuse anything but `kind-*`.
//!
//! TWIGO_TEST_KUBECONFIG=… cargo test -p twigo-sessions --lib forward::live -- --ignored --nocapture

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::{ConfigMap, Namespace, Node, Pod, Service, ServiceAccount};
use kube::api::{DeleteParams, ListParams, PostParams};
use kube::config::{KubeConfigOptions, Kubeconfig};
use kube::{Api, Config};
use serde_json::json;
use twigo_cache::hub::{Connect, Hub};
use twigo_ipc::Gvr;
use twigo_kube::client::{Clients, Gate, Options};

use super::connect::{Connect as _, Kube};
use super::watching::Watching;
use super::{Config as Forwarded, PROBE_WINDOW, Target};
use crate::pods::{Reach, Subscriptions, Target as Workload, v1};

const WITHIN: Duration = Duration::from_secs(120);
const COREDNS: &str = "registry.k8s.io/coredns/coredns:";
const COREFILE: &str = ".:5353 {\n    health :8080\n    whoami\n}\n";

struct Live {
    clients: Arc<Clients>,
    context: String,
    node: String,
    image: String,
    namespace: String,
}

async fn live() -> Live {
    let path = std::env::var_os("TWIGO_TEST_KUBECONFIG")
        .expect("TWIGO_TEST_KUBECONFIG must name the kubeconfig of a kind cluster");
    let kubeconfig = Kubeconfig::read_from(path).unwrap();
    let context = kubeconfig.current_context.clone().unwrap_or_default();
    let cluster = context.strip_prefix("kind-").unwrap_or_else(|| {
        panic!("refusing context {context:?}: these tests need a kubelet, so they run only against kind clusters")
    });
    let node = format!("{cluster}-control-plane");
    let config = Config::from_custom_kubeconfig(kubeconfig, &KubeConfigOptions::default())
        .await
        .unwrap();
    let clients =
        Arc::new(Clients::new(&config, Gate::unrestricted(), Options::default()).unwrap());
    let image = Api::<Node>::all(clients.api.clone())
        .get(&node)
        .await
        .unwrap()
        .status
        .and_then(|status| status.images)
        .into_iter()
        .flatten()
        .flat_map(|image| image.names.unwrap_or_default())
        .find(|name| name.starts_with(COREDNS))
        .unwrap_or_else(|| panic!("{node} holds no {COREDNS}*"));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    static MADE: AtomicU32 = AtomicU32::new(0);
    let namespace = format!(
        "forward-live-{nanos}-{}",
        MADE.fetch_add(1, Ordering::Relaxed)
    );
    Api::<Namespace>::all(clients.api.clone())
        .create(
            &PostParams::default(),
            &serde_json::from_value(json!({ "metadata": { "name": namespace } })).unwrap(),
        )
        .await
        .unwrap();
    let accounts = Api::<ServiceAccount>::namespaced(clients.api.clone(), &namespace);
    tokio::time::timeout(WITHIN, async {
        while !matches!(accounts.get_opt("default").await, Ok(Some(_))) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("the default ServiceAccount");
    let live = Live {
        clients,
        context,
        node,
        image,
        namespace,
    };
    live.serve().await;
    live
}

impl Live {
    async fn serve(&self) {
        let (namespace, node, image) = (&self.namespace, &self.node, &self.image);
        Api::<ConfigMap>::namespaced(self.clients.api.clone(), namespace)
            .create(
                &PostParams::default(),
                &serde_json::from_value(json!({
                    "metadata": { "name": "corefile" },
                    "data": { "Corefile": COREFILE },
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        let pods = Api::<Pod>::namespaced(self.clients.api.clone(), namespace);
        pods.create(
            &PostParams::default(),
            &serde_json::from_value(json!({
                "metadata": { "name": "serve" },
                "spec": {
                    "nodeName": node,
                    "terminationGracePeriodSeconds": 0,
                    "containers": [{
                        "name": "dns",
                        "image": image,
                        "imagePullPolicy": "Never",
                        "args": ["-conf", "/etc/coredns/Corefile"],
                        "ports": [{ "name": "health", "containerPort": 8080 }],
                        "volumeMounts": [{ "name": "corefile", "mountPath": "/etc/coredns" }],
                    }],
                    "volumes": [{ "name": "corefile", "configMap": { "name": "corefile" } }],
                },
            }))
            .unwrap(),
        )
        .await
        .unwrap();
        tokio::time::timeout(WITHIN, async {
            loop {
                let ready = pods
                    .get("serve")
                    .await
                    .unwrap()
                    .status
                    .is_some_and(|status| {
                        status.conditions.into_iter().flatten().any(|condition| {
                            condition.type_ == "Ready" && condition.status == "True"
                        })
                    });
                if ready {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .expect("the pod is ready");
    }

    fn hub(&self) -> Hub {
        let clients = Arc::clone(&self.clients);
        let connect: Connect = Arc::new(move |_context| {
            let clients = Arc::clone(&clients);
            Box::pin(async move { Ok(clients) })
        });
        Hub::new(connect)
    }

    async fn workload(&self, name: &str) {
        let namespace = &self.namespace;
        let labels = json!({ "app": name });
        Api::<Deployment>::namespaced(self.clients.api.clone(), namespace)
            .create(
                &PostParams::default(),
                &serde_json::from_value(json!({
                    "metadata": { "name": name },
                    "spec": {
                        "replicas": 2,
                        "selector": { "matchLabels": labels },
                        "template": {
                            "metadata": { "labels": labels },
                            "spec": {
                                "nodeName": self.node,
                                "terminationGracePeriodSeconds": 0,
                                "containers": [{
                                    "name": "dns",
                                    "image": self.image,
                                    "imagePullPolicy": "Never",
                                    "args": ["-conf", "/etc/coredns/Corefile"],
                                    "ports": [{ "name": "health", "containerPort": 8080 }],
                                    "volumeMounts": [{ "name": "corefile", "mountPath": "/etc/coredns" }],
                                }],
                                "volumes": [{ "name": "corefile", "configMap": { "name": "corefile" } }],
                            },
                        },
                    },
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        Api::<Service>::namespaced(self.clients.api.clone(), namespace)
            .create(
                &PostParams::default(),
                &serde_json::from_value(json!({
                    "metadata": { "name": name },
                    "spec": {
                        "selector": labels,
                        "ports": [{ "name": "http", "port": 80, "targetPort": "health" }],
                    },
                }))
                .unwrap(),
            )
            .await
            .unwrap();
    }

    async fn delete(&self) {
        Api::<Namespace>::all(self.clients.api.clone())
            .delete(&self.namespace, &DeleteParams::default())
            .await
            .unwrap();
    }
}

fn load_average() -> f64 {
    let mut load = [0.0; 3];
    // SAFETY: `getloadavg` writes at most the three doubles it is given.
    let read = unsafe { libc::getloadavg(load.as_mut_ptr(), 3) };
    assert!(read > 0, "the load average");
    load[0]
}

/// The window starts when the upgrade returns, so the refusal is timed from
/// there: a refusal after the window makes a forward `Ready` on a port that
/// nothing listens on.
#[tokio::test]
#[ignore = "needs a kind cluster: TWIGO_TEST_KUBECONFIG"]
async fn a_port_nobody_listens_on_answers_within_the_probe_window_and_one_that_does_stays_silent() {
    let live = live().await;
    let mut arrivals = Vec::new();
    for _ in 0..20 {
        let started = Instant::now();
        let mut connected = Kube
            .connect(&live.clients.sessions, &live.namespace, "serve", 9)
            .await
            .unwrap();
        let upgraded = Instant::now();
        let text = tokio::time::timeout(Duration::from_secs(10), &mut connected.error)
            .await
            .expect("a port nobody listens on is answered")
            .expect("with text");
        let refusal = upgraded.elapsed();
        eprintln!(
            "connect {:?}, refusal {refusal:?} after it",
            upgraded - started
        );
        arrivals.push((refusal, text));
    }
    let slowest = arrivals.iter().map(|(time, _)| *time).max().unwrap();
    let fastest = arrivals.iter().map(|(time, _)| *time).min().unwrap();
    eprintln!(
        "a refused port arrived {fastest:?} to {slowest:?} after the upgrade over {} tries, load average {:.2}: {}",
        arrivals.len(),
        load_average(),
        arrivals[0].1
    );

    let mut listening = Kube
        .connect(&live.clients.sessions, &live.namespace, "serve", 8080)
        .await
        .unwrap();
    let silent = tokio::time::timeout(Duration::from_secs(2), &mut listening.error)
        .await
        .is_err();
    live.delete().await;
    assert!(
        slowest < PROBE_WINDOW / 2,
        "half the probe window {PROBE_WINDOW:?} covers the slowest refusal after the upgrade, {slowest:?}"
    );
    assert!(silent, "a port that listens sends nothing");
}

fn labelled(object: &twigo_cache::object::Object, key: &str, value: &str) -> bool {
    object
        .meta
        .labels
        .iter()
        .any(|(label, held)| &**label == key && &**held == value)
}

#[tokio::test]
#[ignore = "needs a kind cluster: TWIGO_TEST_KUBECONFIG"]
async fn a_deployments_pods_and_a_services_slices_are_watched_without_those_of_another_workload() {
    let live = live().await;
    live.workload("api").await;
    live.workload("other").await;
    let pods = Api::<Pod>::namespaced(live.clients.api.clone(), &live.namespace);
    tokio::time::timeout(WITHIN, async {
        loop {
            let ready = pods
                .list(&ListParams::default())
                .await
                .unwrap()
                .items
                .iter()
                .filter(|pod| {
                    pod.status.as_ref().is_some_and(|status| {
                        status.conditions.iter().flatten().any(|condition| {
                            condition.type_ == "Ready" && condition.status == "True"
                        })
                    })
                })
                .count();
            if ready == 5 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("the namespace's five pods are ready");

    let hub = live.hub();
    let mut subscriptions = Subscriptions::new(
        &hub,
        &live.context,
        Workload::new(
            Reach::Through("apps", "replicasets"),
            v1("apps", "deployments"),
            live.namespace.clone(),
            "api".to_owned(),
        ),
    )
    .await
    .unwrap();
    let followed = tokio::time::timeout(WITHIN, async {
        loop {
            if let Some(followed) = subscriptions.pods() {
                return followed;
            }
            subscriptions.changed().await;
        }
    })
    .await
    .expect("the Deployment's pods are listed");
    let held = subscriptions.held();
    assert_eq!(followed.len(), 2);
    assert_eq!(
        held.len(),
        2,
        "the pods of the namespace the selector picks"
    );
    assert!(held.iter().all(|pod| labelled(pod, "app", "api")));

    let config = Forwarded {
        context: live.context.clone(),
        target: Target::new(
            &Gvr {
                group: String::new(),
                version: "v1".to_owned(),
                resource: "services".to_owned(),
            },
            live.namespace.clone(),
            "api".to_owned(),
        )
        .unwrap(),
        port: 80,
        port_name: Some("http".to_owned()),
    };
    let mut watching = Watching::new(&hub, &config).await.unwrap();
    tokio::time::timeout(WITHIN, async {
        loop {
            if let super::pick::Known::Listed { candidates, .. } = watching.look(&config)
                && candidates.len() == 2
            {
                return;
            }
            watching.changed().await;
        }
    })
    .await
    .expect("the Service's pods are listed");
    let Watching::Service { slices, .. } = &watching else {
        unreachable!("a Service is watched through its slices");
    };
    let held = slices.items();
    assert!(!held.is_empty());
    assert!(
        held.iter()
            .all(|slice| labelled(slice, "kubernetes.io/service-name", "api"))
    );
    live.delete().await;
}
