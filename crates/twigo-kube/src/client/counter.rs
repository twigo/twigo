//! The stream counter of a context (ARCHITECTURE 3.2): a budget per class of
//! stream, below every actor. Watches go on connections of their own, as
//! many as their servers allow within the context's bound; the other classes
//! share the api connection, whose server allows 100 concurrent streams,
//! and hyper queues the rest without a word.

use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use http::{Request, Response, Uri};
use http_body::{Body, Frame, SizeHint};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tower::{BoxError, Layer, Service, ServiceExt};

use super::watches::{CONNECTIONS, ForWatches};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Watch,
    Log,
    Request,
    /// An exec, attach or port-forward connection, for its whole life.
    Session,
    /// A stream of the policy proxy.
    Proxied,
}

/// Who a stream is for: requests of anyone but the UI share a smaller
/// budget, so an agent's lists cannot starve the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Party {
    Ui,
    Other,
}

impl Class {
    /// The class of a request a client sends, which sessions and the
    /// proxy's streams do not take from their URI.
    pub fn of(uri: &Uri) -> Self {
        let query = uri.query().unwrap_or_default();
        let flag = |name: &str| {
            form_urlencoded::parse(query.as_bytes())
                .find(|(key, _)| key == name)
                .is_some_and(|(_, value)| is_true(&value))
        };
        if flag("watch") {
            Class::Watch
        } else if uri.path().ends_with("/log") && flag("follow") {
            Class::Log
        } else {
            Class::Request
        }
    }
}

