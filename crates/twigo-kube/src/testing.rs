//! The cluster that live tests, examples and the bench's tools run against:
//! the current context of the kubeconfig they are given, which must be a
//! kind or kwok one, never the person's.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use kube::Config;
use kube::config::{KubeConfigOptions, Kubeconfig};
use twigo_policy::{Attributes, Policy, Steward};

use crate::client::{Clients, Gate, Options};
use crate::kubeconfig::is_test_context;

pub struct Cluster {
    pub path: PathBuf,
    pub kubeconfig: Kubeconfig,
    pub context: String,
    pub config: Config,
}

impl Cluster {
    /// The cluster of the kubeconfig at `path`, by its current context,
    /// unless that context is neither kind's nor kwok's.
    pub async fn at(path: &Path) -> Result<Self, String> {
        let kubeconfig = Kubeconfig::read_from(path)
            .map_err(|_| format!("{} is no kubeconfig that reads", path.display()))?;
        let context = kubeconfig.current_context.clone().unwrap_or_default();
        if !is_test_context(&context) {
            return Err(format!(
                "refusing context {context:?}: only kind and kwok clusters"
            ));
        }
        let config =
            Config::from_custom_kubeconfig(kubeconfig.clone(), &KubeConfigOptions::default())
                .await
                .map_err(|_| format!("the context {context:?} makes no config"))?;
        Ok(Self {
            path: path.to_owned(),
            kubeconfig,
            context,
            config,
        })
    }

    /// Its clients, through a gate that lets everything through.
    pub fn clients(&self) -> Clients {
        clients(&self.config)
    }

    /// The node kind runs its control plane on.
    pub fn control_plane(&self) -> String {
        let name = self
            .context
            .strip_prefix("kind-")
            .unwrap_or_else(|| panic!("{:?} is no kind context", self.context));
        format!("{name}-control-plane")
    }

    /// Whether kind runs it, with a kubelet and a container runtime, rather
    /// than kwok.
    pub fn is_kind(&self) -> bool {
        self.context.starts_with("kind-")
    }
}

/// The clients of `config`, a test cluster's, through a gate that lets
/// everything through.
pub fn clients(config: &Config) -> Clients {
    Clients::new(config, Gate::unrestricted(), Options::default())
        .unwrap_or_else(|_| panic!("{} makes no clients", config.cluster_url))
}

/// `clients` for a plan of `policy` that lists `writes`, each a method and a URI, as the bus makes
/// the clients of a run.
pub fn planned(
    clients: &Clients,
    policy: &Arc<Policy>,
    writes: &[(&str, impl AsRef<str>)],
) -> Clients {
    let writes: Vec<Attributes> = writes
        .iter()
        .map(|(method, uri)| {
            let request = http::Request::builder().method(*method).uri(uri.as_ref());
            Attributes::of(&request.body(()).unwrap())
        })
        .collect();
    clients.planned(&Steward::of(policy), &writes).unwrap()
}

/// The cluster `TWIGO_TEST_KUBECONFIG` names.
pub async fn cluster() -> Cluster {
    let path = std::env::var_os("TWIGO_TEST_KUBECONFIG")
        .expect("TWIGO_TEST_KUBECONFIG must name the kubeconfig of a kind or kwok cluster");
    Cluster::at(Path::new(&path))
        .await
        .unwrap_or_else(|refused| panic!("{refused}"))
}

/// A name for what a test makes on the cluster: the clock's nanoseconds repeat within a loop, so a
/// counter follows them.
pub fn unique() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    format!("{nanos}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// [`cluster`], refusing kwok's: for what needs a kubelet.
pub async fn kind() -> Cluster {
    let cluster = cluster().await;
    assert!(
        cluster.is_kind(),
        "refusing context {:?}: only kind clusters",
        cluster.context
    );
    cluster
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_made_at_the_same_instant_differ() {
        let names: std::collections::HashSet<String> = (0..20_000).map(|_| unique()).collect();
        assert_eq!(names.len(), 20_000);
    }

    #[tokio::test]
    async fn only_a_kind_or_kwok_current_context_is_a_cluster() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("kubeconfig");
        for (context, taken) in [
            ("kind-twigo-bench", true),
            ("kwok-bench", true),
            ("prod-eu", false),
            ("my-kind-cluster", false),
            ("kind", false),
            ("Kind-a", false),
            ("", false),
        ] {
            std::fs::write(
                &file,
                format!(
                    "clusters: [{{ name: c, cluster: {{ server: 'https://127.0.0.1:6443' }} }}]
users: [{{ name: u, user: {{}} }}]
contexts: [{{ name: '{context}', context: {{ cluster: c, user: u }} }}]
current-context: '{context}'
"
                ),
            )
            .unwrap();
            let cluster = Cluster::at(&file).await;
            assert_eq!(cluster.is_ok(), taken, "{context:?}");
            if let Ok(cluster) = cluster {
                assert_eq!(cluster.context, context);
                assert_eq!(cluster.is_kind(), context.starts_with("kind-"));
            }
        }
    }
}
