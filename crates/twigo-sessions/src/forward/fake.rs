//! A fake API server for the forward's tests on paused time: the cache's
//! fake, which holds the objects of one namespace and answers their lists
//! and watches as its selectors pick them, behind a server that can be
//! unreachable, never answer, answer late, fail every request after a
//! timeout, reject the credential, forbid a resource, fail to make the
//! clients, and tell what label selectors were asked for.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{Value, json};
use tower::BoxError;
use twigo_cache::fake::Body;
use twigo_cache::hub::{Connect, ConnectError, Hub};
use twigo_ipc::{ErrorCode, IpcError};
use twigo_kube::client::{Budgets, Clients, Pipe};
use twigo_kube::errors::Class;

pub const NAMESPACE: &str = "shop";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(70);

#[derive(Clone, Default)]
pub struct Fake {
    objects: twigo_cache::fake::Fake,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    offline: bool,
    stalled: bool,
    delay: Duration,
    times_out: bool,
    unauthorized: bool,
    no_context: bool,
    untrusted: bool,
    clients_fail: bool,
    forbidden: BTreeSet<String>,
}

/// The clients a hub gets, which are replaced as the core replaces a
/// context's when what they were built from changes.
pub struct Renew {
    fake: Fake,
    budgets: Budgets,
    current: Arc<Mutex<Arc<Clients>>>,
}

impl Renew {
    pub fn clients(&self) -> Arc<Clients> {
        Arc::clone(&self.current.lock().unwrap())
    }

    /// New clients for whoever asks next, and the old ones abandoned.
    pub fn replace(&self) {
        let new = self.fake.clients(self.budgets);
        let old = std::mem::replace(&mut *self.current.lock().unwrap(), new);
        old.connections().abandon();
    }
}

/// The group of a resource the forward's tests put.
pub(super) fn group(resource: &str) -> &'static str {
    match resource {
        "endpointslices" => "discovery.k8s.io",
        "deployments" | "statefulsets" | "daemonsets" | "replicasets" => "apps",
        "jobs" | "cronjobs" => "batch",
        _ => "",
    }
}

impl Fake {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// The hub over this server, with the clients every context gets.
    pub fn hub(&self, budgets: Budgets) -> (Hub, Arc<Clients>) {
        let (hub, renew) = self.renewing(budgets);
        (hub, renew.clients())
    }

    /// [`Fake::hub`], whose clients can be replaced.
    pub fn renewing(&self, budgets: Budgets) -> (Hub, Renew) {
        let renew = Renew {
            fake: self.clone(),
            budgets,
            current: Arc::new(Mutex::new(self.clients(budgets))),
        };
        let connect: Connect = {
            let current = Arc::clone(&renew.current);
            let fake = self.clone();
            Arc::new(move |_context| {
                let clients = Arc::clone(&current.lock().unwrap());
                let (missing, untrusted, failing) = {
                    let state = fake.state();
                    (state.no_context, state.untrusted, state.clients_fail)
                };
                Box::pin(async move {
                    if missing {
                        return Err(ConnectError::new(
                            IpcError::new(
                                ErrorCode::ContextNotListed,
                                "no source lists the context \"kind-test\"",
                            ),
                            Class::NotFound,
                        ));
                    }
                    if untrusted {
                        return Err(ConnectError::new(
                            IpcError::new(
                                ErrorCode::CredentialsUntrusted,
                                "Twigo runs aws only once you trust it",
                            ),
                            Class::Credential { unanswered: false },
                        ));
                    }
                    if failing {
                        return Err(ConnectError::new(
                            IpcError::new(
                                ErrorCode::ConnectOther,
                                "the context's clients could not be made",
                            ),
                            Class::Refused,
                        ));
                    }
                    Ok(clients)
                })
            })
        };
        (Hub::new(connect), renew)
    }

    fn clients(&self, budgets: Budgets) -> Arc<Clients> {
        let fake = self.clone();
        let service = tower::service_fn(move |request: Request<kube::client::Body>| {
            let fake = fake.clone();
            async move {
                if fake.state().stalled {
                    std::future::pending::<()>().await;
                }
                let delay = fake.state().delay;
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                if fake.state().times_out {
                    tokio::time::sleep(REQUEST_TIMEOUT).await;
                    return Err::<Response<Body>, BoxError>("request timed out".into());
                }
                fake.respond(request).await
            }
        });
        Arc::new(Clients::over(Pipe::new(service), budgets))
    }

    /// Adds or replaces an object of `resource`, such as `pods`.
    pub fn put(&self, resource: &str, mut object: Value) {
        object["metadata"]["namespace"] = json!(NAMESPACE);
        self.objects
            .put(group(resource), resource, Some(NAMESPACE), object);
    }