/// How the API server reads a boolean query parameter: its first value is
/// false only when it is `0` or `false` in any case
/// (apimachinery's `Convert_Slice_string_To_bool`).
fn is_true(value: &str) -> bool {
    value != "0" && !value.eq_ignore_ascii_case("false")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budgets {
    /// The context's bound: its watch connections carry as many as their
    /// servers allow, up to this.
    pub watches: usize,
    pub logs: usize,
    pub requests: usize,
    /// Of `requests`, what actors other than the UI may hold.
    pub others: usize,
    pub sessions: usize,
    pub proxied: usize,
}

impl Budgets {
    /// The streams the counter admits on the `api` client's connection:
    /// every class but watches, which go on connections of their own, and
    /// sessions, which upgrade on the `sessions` client's.
    pub(super) fn api_streams(&self) -> usize {
        self.logs + self.requests + self.proxied
    }
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            watches: 1000,
            logs: 32,
            requests: 28,
            others: 20,
            sessions: 64,
            proxied: 16,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Slots {
    pub held: usize,
    pub queued: usize,
}

/// What each class holds and how many of its streams wait, and the watch
/// connections open and the watches each takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub watches: Slots,
    pub logs: Slots,
    pub requests: Slots,
    pub sessions: Slots,
    pub proxied: Slots,
    pub watch_connections: usize,
    pub room: usize,
    /// The watches the context may hold: the bound until a watch connection
    /// has read what its server allows, then the bound or fewer where the
    /// servers allow fewer. Before that the counter admits at most 24 of
    /// them, one on each connection, so it is not the permits.
    pub capacity: usize,
}

impl Usage {
    fn slots(&mut self, class: Class) -> &mut Slots {
        match class {
            Class::Watch => &mut self.watches,
            Class::Log => &mut self.logs,
            Class::Request => &mut self.requests,
            Class::Session => &mut self.sessions,
            Class::Proxied => &mut self.proxied,
        }
    }
}

/// A request's extension, told `true` when the request starts waiting for
/// its class's budget and `false` once the counter admits it or it is given
/// up: how a watch learns that it is `queued` (ARCHITECTURE 3.7), and the
/// hub that a list waits for a request slot.
#[derive(Clone)]
pub struct Waiting(pub Arc<dyn Fn(bool) + Send + Sync>);

/// A request's extension: a watch that sends its initial events, which also
/// takes a [`Class::Request`] slot once admitted, told its wait through this
/// [`Waiting`], since the server holds a seat for it until they are sent
/// (ARCHITECTURE 3.2).
#[derive(Clone)]
pub struct InitialEvents(pub Waiting);

/// A response's extension: the request slot of [`InitialEvents`], held until
/// it is taken out and dropped, as its initial events end.
#[derive(Clone)]
pub struct InitialSlot {
    _permit: Arc<Permit>,
}

/// A request's extension: a stream of the policy proxy (ARCHITECTURE 3.2,
/// 6.4), which takes a permit of [`Class::Proxied`] for its response's life,
/// whatever its URI, or fails at once with [`OverBudget`].
#[derive(Debug, Clone, Copy)]
pub struct Proxied;

/// A proxied request found every stream of the proxy's budget taken.
#[derive(Debug, thiserror::Error)]
#[error("the policy proxy's streams of this context are all in use")]
pub struct OverBudget;

#[derive(Clone)]
pub struct Counter(Arc<Inner>);

struct Inner {
    watches: Arc<Semaphore>,
    capacity: Mutex<Capacity>,
    /// Whether the watches' capacity is their servers', which a watch that
    /// waits for it is queued under.
    known: watch::Sender<bool>,
    logs: Arc<Semaphore>,
    requests: Arc<Semaphore>,
    others: Arc<Semaphore>,
    sessions: Arc<Semaphore>,
    proxied: Arc<Semaphore>,
    usage: watch::Sender<Usage>,
}

/// The watches the watch connections take: the bound, or fewer where their
/// servers allow fewer. What it is lowered by while its watches are held is
/// owed, and paid by the watches that end.
struct Capacity {
    bound: usize,
    size: usize,
    debt: usize,
}

impl Counter {
    pub fn new(budgets: Budgets) -> Self {
        // One watch per connection is what any server allows.
        let size = budgets.watches.min(CONNECTIONS);
        Self(Arc::new(Inner {
            watches: Arc::new(Semaphore::new(size)),
            capacity: Mutex::new(Capacity {
                bound: budgets.watches,
                size,
                debt: 0,
            }),
            known: watch::Sender::new(size == budgets.watches),
            logs: Arc::new(Semaphore::new(budgets.logs)),
            requests: Arc::new(Semaphore::new(budgets.requests)),
            others: Arc::new(Semaphore::new(budgets.others)),
            sessions: Arc::new(Semaphore::new(budgets.sessions)),
            proxied: Arc::new(Semaphore::new(budgets.proxied)),
            usage: watch::Sender::new(Usage {
                capacity: budgets.watches,
                ..Usage::default()
            }),
        }))
    }

    pub fn usage(&self) -> watch::Receiver<Usage> {
        self.0.usage.subscribe()
    }

    /// Waits until the class has a free stream; a stream that has to wait
    /// counts as queued meanwhile, and tells `waiting`. A watch that waits
    /// before the first watch connection says what its server allows is not
    /// queued yet.
    pub async fn admit(&self, class: Class, party: Party, waiting: Option<&Waiting>) -> Permit {
        if let Some(permit) = self.try_admit(class, party) {
            return permit;
        }
        if class == Class::Watch {
            return self.admit_watch(waiting).await;
        }
        let _queued = Queued::new(self, class, waiting);
        let share = match self.share(class, party) {
            Some(share) => Some(Self::acquire(share).await),
            None => None,
        };
        let permit = Self::acquire(Arc::clone(self.semaphore(class))).await;
        self.held(class, share, permit)
    }

    async fn admit_watch(&self, waiting: Option<&Waiting>) -> Permit {
        let mut acquire = pin!(Self::acquire(Arc::clone(&self.0.watches)));
        let mut known = self.0.known.subscribe();
        tokio::select! {
            biased;
            permit = &mut acquire => return self.held(Class::Watch, None, permit),
            _ = known.wait_for(|known| *known) => {}
        }
        let _queued = Queued::new(self, Class::Watch, waiting);
        let permit = acquire.await;
        self.held(Class::Watch, None, permit)
    }

    /// Sizes the watches to `room` on each of the most watch connections,
    /// within the bound.
    pub(super) fn room(&self, room: usize) {
        let mut capacity = self.0.capacity.lock().expect("capacity lock");
        let size = capacity.bound.min(CONNECTIONS.saturating_mul(room));
        if size > capacity.size {
            let raised = size - capacity.size;
            let paid = raised.min(capacity.debt);
            capacity.debt -= paid;
            self.0.watches.add_permits(raised - paid);
        } else {
            let lowered = capacity.size - size;
            let forgotten = self.0.watches.forget_permits(lowered);
            capacity.debt += lowered - forgotten;
        }
        capacity.size = size;
        drop(capacity);
        self.0.usage.send_modify(|usage| {
            usage.room = room;
            usage.capacity = size;
        });
        self.0.known.send_replace(true);
    }

    pub(super) fn watch_connections(&self, open: usize) {
        self.0.usage.send_if_modified(|usage| {
            std::mem::replace(&mut usage.watch_connections, open) != open
        });
    }

    /// Takes back a watch's permit while the capacity is owed one.
    fn give_back(&self, permit: OwnedSemaphorePermit) {
        let mut capacity = self.0.capacity.lock().expect("capacity lock");
        if capacity.debt > 0 {
            capacity.debt -= 1;
            permit.forget();
        } else {
            drop(permit);
        }
    }

    /// A free stream of the class now, for what refuses rather than waits.
    pub fn try_admit(&self, class: Class, party: Party) -> Option<Permit> {
        let share = match self.share(class, party) {
            Some(share) => Some(share.try_acquire_owned().ok()?),
            None => None,
        };
        let permit = Arc::clone(self.semaphore(class)).try_acquire_owned().ok()?;
        Some(self.held(class, share, permit))
    }

    fn share(&self, class: Class, party: Party) -> Option<Arc<Semaphore>> {
        (class == Class::Request && party == Party::Other).then(|| Arc::clone(&self.0.others))
    }

    fn semaphore(&self, class: Class) -> &Arc<Semaphore> {
        match class {
            Class::Watch => &self.0.watches,
            Class::Log => &self.0.logs,
            Class::Request => &self.0.requests,
            Class::Session => &self.0.sessions,
            Class::Proxied => &self.0.proxied,
        }
    }

    async fn acquire(semaphore: Arc<Semaphore>) -> OwnedSemaphorePermit {
        semaphore
            .acquire_owned()
            .await
            .expect("the counter never closes its semaphores")
    }

    fn held(
        &self,
        class: Class,
        share: Option<OwnedSemaphorePermit>,
        permit: OwnedSemaphorePermit,
    ) -> Permit {
        self.change(class, |slots| slots.held += 1);
        Permit {
            counter: self.clone(),
            class,
            _share: share,
            permit: Some(permit),
        }
    }

    fn change(&self, class: Class, change: impl FnOnce(&mut Slots)) {
        self.0.usage.send_modify(|usage| change(usage.slots(class)));
    }
}

/// Counts a waiting stream until it is admitted or given up, and tells its
/// request.
struct Queued<'a> {
    counter: &'a Counter,
    class: Class,
    waiting: Option<&'a Waiting>,
}

