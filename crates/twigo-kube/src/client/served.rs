//! Who serves a group-version, read with Twigo's own clients, the UI's,
//! whatever actor asks, where nothing kept knows it (ARCHITECTURE 6.4): the
//! gate takes a dry run outside kube-apiserver's own groups for one only once
//! a read says kube-apiserver serves it itself, so whatever sends one reads
//! this first. The read is a `GET`, which never waits on it. The answer is
//! the gate's own, kept for every actor of the context, so no actor's grant
//! needs to cover the read.

use http::Request;
use k8s_openapi::kube_aggregator::pkg::apis::apiregistration::v1::APIService;
use kube::Api;
use twigo_policy::{Attributes, Server, api_service};

use super::Clients;

/// Who serves `group/version`, as its APIService says; none when it cannot
/// be read.
pub(super) async fn server(clients: &Clients, group: &str, version: &str) -> Option<Server> {
    let gate = clients.gate();
    if let Some(server) = gate.served(group, version) {
        return Some(server);
    }
    let name = api_service(group, version);
    let api = Api::<APIService>::all(clients.reader().clone());
    let read = api.get(&name).await.ok()?;
    let spec = read
        .spec
        .filter(|_| read.metadata.name.as_deref() == Some(&*name))?;
    let server = match spec.service {
        None => Server::Itself,
        Some(_) => Server::Aggregated,
    };
    gate.keep(group, version, server);
    Some(server)
}

/// What the gate of `clients` reads of `request`, once who serves the
/// group-version it dry-runs is read.
pub(super) async fn attributes<B>(clients: &Clients, request: &Request<B>) -> Attributes {
    if let Some((group, version)) = Attributes::dry_run_group(request) {
        server(clients, &group, &version).await;
    }
    clients.gate().attributes(request)
}
