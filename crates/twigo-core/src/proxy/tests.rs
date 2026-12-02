use twigo_kube::client::ProxyEnv;

use super::*;
use crate::testing::TestCore;

const KUBECONFIG: &str = "
clusters:
- name: a
  cluster: { server: 'https://127.0.0.1:1' }
contexts:
- name: kind-a
  context: { cluster: a }
";

async fn built(core: &Core, holder: &Holder) -> (Arc<Clients>, Arc<ActorClients>) {
    let Ok(built) = core.proxy.clients(core, holder).await else {
        panic!("refused");
    };
    built
}

#[tokio::test]
async fn an_actor_s_clients_are_built_again_over_rebuilt_clients_of_the_context() {
    let dir = tempfile::tempdir().unwrap();
    let (core, windows) = TestCore::new(dir.path()).kubeconfig(KUBECONFIG).start();
    core.catalog.contexts().await;
    let holder = Holder {
        process: 0,
        label: "Terminal 1".into(),
        window: windows.open("main").id().clone(),
        context: "kind-a".to_owned(),
        connection: core.policy.connection("kind-a").unwrap(),
        prefix: String::new(),
        digest: [0; 32],
        ended: CancellationToken::new(),
    };
    let (clients, actor) = built(&core, &holder).await;
    let (_, kept) = built(&core, &holder).await;
    assert!(Arc::ptr_eq(&actor, &kept));

    let proxied = ProxyEnv::from_vars(|name| {
        (name == "HTTPS_PROXY").then(|| "http://proxy.example:3128".to_owned())
    });
    core.proxy_env.send_replace(Some(proxied.clone()));
    core.connections.follow_env(&proxied);
    let (rebuilt, again) = built(&core, &holder).await;
    assert_ne!(rebuilt.build(), clients.build());
    assert!(!Arc::ptr_eq(&actor, &again));
}