impl<'a> Queued<'a> {
    fn new(counter: &'a Counter, class: Class, waiting: Option<&'a Waiting>) -> Self {
        counter.change(class, |slots| slots.queued += 1);
        if let Some(waiting) = waiting {
            (waiting.0)(true);
        }
        Self {
            counter,
            class,
            waiting,
        }
    }
}

impl Drop for Queued<'_> {
    fn drop(&mut self) {
        self.counter.change(self.class, |slots| slots.queued -= 1);
        if let Some(waiting) = self.waiting {
            (waiting.0)(false);
        }
    }
}

pub struct Permit {
    counter: Counter,
    class: Class,
    _share: Option<OwnedSemaphorePermit>,
    permit: Option<OwnedSemaphorePermit>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        if let Some(permit) = self.permit.take()
            && self.class == Class::Watch
        {
            self.counter.give_back(permit);
        }
        self.counter.change(self.class, |slots| slots.held -= 1);
    }
}

#[derive(Clone)]
pub struct CounterLayer(pub Counter, pub Party);

impl<S> Layer<S> for CounterLayer {
    type Service = Counted<S>;

    fn layer(&self, inner: S) -> Self::Service {
        Counted {
            counter: self.0.clone(),
            party: self.1,
            inner,
        }
    }
}

#[derive(Clone)]
pub struct Counted<S> {
    counter: Counter,
    party: Party,
    inner: S,
}

