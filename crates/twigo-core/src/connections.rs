//! The clients of each context (ARCHITECTURE 3.2, 6.3): built when first
//! asked for, rebuilt for every actor at once when the context's fingerprint
//! or the login shell's proxy variables change, or its `PATH` finds another
//! program for the context's exec plugin, which retires the connections of
//! the clients they replace.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use kube::Config;
use kube::config::{KubeConfigOptions, KubeconfigError};
use twigo_env::ShellEnv;
use twigo_kube::client::{self, Clients, Cluster, Gate, Options, ProxyEnv, ProxyError, proxy_for};
use twigo_kube::credentials::{Plugin, Provider};
use twigo_kube::kubeconfig::{self, Fingerprint};
use twigo_policy::ClusterDigest;

#[derive(Default)]
pub struct Connections {
    /// Taken before the others, so a build stores its clients only while
    /// what they were built from is still current.
    latest: Mutex<Latest>,
    contexts: Mutex<HashMap<String, Arc<Slot>>>,
    #[cfg(feature = "test-util")]
    serving: std::sync::OnceLock<Serving>,
}

/// How a test's core builds its clients in place of [`Clients::new`].
#[cfg(feature = "test-util")]
pub type Serving =
    Arc<dyn Fn(&Config, Gate, Options) -> Result<Clients, client::Error> + Send + Sync>;

/// The last proxy variables, login shell and fingerprints followed.
#[derive(Default)]
struct Latest {
    env: Option<ProxyEnv>,
    shell: Option<Arc<ShellEnv>>,
    fingerprints: Option<HashMap<String, Fingerprint>>,
}

impl Latest {
    fn current(
        &self,
        context: &kubeconfig::Context,
        env: &ProxyEnv,
        plugin: Option<&Plugin>,
    ) -> bool {
        self.env.as_ref().is_none_or(|latest| latest == env)
            && self
                .fingerprints
                .as_ref()
                .is_none_or(|latest| latest.get(&context.name) == Some(&context.fingerprint))
            && !plugin
                .zip(self.shell.as_deref())
                .is_some_and(|(plugin, shell)| moved(plugin, shell))
    }
}

/// Whether `shell`'s `PATH` finds another program for the plugin's command
/// than the one it runs, or none.
fn moved(plugin: &Plugin, shell: &ShellEnv) -> bool {
    plugin.exec().resolve(shell).ok().as_ref() != Some(plugin)
}

/// A context's clients, which retiring reaches while new ones are built.
#[derive(Default)]
struct Slot {
    building: tokio::sync::Mutex<()>,
    built: Mutex<Option<Built>>,
}

impl Slot {
    fn current(&self, context: &kubeconfig::Context, env: &ProxyEnv) -> Option<Arc<Clients>> {
        let built = self.built.lock().expect("slot lock");
        let built = built.as_ref()?;
        (built.fingerprint == context.fingerprint && built.env == *env)
            .then(|| Arc::clone(&built.clients))
    }
}

