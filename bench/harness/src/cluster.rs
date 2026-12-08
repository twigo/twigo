//! What the bench's tools share to reach a kind or kwok cluster.

use std::path::Path;

use kube::Client;
use kube::api::ListParams;
use kube::core::ObjectList;
use twigo_kube::client::{self, Budgets, Clients, Gate};

/// The `api` client of the kubeconfig's current context, which must be a kind or kwok one, with
/// `requests` of them allowed in flight rather than the UI's budget.
pub async fn connect(kubeconfig: &Path, requests: usize) -> Result<Client, String> {
    let cluster = twigo_kube::testing::Cluster::at(kubeconfig).await?;
    let options = client::Options {
        budgets: Budgets {
            requests,
            ..Budgets::default()
        },
        ..client::Options::default()
    };
    Clients::new(&cluster.config, Gate::unrestricted(), options)
        .map(|clients| clients.api)
        .map_err(|e| e.to_string())
}

/// Hands every item of a list to `each`, a page at a time: `fetch` gets one page, and `params`
/// has the page's size.
pub async fn for_each<T: Clone>(
    mut params: ListParams,
    mut fetch: impl AsyncFnMut(&ListParams) -> Result<ObjectList<T>, kube::Error>,
    mut each: impl FnMut(T),
) -> Result<(), kube::Error> {
    loop {
        let page = fetch(&params).await?;
        page.items.into_iter().for_each(&mut each);
        match page.metadata.continue_ {
            Some(token) if !token.is_empty() => params = params.continue_token(&token),
            _ => return Ok(()),
        }
    }
}