impl<S, B, R> Service<Request<B>> for Counted<S>
where
    S: Service<Request<B>, Response = Response<R>> + Clone + Send + 'static,
    S::Future: Send,
    S::Error: Into<BoxError>,
    B: Send + 'static,
{
    type Response = Response<Permitted<R>>;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, BoxError>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), BoxError>> {
        // Readiness is the inner service's, awaited once admitted.
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut request: Request<B>) -> Self::Future {
        let counter = self.counter.clone();
        let party = self.party;
        let inner = self.inner.clone();
        Box::pin(async move {
            let permit = if request.extensions().get::<Proxied>().is_some() {
                counter.try_admit(Class::Proxied, party).ok_or(OverBudget)?
            } else {
                let waiting = request.extensions().get::<Waiting>().cloned();
                let class = Class::of(request.uri());
                let permit = counter.admit(class, party, waiting.as_ref()).await;
                if class == Class::Watch {
                    request.extensions_mut().insert(ForWatches);
                }
                permit
            };
            let slot = match request.extensions_mut().remove::<InitialEvents>() {
                Some(InitialEvents(waiting)) if permit.class == Class::Watch => {
                    let slot = counter.admit(Class::Request, party, Some(&waiting)).await;
                    Some(InitialSlot {
                        _permit: Arc::new(slot),
                    })
                }
                _ => None,
            };
            let mut response = inner.oneshot(request).await.map_err(Into::into)?;
            if let Some(slot) = slot {
                response.extensions_mut().insert(slot);
            }
            Ok(response.map(|body| Permitted {
                body,
                permit: Some(permit),
            }))
        })
    }
}

/// A response body that holds its stream's permit until it ends or is
/// dropped.
pub struct Permitted<B> {
    body: B,
    permit: Option<Permit>,
}