struct Built {
    fingerprint: Fingerprint,
    env: ProxyEnv,
    /// The exec plugin its credential comes from.
    plugin: Option<Plugin>,
    clients: Arc<Clients>,
    version: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Kubeconfig(#[from] KubeconfigError),
    #[error(transparent)]
    Proxy(#[from] ProxyError),
    #[error(transparent)]
    Clients(#[from] client::Error),
}

impl Connections {
    /// The context's clients, and whether this call built them as its
    /// current ones. `provider` is where the context's credential comes
    /// from, which its fingerprint covers, and `gate` is the UI's on the
    /// context.
    pub async fn clients(
        &self,
        context: &kubeconfig::Context,
        env: &ProxyEnv,
        provider: Option<Provider>,
        gate: Gate,
    ) -> Result<(Arc<Clients>, bool), Error> {
        let slot = {
            let mut contexts = self.contexts.lock().expect("connections lock");
            Arc::clone(contexts.entry(context.name.clone()).or_default())
        };
        if let Some(clients) = slot.current(context, env) {
            return Ok((clients, false));
        }
        let _building = slot.building.lock().await;
        if let Some(clients) = slot.current(context, env) {
            return Ok((clients, false));
        }
        let config = config(context).await?;
        let proxy = proxy_for(&config.cluster_url, context.entries.proxy_url(), env)?;
        let plugin = match &provider {
            Some(Provider::Exec(source)) => Some(source.plugin().clone()),
            Some(Provider::Oidc(_)) | None => None,
        };
        let options = Options {
            proxy,
            provider,
            ..Options::default()
        };
        #[cfg(feature = "test-util")]
        if let Some(serving) = self.serving.get() {
            let clients = Arc::new(serving(&config, gate, options)?);
            return Ok(self.keep_built(context, env, plugin, &slot, clients));
        }
        let clients = Arc::new(Clients::new(&config, gate, options)?);
        Ok(self.keep_built(context, env, plugin, &slot, clients))
    }

    /// The context's clients, where they were built from what it and `env`
    /// are now; none until then, as this builds none.
    pub fn current(&self, context: &kubeconfig::Context, env: &ProxyEnv) -> Option<Arc<Clients>> {
        let contexts = self.contexts.lock().expect("connections lock");
        contexts.get(&context.name)?.current(context, env)
    }

    /// The cluster each of `contexts` reaches, by name: the digest of its
    /// clients where they were built from what it and `env` are now, else
    /// [`reached`]'s, read for all of them at once.
    pub(crate) async fn reached<'a>(
        &self,
        contexts: impl IntoIterator<Item = &'a kubeconfig::Context>,
        env: Option<&ProxyEnv>,
    ) -> HashMap<String, Option<ClusterDigest>> {
        let read = contexts.into_iter().map(|context| {
            let built = env.and_then(|env| self.current(context, env));
            let (name, context) = (context.name.clone(), context.clone());
            async move {
                let cluster = match built {
                    Some(clients) => Some(clients.cluster().digest()),
                    // kube 5.2.0 reads the certificate files of the entries
                    // with std::fs and awaits nothing, so each context's are
                    // read on a thread of the blocking pool.
                    None => {
                        let read = move || futures::executor::block_on(reached(&context));
                        twigo_panic::blocking(read).await
                    }
                };
                (name, cluster)
            }
        });
        futures::future::join_all(read).await.into_iter().collect()
    }

    /// Builds every context's clients by `serving`, once.
    #[cfg(feature = "test-util")]
    pub fn serve(&self, serving: Serving) {
        assert!(self.serving.set(serving).is_ok(), "served once");
    }

    /// Keeps `clients` as the context's, unless what they were built from
    /// changed meanwhile, and says whether it did.
    fn keep_built(
        &self,
        context: &kubeconfig::Context,
        env: &ProxyEnv,
        plugin: Option<Plugin>,
        slot: &Arc<Slot>,
        clients: Arc<Clients>,
    ) -> (Arc<Clients>, bool) {
        let latest = self.latest.lock().expect("latest lock");
        let kept = {
            let contexts = self.contexts.lock().expect("connections lock");
            contexts
                .get(&context.name)
                .is_some_and(|kept| Arc::ptr_eq(kept, slot))
        };
        if !(kept && latest.current(context, env, plugin.as_ref())) {
            // Built from a context, proxy variables or a plugin's program
            // that changed meanwhile, or for a slot `keep` dropped: whoever
            // holds them moves to clients built from what holds now.
            drop(latest);
            clients.connections().abandon();
            return (clients, false);
        }
        let replaced = slot.built.lock().expect("slot lock").replace(Built {
            fingerprint: context.fingerprint,
            env: env.clone(),
            plugin,
            clients: Arc::clone(&clients),
            version: None,
        });
        drop(latest);
        if let Some(replaced) = replaced {
            // Its watches re-open over the new clients, which may reach
            // another server.
            replaced.clients.connections().abandon();
        }
        (clients, true)
    }

    /// Keeps the version a cluster said through `clients`, unless they are no
    /// longer the context's current ones, which may reach another cluster.
    pub fn note_version(&self, context: &str, clients: &Arc<Clients>, version: &str) {
        let slot = self
            .contexts
            .lock()
            .expect("connections lock")
            .get(context)
            .cloned();
        let mut built = slot
            .as_ref()
            .map(|slot| slot.built.lock().expect("slot lock"));
        if let Some(built) = built
            .as_mut()
            .and_then(|built| built.as_mut())
            .filter(|built| built.clients.build() == clients.build())
        {
            built.version = Some(version.to_owned());
        }
    }

    /// The versions the clusters of the current clients said, each once.
    pub fn versions(&self) -> BTreeSet<String> {
        let contexts = self.contexts.lock().expect("connections lock");
        contexts
            .values()
            .filter_map(|slot| {
                slot.built
                    .lock()
                    .expect("slot lock")
                    .as_ref()?
                    .version
                    .clone()
            })
            .collect()
    }

    /// Follows what the sources list now, by context and fingerprint:
    /// the clients of a context no source lists any more, or whose
    /// fingerprint changed, are dropped and their connections retired, so
    /// the watches over them re-open, over rebuilt clients if their
    /// context is still listed.
    /// A name the sources list twice counts by its first, as the catalog's
    /// `find` takes it.
    pub fn keep<'a>(&self, contexts: impl IntoIterator<Item = &'a kubeconfig::Context>) {
        let mut listed = HashMap::new();
        for context in contexts {
            listed
                .entry(context.name.clone())
                .or_insert(context.fingerprint);
        }
        let mut latest = self.latest.lock().expect("latest lock");
        latest.fingerprints = Some(listed.clone());
        let mut contexts = self.contexts.lock().expect("connections lock");
        let mut gone = Vec::new();
        contexts.retain(|name, slot| {
            let mut built = slot.built.lock().expect("slot lock");
            let current = listed.get(name);
            if built
                .as_ref()
                .is_some_and(|built| current != Some(&built.fingerprint))
            {
                gone.extend(built.take().map(|built| built.clients));
            }
            current.is_some()
        });
        drop(contexts);
        drop(latest);
        for clients in gone {
            clients.connections().abandon();
        }
    }

    /// Drops the clients built with other proxy variables than `env`, the
    /// login shell's now, or whose exec plugin runs another program than
    /// `shell`'s `PATH` finds for it now, and retires their connections.
    pub fn follow_env(&self, env: &ProxyEnv, shell: Arc<ShellEnv>) {
        let mut latest = self.latest.lock().expect("latest lock");
        latest.env = Some(env.clone());
        let contexts = self.contexts.lock().expect("connections lock");
        let mut gone = Vec::new();
        for slot in contexts.values() {
            let mut built = slot.built.lock().expect("slot lock");
            if built.as_ref().is_some_and(|built| {
                built.env != *env
                    || built
                        .plugin
                        .as_ref()
                        .is_some_and(|plugin| moved(plugin, &shell))
            }) {
                gone.extend(built.take().map(|built| built.clients));
            }
        }
        latest.shell = Some(shell);
        drop(contexts);
        drop(latest);
        for clients in gone {
            clients.connections().abandon();
        }
    }

    /// Retires the connections of every context, as on wake from sleep, and
    /// tells their sessions that the network changed.
    pub fn wake(&self) {
        let built = self.built();
        for (name, clients) in &built {
            clients.connections().wake();
            tracing::debug!(context = %name, "retired the connections after a wake from sleep");
        }
        tracing::info!(
            contexts = built.len(),
            "woke from sleep, so the connections were retired"
        );
    }

    /// Retires the connections of each context whose route moved, as after
    /// a network change, and tells the sessions of those only.
    pub fn retire_moved(&self) {
        for (name, clients) in self.built() {
            if clients.connections().retire_moved() {
                tracing::info!(context = %name, "the route moved, so the connections were retired");
            }
        }
    }

    fn built(&self) -> Vec<(String, Arc<Clients>)> {
        let contexts = self.contexts.lock().expect("connections lock");
        contexts
            .iter()
            .filter_map(|(name, slot)| {
                let built = slot.built.lock().expect("slot lock");
                Some((name.clone(), Arc::clone(&built.as_ref()?.clients)))
            })
            .collect()
    }
}

/// What the context's clients are built from, read from its kubeconfig
/// entries without connecting or running a plugin.
async fn config(context: &kubeconfig::Context) -> Result<Config, KubeconfigError> {
    let options = KubeConfigOptions {
        context: Some(context.name.clone()),
        ..KubeConfigOptions::default()
    };
    Config::from_custom_kubeconfig(context.entries.kubeconfig(), &options).await
}

/// The cluster the context's clients reach, as [`config`] reads it; none
/// where its entries cannot be read.
async fn reached(context: &kubeconfig::Context) -> Option<ClusterDigest> {
    let config = config(context).await.ok()?;
    Some(Cluster::of(&config).digest())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use twigo_kube::kubeconfig::Sources;

    use super::*;

    const KUBECONFIG: &str = "
clusters:
- name: a
  cluster: { server: 'https://a.example:6443', certificate-authority: ca.pem }
- name: b
  cluster: { server: 'https://b.example:6443' }
contexts:
- name: kind-a
  context: { cluster: a }
- name: kind-b
  context: { cluster: b }
";

    fn load(dir: &Path) -> kubeconfig::Catalog {
        Sources::explicit(dir.join("config")).load()
    }

    fn find<'a>(catalog: &'a kubeconfig::Catalog, name: &str) -> &'a kubeconfig::Context {
        catalog.contexts.iter().find(|c| c.name == name).unwrap()
    }

    fn ca(dir: &Path, cert: &rcgen::CertifiedKey<rcgen::KeyPair>) {
        std::fs::write(dir.join("ca.pem"), cert.cert.pem()).unwrap();
    }

    fn no_shell() -> Arc<ShellEnv> {
        Arc::new(ShellEnv::from_iter(std::iter::empty::<(
            std::ffi::OsString,
            std::ffi::OsString,
        )>()))
    }

    #[tokio::test]
    async fn clients_are_rebuilt_only_when_their_context_or_the_proxy_variables_change() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config"), KUBECONFIG).unwrap();
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let connections = Connections::default();
        let env = ProxyEnv::default();

        let catalog = load(dir.path());
        let a = connections
            .clients(find(&catalog, "kind-a"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        let b = connections
            .clients(find(&catalog, "kind-b"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        let again = connections
            .clients(find(&catalog, "kind-a"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        assert!(Arc::ptr_eq(&a, &again));

        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let catalog = load(dir.path());
        let retired = a.connections().retired();
        let rebuilt = connections
            .clients(find(&catalog, "kind-a"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        assert!(!Arc::ptr_eq(&a, &rebuilt), "the CA file changed");
        assert!(
            retired.has_changed().unwrap(),
            "the replaced clients' watches re-open"
        );
        let same = connections
            .clients(find(&catalog, "kind-b"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        assert!(Arc::ptr_eq(&b, &same));

        let proxied = ProxyEnv::from_vars(|name| {
            (name == "HTTPS_PROXY").then(|| "http://proxy.example:3128".to_owned())
        });
        let through = connections
            .clients(
                find(&catalog, "kind-b"),
                &proxied,
                None,
                Gate::unrestricted(),
            )
            .await
            .unwrap()
            .0;
        assert!(!Arc::ptr_eq(&b, &through), "the proxy variables changed");
    }

    #[tokio::test]
    async fn clients_say_whether_this_call_made_them_the_context_s_current_ones() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config"), KUBECONFIG).unwrap();
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let connections = Connections::default();
        let env = ProxyEnv::default();
        let before = load(dir.path());
        let built = |catalog: &kubeconfig::Catalog| {
            let context = find(catalog, "kind-a").clone();
            let connections = &connections;
            let env = env.clone();
            async move {
                connections
                    .clients(&context, &env, None, Gate::unrestricted())
                    .await
                    .unwrap()
                    .1
            }
        };
        assert!(built(&before).await, "the first");
        assert!(!built(&before).await, "the ones it holds");

        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let after = load(dir.path());
        connections.keep(&after.contexts);
        assert!(
            !built(&before).await,
            "built from what changed, and abandoned"
        );
        assert!(built(&after).await, "the context's new ones");
        assert!(!built(&after).await);
    }

    #[tokio::test]
    async fn a_version_is_kept_only_for_the_clients_that_are_current() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config"), KUBECONFIG).unwrap();
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let connections = Connections::default();
        let env = ProxyEnv::default();
        let before = load(dir.path());
        let clients = |catalog: &kubeconfig::Catalog, name: &str| {
            let context = find(catalog, name).clone();
            let (connections, env) = (&connections, env.clone());
            async move {
                connections
                    .clients(&context, &env, None, Gate::unrestricted())
                    .await
                    .unwrap()
                    .0
            }
        };
        let (a, b) = (
            clients(&before, "kind-a").await,
            clients(&before, "kind-b").await,
        );
        assert!(connections.versions().is_empty());
        connections.note_version("kind-a", &a, "v1.37.2");
        connections.note_version("kind-b", &b, "v1.33.4");
        assert_eq!(
            connections.versions().into_iter().collect::<Vec<_>>(),
            ["v1.33.4", "v1.37.2"]
        );

        connections.note_version("kind-b", &a, "v1.99.0");
        assert!(
            !connections.versions().contains("v1.99.0"),
            "clients of another context are not kind-b's"
        );

        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let after = load(dir.path());
        connections.keep(&after.contexts);
        connections.note_version("kind-a", &a, "v1.40.0");
        assert_eq!(
            connections.versions().into_iter().collect::<Vec<_>>(),
            ["v1.33.4"],
            "kind-a's clients were replaced, so what they asked is gone and what they ask now is not kept"
        );
    }

    #[tokio::test]
    async fn of_two_calls_at_once_only_the_one_that_builds_the_clients_says_so() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config"), KUBECONFIG).unwrap();
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let connections = Arc::new(Connections::default());
        let catalog = load(dir.path());
        let a = find(&catalog, "kind-a").clone();
        let slot = Arc::clone(
            connections
                .contexts
                .lock()
                .unwrap()
                .entry("kind-a".to_owned())
                .or_default(),
        );
        let building = slot.building.lock().await;
        let calls: Vec<_> = (0..2)
            .map(|_| {
                let (connections, a) = (Arc::clone(&connections), a.clone());
                tokio::spawn(async move {
                    connections
                        .clients(&a, &ProxyEnv::default(), None, Gate::unrestricted())
                        .await
                        .unwrap()
                })
            })
            .collect();
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        drop(building);
        let mut answers = Vec::new();
        for call in calls {
            answers.push(call.await.unwrap());
        }
        assert!(Arc::ptr_eq(&answers[0].0, &answers[1].0));
        assert_eq!(
            answers.iter().filter(|(_, built)| *built).count(),
            1,
            "{:?}",
            answers.iter().map(|(_, built)| built).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn retiring_reaches_clients_while_new_ones_are_built() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config"), KUBECONFIG).unwrap();
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let connections = Connections::default();
        let catalog = load(dir.path());
        let a = connections
            .clients(
                find(&catalog, "kind-a"),
                &ProxyEnv::default(),
                None,
                Gate::unrestricted(),
            )
            .await
            .unwrap()
            .0;
        let retired = a.connections().retired();
        let network = a.connections().network();

        let slot = Arc::clone(&connections.contexts.lock().unwrap()["kind-a"]);
        let _building = slot.building.lock().await;
        connections.wake();
        assert!(retired.has_changed().unwrap());
        assert!(network.has_changed().unwrap(), "a wake changes the network");
    }

    #[tokio::test]
    async fn a_network_change_that_moved_no_route_tells_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config"), KUBECONFIG).unwrap();
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let connections = Connections::default();
        let catalog = load(dir.path());
        let a = connections
            .clients(
                find(&catalog, "kind-a"),
                &ProxyEnv::default(),
                None,
                Gate::unrestricted(),
            )
            .await
            .unwrap()
            .0;
        let (retired, network) = (a.connections().retired(), a.connections().network());

        connections.retire_moved();
        assert!(!retired.has_changed().unwrap());
        assert!(!network.has_changed().unwrap());
    }

    #[tokio::test]
    async fn a_changed_context_or_proxy_retires_its_clients_at_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config"), KUBECONFIG).unwrap();
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let connections = Connections::default();
        let env = ProxyEnv::default();
        let catalog = load(dir.path());
        let a = connections
            .clients(find(&catalog, "kind-a"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        let b = connections
            .clients(find(&catalog, "kind-b"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        let (a_retired, b_retired) = (a.connections().retired(), b.connections().retired());

        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let catalog = load(dir.path());
        connections.keep(&catalog.contexts);
        assert!(a_retired.has_changed().unwrap(), "its CA file changed");
        assert!(!b_retired.has_changed().unwrap(), "it did not change");
        connections.keep(&catalog.contexts);
        connections.follow_env(&env, no_shell());
        assert!(
            !b_retired.has_changed().unwrap(),
            "the same contexts and proxy retire nothing"
        );

        let proxied = ProxyEnv::from_vars(|name| {
            (name == "HTTPS_PROXY").then(|| "http://proxy.example:3128".to_owned())
        });
        connections.follow_env(&proxied, no_shell());
        assert!(b_retired.has_changed().unwrap(), "the proxy changed");
    }

    #[tokio::test]
    async fn clients_built_from_what_changed_meanwhile_are_retired_at_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config"), KUBECONFIG).unwrap();
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let connections = Connections::default();
        let env = ProxyEnv::default();
        let before = load(dir.path());
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let after = load(dir.path());
        connections.keep(&after.contexts);

        let stale = connections
            .clients(find(&before, "kind-a"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        assert!(
            *stale.connections().abandoned().borrow(),
            "abandoned, which whoever holds them sees however late"
        );
        let current = connections
            .clients(find(&after, "kind-a"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        assert!(!*current.connections().abandoned().borrow());
        let again = connections
            .clients(find(&after, "kind-a"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        assert!(Arc::ptr_eq(&current, &again), "the current ones are kept");
    }

    #[tokio::test]
    async fn clients_whose_plugin_the_shell_s_path_finds_elsewhere_or_nowhere_are_retired() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config"),
            "
clusters: [{ name: a, cluster: { server: 'https://a.example:6443' } }]
contexts: [{ name: kind-a, context: { cluster: a, user: u } }]
users: [{ name: u, user: { exec: { apiVersion: client.authentication.k8s.io/v1, interactiveMode: Never, command: aws } } }]
",
        )
        .unwrap();
        for bin in ["first", "second"] {
            let program = dir.path().join(bin).join("aws");
            std::fs::create_dir_all(program.parent().unwrap()).unwrap();
            std::fs::write(&program, "#!/bin/sh\nexit 1\n").unwrap();
            std::fs::set_permissions(
                &program,
                std::os::unix::fs::PermissionsExt::from_mode(0o755),
            )
            .unwrap();
        }
        let shell = |dirs: &[&str]| {
            let path = std::env::join_paths(dirs.iter().map(|bin| dir.path().join(bin))).unwrap();
            Arc::new(ShellEnv::from_iter([(
                std::ffi::OsString::from("PATH"),
                path,
            )]))
        };
        let registry = twigo_kube::credentials::Registry::new(
            tokio::sync::watch::channel(None).1,
            tokio::sync::watch::channel(None).1,
            tokio::sync::watch::channel(false).1,
            twigo_kube::credentials::Timeouts::default(),
        );
        let catalog = load(dir.path());
        let a = find(&catalog, "kind-a");
        let exec = a.entries.exec().unwrap().unwrap();
        let plugin = |shell: &ShellEnv| {
            Some(Provider::Exec(
                registry.source(exec.resolve(shell).unwrap()),
            ))
        };
        let connections = Connections::default();
        let env = ProxyEnv::default();
        let first = shell(&["first"]);
        connections.follow_env(&env, Arc::clone(&first));
        let built = connections
            .clients(a, &env, plugin(&first), Gate::unrestricted())
            .await
            .unwrap()
            .0;
        let retired = built.connections().retired();

        connections.follow_env(&env, shell(&["first", "second"]));
        assert!(!retired.has_changed().unwrap(), "the same program");

        let second = shell(&["second", "first"]);
        connections.follow_env(&env, Arc::clone(&second));
        assert!(retired.has_changed().unwrap(), "another program");
        let stale = connections
            .clients(a, &env, plugin(&first), Gate::unrestricted())
            .await
            .unwrap();
        assert!(!stale.1);
        assert!(
            *stale.0.connections().abandoned().borrow(),
            "built for the program the shell found before"
        );
        let (current, kept) = connections
            .clients(a, &env, plugin(&second), Gate::unrestricted())
            .await
            .unwrap();
        assert!(kept);
        assert!(!Arc::ptr_eq(&built, &current));

        let retired = current.connections().retired();
        connections.follow_env(&env, shell(&["third"]));
        assert!(retired.has_changed().unwrap(), "no program");
    }

    #[tokio::test]
    async fn a_name_listed_twice_counts_by_its_first() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config"),
            "
clusters:
- name: a
  cluster: { server: 'https://a.example:6443' }
- name: b
  cluster: { server: 'https://b.example:6443' }
contexts:
- name: kind-a
  context: { cluster: a }
- name: kind-a
  context: { cluster: b }
",
        )
        .unwrap();
        let catalog = load(dir.path());
        let twice: Vec<_> = catalog
            .contexts
            .iter()
            .filter(|context| context.name == "kind-a")
            .collect();
        assert_eq!(twice.len(), 2, "the loader keeps both");
        assert_ne!(twice[0].fingerprint, twice[1].fingerprint);
        let connections = Connections::default();
        connections.keep(&catalog.contexts);
        let env = ProxyEnv::default();
        let first = connections
            .clients(twice[0], &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        let again = connections
            .clients(twice[0], &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        assert!(Arc::ptr_eq(&first, &again), "kept, not rebuilt each time");
    }

    #[tokio::test]
    async fn a_build_for_a_slot_keep_dropped_is_abandoned() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config"), KUBECONFIG).unwrap();
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let connections = Arc::new(Connections::default());
        let catalog = load(dir.path());
        let a = find(&catalog, "kind-a").clone();
        connections
            .clients(&a, &ProxyEnv::default(), None, Gate::unrestricted())
            .await
            .unwrap();
        let slot = Arc::clone(&connections.contexts.lock().unwrap()["kind-a"]);
        let building = slot.building.lock().await;
        let proxied = ProxyEnv::from_vars(|name| {
            (name == "HTTPS_PROXY").then(|| "http://proxy.example:3128".to_owned())
        });
        let build = tokio::spawn({
            let (connections, a, proxied) = (Arc::clone(&connections), a.clone(), proxied.clone());
            async move {
                connections
                    .clients(&a, &proxied, None, Gate::unrestricted())
                    .await
                    .unwrap()
                    .0
            }
        });
        tokio::task::yield_now().await;
        connections.keep(std::iter::empty());
        connections.keep(&catalog.contexts);
        connections.follow_env(&proxied, no_shell());
        let fresh = connections
            .clients(&a, &proxied, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        drop(building);

        let orphaned = build.await.unwrap();
        assert!(
            *orphaned.connections().abandoned().borrow(),
            "nothing would reach it in a slot no longer kept"
        );
        let current = connections
            .clients(&a, &proxied, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        assert!(Arc::ptr_eq(&fresh, &current));
        assert!(!*current.connections().abandoned().borrow());
    }

    #[tokio::test]
    async fn a_context_no_source_lists_loses_its_clients() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config"), KUBECONFIG).unwrap();
        ca(
            dir.path(),
            &rcgen::generate_simple_self_signed(["a".to_owned()]).unwrap(),
        );
        let connections = Connections::default();
        let env = ProxyEnv::default();
        let catalog = load(dir.path());
        let b = connections
            .clients(find(&catalog, "kind-b"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;

        let retired = b.connections().retired();
        connections.keep([find(&catalog, "kind-a")]);
        assert!(
            retired.has_changed().unwrap(),
            "the watches over them re-open"
        );
        let again = connections
            .clients(find(&catalog, "kind-b"), &env, None, Gate::unrestricted())
            .await
            .unwrap()
            .0;
        assert!(!Arc::ptr_eq(&b, &again));
    }
}