    pub fn remove(&self, resource: &str, name: &str) {
        self.objects
            .delete_from(group(resource), resource, Some(NAMESPACE), name);
    }

    pub fn set_offline(&self, offline: bool) {
        self.state().offline = offline;
    }

    pub fn set_stalled(&self, stalled: bool) {
        self.state().stalled = stalled;
    }

    /// Answers every request `delay` after it arrives.
    pub fn set_delay(&self, delay: Duration) {
        self.state().delay = delay;
    }

    pub fn set_times_out(&self, times_out: bool) {
        self.state().times_out = times_out;
    }

    /// Answers 401 to every request for a resource, as a cluster that
    /// rejects the credential does.
    pub fn set_unauthorized(&self, unauthorized: bool) {
        self.state().unauthorized = unauthorized;
    }

    pub fn set_no_context(&self, missing: bool) {
        self.state().no_context = missing;
    }

    /// The context's credential plugin is not trusted yet.
    pub fn set_untrusted(&self, untrusted: bool) {
        self.state().untrusted = untrusted;
    }

    /// The context's clients cannot be made, in a way that may pass.
    pub fn set_clients_fail(&self, failing: bool) {
        self.state().clients_fail = failing;
    }

    pub fn forbid(&self, resource: &str, forbidden: bool) {
        let mut state = self.state();
        if forbidden {
            state.forbidden.insert(resource.to_owned());
        } else {
            state.forbidden.remove(resource);
        }
    }

    pub fn release(&self, git_version: &str) {
        self.objects.state().git_version = Some(git_version.to_owned());
    }

    pub fn emulate(&self, major: u32, minor: u32) {
        self.objects.state().emulating = Some((major, minor));
    }

    pub fn allow(&self, verb: &str, subresource: &str, pod: &str) {
        self.objects
            .allow_on(Some(NAMESPACE), verb, "pods", subresource, Some(pod));
    }

    pub fn end_watches(&self) {
        self.objects.end_watches();
    }

    /// How many watches are open.
    pub fn watching(&self) -> usize {
        self.objects.watching()
    }

    /// What the label selectors of the requests for a resource said.
    pub fn label_selectors(&self, resource: &str) -> BTreeSet<String> {
        let suffix = format!("/namespaces/{NAMESPACE}/{resource}");
        let state = self.objects.state();
        state
            .requests
            .iter()
            .filter_map(|(_, request)| {
                let (path, query) = request.split_once('?')?;
                path.ends_with(&suffix).then_some(query)
            })
            .flat_map(|query| form_urlencoded::parse(query.as_bytes()).into_owned())
            .filter(|(key, _)| key == "labelSelector")
            .map(|(_, selector)| selector)
            .collect()
    }

    async fn respond(
        &self,
        request: Request<kube::client::Body>,
    ) -> Result<Response<Body>, BoxError> {
        if self.state().offline {
            return Err("connection refused".into());
        }
        let path = request.uri().path().to_owned();
        if path == "/version" || path.ends_with("selfsubjectaccessreviews") {
            return self.objects.answer(request).await;
        }
        let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
        let resource = match segments[..] {
            ["api", "v1", "namespaces", NAMESPACE, resource]
            | ["apis", _, _, "namespaces", NAMESPACE, resource] => resource.to_owned(),
            _ => panic!("the fake serves no {path}"),
        };
        let refusal = {
            let state = self.state();
            if state.unauthorized {
                Some((
                    StatusCode::UNAUTHORIZED,
                    "Unauthorized".to_owned(),
                    "Unauthorized",
                ))
            } else if state.forbidden.contains(&resource) {
                Some((
                    StatusCode::FORBIDDEN,
                    format!("{resource} is forbidden"),
                    "Forbidden",
                ))
            } else {
                None
            }
        };
        if let Some((code, message, reason)) = refusal {
            self.objects
                .state()
                .requests
                .push((tokio::time::Instant::now(), request.uri().to_string()));
            return Ok(full(
                code,
                &json!({
                    "kind": "Status",
                    "apiVersion": "v1",
                    "status": "Failure",
                    "message": message,
                    "reason": reason,
                    "code": code.as_u16(),
                }),
            ));
        }
        self.objects.answer(request).await
    }
}

fn full(code: StatusCode, value: &Value) -> Response<Body> {
    let body = Full::new(bytes::Bytes::from(serde_json::to_vec(value).unwrap()));
    let mut response = Response::new(body.boxed_unsync());
    *response.status_mut() = code;
    response
}