impl<B> Body for Permitted<B>
where
    B: Body + Unpin,
{
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let polled = Pin::new(&mut self.body).poll_frame(cx);
        if matches!(polled, Poll::Ready(None | Some(Err(_)))) {
            self.permit.take();
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::time::Duration;

    use http_body_util::{BodyExt, Empty};

    use super::*;

    #[test]
    fn classes() {
        let class = |uri: &str| Class::of(&uri.parse().unwrap());
        assert_eq!(class("/api/v1/pods?watch=true"), Class::Watch);
        assert_eq!(
            class("/api/v1/pods?watch=1&resourceVersion=4"),
            Class::Watch
        );
        assert_eq!(class("/api/v1/pods?watch="), Class::Watch);
        assert_eq!(class("/api/v1/pods?watch=FALSE"), Class::Request);
        assert_eq!(class("/api/v1/pods?watch=0&watch=1"), Class::Request);
        assert_eq!(class("/api/v1/pods"), Class::Request);
        assert_eq!(
            class("/api/v1/namespaces/a/pods/p/log?follow=true"),
            Class::Log
        );
        assert_eq!(
            class("/api/v1/namespaces/a/pods/p/log?follow=false"),
            Class::Request
        );
        assert_eq!(class("/api/v1/namespaces/a/pods/p/log"), Class::Request);
        assert_eq!(
            class("/api/v1/namespaces/a/configmaps/log?follow=true"),
            Class::Log
        );
    }

    fn counted(
        counter: &Counter,
    ) -> impl Service<
        Request<()>,
        Response = Response<Permitted<Empty<bytes::Bytes>>>,
        Error = BoxError,
        Future: Send + 'static,
    > + Clone
    + Send
    + 'static {
        let ok = |_| async { Ok::<_, Infallible>(Response::new(Empty::new())) };
        CounterLayer(counter.clone(), Party::Ui).layer(tower::service_fn(ok))
    }

    fn request(uri: &str) -> Request<()> {
        Request::get(uri).body(()).unwrap()
    }

    #[tokio::test]
    async fn a_stream_over_its_budget_waits_until_one_ends() {
        let counter = Counter::new(Budgets {
            watches: 2,
            logs: 1,
            requests: 1,
            ..Budgets::default()
        });
        let service = counted(&counter);
        let first = service
            .clone()
            .oneshot(request("/w?watch=1"))
            .await
            .unwrap();
        let _second = service
            .clone()
            .oneshot(request("/w?watch=1"))
            .await
            .unwrap();
        let third = tokio::spawn(service.clone().oneshot(request("/w?watch=1")));
        let mut usage = counter.usage();
        usage
            .wait_for(|usage| usage.watches.queued == 1)
            .await
            .unwrap();
        assert_eq!(usage.borrow().watches, Slots { held: 2, queued: 1 });

        let log = service
            .clone()
            .oneshot(request("/p/log?follow=1"))
            .await
            .unwrap();
        let get = service.clone().oneshot(request("/version")).await.unwrap();
        assert_eq!(usage.borrow().logs, Slots { held: 1, queued: 0 });
        assert_eq!(usage.borrow().requests, Slots { held: 1, queued: 0 });
        assert!(!third.is_finished());

        drop(first);
        let third = tokio::time::timeout(Duration::from_secs(1), third)
            .await
            .expect("the third watch starts once the first ends")
            .unwrap()
            .unwrap();
        assert_eq!(usage.borrow().watches, Slots { held: 2, queued: 0 });

        let mut body = get.into_body();
        assert!(body.frame().await.is_none());
        assert_eq!(usage.borrow().requests, Slots::default());
        drop((third, log));
        assert_eq!(usage.borrow().logs, Slots::default());
    }

    #[tokio::test]
    async fn a_request_learns_that_it_waits() {
        let counter = Counter::new(Budgets {
            watches: 1,
            logs: 1,
            requests: 1,
            ..Budgets::default()
        });
        let service = counted(&counter);
        let told = Arc::new(std::sync::Mutex::new(Vec::new()));
        let waiting = |request: &mut Request<()>| {
            let told = Arc::clone(&told);
            request
                .extensions_mut()
                .insert(Waiting(Arc::new(move |queued| {
                    told.lock().unwrap().push(queued);
                })));
        };
        let mut first = request("/w?watch=1");
        waiting(&mut first);
        let first = service.clone().oneshot(first).await.unwrap();
        assert!(told.lock().unwrap().is_empty(), "admitted at once");

        let mut second = request("/w?watch=1");
        waiting(&mut second);
        let second = tokio::spawn(service.oneshot(second));
        let mut usage = counter.usage();
        usage
            .wait_for(|usage| usage.watches.queued == 1)
            .await
            .unwrap();
        assert_eq!(*told.lock().unwrap(), [true]);
        drop(first);
        second.await.unwrap().unwrap();
        assert_eq!(*told.lock().unwrap(), [true, false]);
    }

    #[tokio::test]
    async fn a_stream_given_up_while_queued_leaves_the_queue() {
        let counter = Counter::new(Budgets {
            watches: 1,
            logs: 1,
            requests: 1,
            ..Budgets::default()
        });
        let service = counted(&counter);
        let _held = service.clone().oneshot(request("/version")).await.unwrap();
        let waiting = tokio::spawn(service.oneshot(request("/version")));
        let mut usage = counter.usage();
        usage
            .wait_for(|usage| usage.requests.queued == 1)
            .await
            .unwrap();
        waiting.abort();
        let left = usage.wait_for(|usage| usage.requests.queued == 0);
        tokio::time::timeout(Duration::from_secs(1), left)
            .await
            .expect("the aborted stream leaves the queue")
            .unwrap();
        assert_eq!(usage.borrow().requests.held, 1);
    }
    #[tokio::test]
    async fn actors_other_than_the_ui_hold_only_their_share_of_the_requests() {
        let counter = Counter::new(Budgets {
            requests: 3,
            others: 2,
            ..Budgets::default()
        });
        let other = |counter: &Counter| {
            let counter = counter.clone();
            tokio::spawn(async move { counter.admit(Class::Request, Party::Other, None).await })
        };
        let first = other(&counter).await.unwrap();
        let second = other(&counter).await.unwrap();
        let third = other(&counter);
        let mut usage = counter.usage();
        usage
            .wait_for(|usage| usage.requests.queued == 1)
            .await
            .unwrap();
        assert_eq!(usage.borrow().requests, Slots { held: 2, queued: 1 });

        let ui = counter.admit(Class::Request, Party::Ui, None).await;
        assert_eq!(usage.borrow().requests, Slots { held: 3, queued: 1 });
        assert!(
            counter.try_admit(Class::Request, Party::Other).is_none(),
            "their share is full"
        );
        drop(ui);
        assert!(
            !third.is_finished(),
            "the UI's stream was no part of their share"
        );

        drop(first);
        let third = tokio::time::timeout(Duration::from_secs(1), third)
            .await
            .expect("it takes the share's freed stream")
            .unwrap();
        assert_eq!(usage.borrow().requests, Slots { held: 2, queued: 0 });
        drop((second, third));
        assert_eq!(usage.borrow().requests, Slots::default());
    }

    #[tokio::test]
    async fn the_ui_waits_for_the_budget_and_not_for_the_share() {
        let counter = Counter::new(Budgets {
            requests: 1,
            others: 1,
            ..Budgets::default()
        });
        let held = counter.admit(Class::Request, Party::Other, None).await;
        let ui = counter.clone();
        let ui = tokio::spawn(async move { ui.admit(Class::Request, Party::Ui, None).await });
        let mut usage = counter.usage();
        usage
            .wait_for(|usage| usage.requests.queued == 1)
            .await
            .unwrap();
        drop(held);
        tokio::time::timeout(Duration::from_secs(1), ui)
            .await
            .expect("the UI gets the freed stream")
            .unwrap();
    }

    #[tokio::test]
    async fn sessions_wait_and_the_proxy_refuses_over_their_budgets() {
        let counter = Counter::new(Budgets {
            sessions: 1,
            proxied: 1,
            ..Budgets::default()
        });
        let session = counter.admit(Class::Session, Party::Ui, None).await;
        let proxied = counter.try_admit(Class::Proxied, Party::Other).unwrap();
        assert!(counter.try_admit(Class::Proxied, Party::Other).is_none());
        assert!(counter.try_admit(Class::Session, Party::Other).is_none());
        let mut usage = counter.usage();
        assert_eq!(usage.borrow().proxied, Slots { held: 1, queued: 0 });
        assert_eq!(usage.borrow().requests, Slots::default());

        let waits = counter.clone();
        let waits = tokio::spawn(async move { waits.admit(Class::Session, Party::Ui, None).await });
        usage
            .wait_for(|usage| usage.sessions.queued == 1)
            .await
            .unwrap();
        drop(session);
        let next = tokio::time::timeout(Duration::from_secs(1), waits)
            .await
            .expect("closing a session starts the next")
            .unwrap();
        assert_eq!(usage.borrow().sessions, Slots { held: 1, queued: 0 });
        drop((next, proxied));
        assert!(counter.try_admit(Class::Proxied, Party::Other).is_some());
    }

    fn proxied(uri: &str) -> Request<()> {
        let mut request = request(uri);
        request.extensions_mut().insert(Proxied);
        request
    }

    #[tokio::test]
    async fn a_proxied_request_over_its_budget_fails_at_once_and_takes_no_other_stream() {
        let counter = Counter::new(Budgets {
            proxied: 1,
            ..Budgets::default()
        });
        let service = counted(&counter);
        let usage = counter.usage();
        let idle = *usage.borrow();
        let held = service
            .clone()
            .oneshot(proxied("/api/v1/pods?watch=1"))
            .await
            .unwrap();
        for uri in [
            "/api/v1/pods?watch=1",
            "/api/v1/namespaces/a/pods/p/log?follow=true",
            "/api/v1/pods",
        ] {
            let refused = tokio::time::timeout(
                Duration::from_secs(1),
                service.clone().oneshot(proxied(uri)),
            )
            .await
            .expect("it fails at once")
            .err()
            .expect("over the budget");
            assert!(refused.is::<OverBudget>(), "{uri}: {refused}");
        }
        assert_eq!(
            *usage.borrow(),
            Usage {
                proxied: Slots { held: 1, queued: 0 },
                ..idle
            },
            "no watch, log or request stream taken or waited for"
        );
        drop(held);
        assert_eq!(*usage.borrow(), idle);
    }

    #[tokio::test]
    async fn a_proxied_watch_counts_among_the_proxy_s_streams_and_not_the_watches() {
        let counter = Counter::new(Budgets {
            watches: 1,
            ..Budgets::default()
        });
        let service = counted(&counter);
        let _hub = service
            .clone()
            .oneshot(request("/api/v1/pods?watch=1"))
            .await
            .unwrap();
        let watch = tokio::time::timeout(
            Duration::from_secs(1),
            service.oneshot(proxied("/api/v1/pods?watch=1")),
        )
        .await
        .expect("it waits for no watch")
        .unwrap();
        let usage = *counter.usage().borrow();
        assert_eq!(usage.watches, Slots { held: 1, queued: 0 });
        assert_eq!(usage.proxied, Slots { held: 1, queued: 0 });
        drop(watch);
        assert_eq!(counter.usage().borrow().proxied, Slots::default());
    }

    #[tokio::test]
    async fn a_lowered_limit_takes_back_free_permits_and_those_that_return() {
        let counter = Counter::new(Budgets {
            watches: 100,
            ..Budgets::default()
        });
        let capacity = |counter: &Counter| counter.usage().borrow().capacity;
        assert_eq!(
            capacity(&counter),
            100,
            "the bound, until a watch connection has read its server's limit"
        );
        counter.room(99);
        assert_eq!(capacity(&counter), 100);
        let admit = |counter: &Counter| counter.try_admit(Class::Watch, Party::Ui);
        let mut held: Vec<_> = (0..30).map(|_| admit(&counter).unwrap()).collect();

        counter.room(1);
        assert_eq!(capacity(&counter), 24);
        assert!(admit(&counter).is_none(), "24 at most, and 30 held");
        let waits = counter.clone();
        let waits = tokio::spawn(async move { waits.admit(Class::Watch, Party::Ui, None).await });
        let mut usage = counter.usage();
        usage
            .wait_for(|usage| usage.watches.queued == 1)
            .await
            .unwrap();
        held.truncate(24);
        tokio::task::yield_now().await;
        assert_eq!(
            usage.borrow().watches,
            Slots {
                held: 24,
                queued: 1
            },
            "the six that ended were owed"
        );
        held.pop();
        held.push(waits.await.unwrap());

        counter.room(2);
        assert_eq!(capacity(&counter), 48);
        let raised: Vec<_> = std::iter::from_fn(|| admit(&counter)).collect();
        assert_eq!(raised.len(), 48 - 24);
        held.extend(raised);
        counter.room(1);
        assert_eq!(capacity(&counter), 24);
        held.truncate(40);
        counter.room(99);
        assert_eq!(capacity(&counter), 100);
        let raised: Vec<_> = std::iter::from_fn(|| admit(&counter)).collect();
        assert_eq!(raised.len(), 100 - 40, "a raise pays what is owed first");
    }

    #[tokio::test]
    async fn a_watch_is_queued_only_once_a_server_says_how_many_it_allows() {
        let counter = Counter::new(Budgets::default());
        let held: Vec<_> =
            std::iter::from_fn(|| counter.try_admit(Class::Watch, Party::Ui)).collect();
        assert_eq!(
            held.len(),
            24,
            "one on each connection, which any server allows"
        );
        assert_eq!(
            counter.usage().borrow().capacity,
            1000,
            "the bound, not the 24 it admits"
        );
        let told = Arc::new(std::sync::Mutex::new(Vec::new()));
        let waiting = {
            let told = Arc::clone(&told);
            Waiting(Arc::new(move |queued| told.lock().unwrap().push(queued)))
        };
        let waits = counter.clone();
        let waits =
            tokio::spawn(async move { waits.admit(Class::Watch, Party::Ui, Some(&waiting)).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(counter.usage().borrow().watches.queued, 0);
        assert!(told.lock().unwrap().is_empty(), "it is still connecting");

        counter.room(1);
        assert_eq!(counter.usage().borrow().capacity, 24);
        let mut usage = counter.usage();
        let queued = usage.wait_for(|usage| usage.watches.queued == 1);
        tokio::time::timeout(Duration::from_secs(5), queued)
            .await
            .expect("queued once the limit is known")
            .unwrap();
        assert_eq!(*told.lock().unwrap(), [true]);
        counter.room(99);
        let _admitted = waits.await.unwrap();
        assert_eq!(*told.lock().unwrap(), [true, false]);
        drop(held);
    }

    #[test]
    fn the_budgets_are_those_of_the_architecture() {
        let budgets = Budgets::default();
        assert_eq!(
            budgets.api_streams(),
            76,
            "the api connection's, within the 100 the API server allows it"
        );
        assert_eq!(
            (budgets.watches, budgets.others, budgets.sessions),
            (1000, 20, 64)
        );
    }
}
