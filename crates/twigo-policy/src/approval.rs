//! What a person allowed (ARCHITECTURE 6.4): a process that reaches a cluster
//! through the policy proxy, by the approval a request carries as an
//! extension, which the gate reads with its attributes, and the UI, by the
//! writes of a plan they confirmed, which the gate of the plan's clients
//! carries. Only a terminal's process goes through the proxy, so only a
//! terminal's request takes one. An MCP client's gate carries one for a read
//! of Secrets the core makes for it and masks.
//!
//! Only the policy constructs one, through
//! [`Steward::once`](crate::Steward::once),
//! [`Steward::lasting`](crate::Steward::lasting), which decides when a
//! lasting one is offered and what it covers,
//! [`Steward::planned`](crate::Steward::planned) and
//! [`Steward::masked`](crate::Steward::masked). The approval broker in
//! `twigo-core` calls the first two for a request whose ask the person
//! answered or that a grant they gave covers, the command bus the third
//! for a plan the person confirmed, and an agent's reads the last for what
//! they answer masked; anything else that attached one would go around the
//! person, and only the core holds the steward.

use jiff::Timestamp;
use twigo_ipc::RequestClass;

use crate::Attributes;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    context: String,
    scope: Scope,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Scope {
    /// "Once": the request the person saw, by its verb, decoded path,
    /// class and whether it is a dry run; a pod's stream by its `get` or
    /// `create`, which kubectl sends one after the other.
    Exact {
        verb: String,
        path: String,
        class: RequestClass,
        dry_run: bool,
    },
    /// "For 15 minutes": every write and exec until then, but what
    /// [`Attributes::deletes`], which each ask.
    Until(Timestamp),
    /// Every write and exec: of the tools and tests that own the clusters
    /// they reach.
    #[cfg(any(test, feature = "test-util"))]
    Every,
    /// A `get` or `list` of Secrets by its decoded path, which the core
    /// makes for an MCP client and masks before the client sees it.
    Masked { verb: String, path: String },
}

impl Approval {
    /// The person allowed exactly this request.
    pub(crate) fn once(context: &str, attributes: &Attributes) -> Self {
        Self {
            context: context.to_owned(),
            scope: Scope::Exact {
                verb: attributes.verb.clone(),
                path: attributes.path.clone(),
                class: attributes.class,
                dry_run: attributes.dry_run,
            },
        }
    }

    /// The person allowed the process's writes and exec on the context until
    /// `until`, deletes and evictions excepted.
    pub(crate) fn until(context: &str, until: Timestamp) -> Self {
        Self {
            context: context.to_owned(),
            scope: Scope::Until(until),
        }
    }

    /// Every write and exec on `context`.
    #[cfg(any(test, feature = "test-util"))]
    pub(crate) fn every(context: &str) -> Self {
        Self {
            context: context.to_owned(),
            scope: Scope::Every,
        }
    }

    /// The core masks what this read of Secrets answers an MCP client.
    pub(crate) fn masked(context: &str, read: &Attributes) -> Self {
        Self {
            context: context.to_owned(),
            scope: Scope::Masked {
                verb: read.verb.clone(),
                path: read.path.clone(),
            },
        }
    }

    /// Whether it lets a write or exec of `attributes` through on `context`
    /// at `now`, or the read of Secrets it is for.
    pub fn covers(&self, context: &str, attributes: &Attributes, now: Timestamp) -> bool {
        let approvable = matches!(attributes.class, RequestClass::Write | RequestClass::Exec);
        self.context == context
            && match &self.scope {
                Scope::Masked { verb, path } => {
                    attributes.class == RequestClass::SecretRead
                        && matches!(verb.as_str(), "get" | "list")
                        && *verb == attributes.verb
                        && *path == attributes.path
                }
                _ if !approvable => false,
                Scope::Exact {
                    verb,
                    path,
                    class,
                    dry_run,
                } => {
                    let folded = attributes.opens_a_pod_stream()
                        && matches!(verb.as_str(), "get" | "create");
                    (*verb == attributes.verb || folded)
                        && *path == attributes.path
                        && *class == attributes.class
                        && *dry_run == attributes.dry_run
                }
                Scope::Until(until) => now < *until && !attributes.deletes,
                #[cfg(any(test, feature = "test-util"))]
                Scope::Every => true,
            }
    }
}

#[cfg(test)]
mod tests {
    use http::Request;
    use jiff::SignedDuration;

    use super::*;

    const CONFIGMAP: &str = "/api/v1/namespaces/a/configmaps/c";

    #[test]
    fn once_covers_exactly_the_request_it_was_given_for() {
        let now = Timestamp::now();
        let patch = Attributes::request("PATCH", CONFIGMAP);
        let once = Approval::once("c", &patch);
        assert!(once.covers("c", &patch, now));
        let with_a_query =
            Attributes::request("PATCH", &format!("{CONFIGMAP}?fieldManager=kubectl"));
        assert!(
            once.covers("c", &with_a_query, now),
            "the query is no part of what it covers but whether it asks for a dry run"
        );
        let later = now.checked_add(SignedDuration::from_hours(24)).unwrap();
        assert!(once.covers("c", &patch, later));

        for other in [
            Attributes::request("PUT", CONFIGMAP),
            Attributes::request("DELETE", CONFIGMAP),
            Attributes::request("PATCH", "/api/v1/namespaces/a/configmaps/d"),
            Attributes::request("PATCH", "/api/v1/namespaces/a/configmaps/c%2Fd"),
        ] {
            assert!(
                !once.covers("c", &other, now),
                "{} {}",
                other.verb,
                other.path
            );
        }
        assert!(!once.covers("d", &patch, now));
    }

    #[test]
    fn once_for_an_exec_covers_that_exec_and_not_its_other_class() {
        let now = Timestamp::now();
        let exec = Request::post("/api/v1/namespaces/a/pods/p/exec?command=sh")
            .header(http::header::UPGRADE, "SPDY/3.1")
            .body(())
            .unwrap();
        let exec = Attributes::of(&exec);
        let once = Approval::once("c", &exec);
        assert!(once.covers("c", &exec, now));
        let mut other_class = exec.clone();
        other_class.class = RequestClass::Write;
        assert!(!once.covers("c", &other_class, now));
    }

    #[test]
    fn once_for_a_pod_s_stream_covers_its_get_and_its_create_and_nothing_else() {
        let now = Timestamp::now();
        let upgrade = |method: &str, uri: &str, protocol: &'static str| {
            let request = Request::builder()
                .method(method)
                .uri(uri)
                .header(http::header::UPGRADE, protocol)
                .body(())
                .unwrap();
            Attributes::of(&request)
        };
        for stream in ["exec", "attach", "portforward"] {
            let path = format!("/api/v1/namespaces/a/pods/p/{stream}");
            let websocket = upgrade("GET", &path, "websocket");
            let spdy = upgrade("POST", &path, "SPDY/3.1");
            assert!(websocket.opens_a_pod_stream(), "{stream}");
            for (answered, repeat) in [(&websocket, &spdy), (&spdy, &websocket)] {
                let once = Approval::once("c", answered);
                assert_eq!(
                    once.covers("c", repeat, now),
                    repeat.class != RequestClass::Forward,
                    "{stream}: {} after {}",
                    repeat.verb,
                    answered.verb
                );
            }
            let other = upgrade("POST", "/api/v1/namespaces/a/pods/q/exec", "SPDY/3.1");
            let once = Approval::once("c", &websocket);
            assert!(!once.covers("c", &other, now), "{stream}");
        }
        let proxy = "/api/v1/namespaces/a/pods/p/proxy/";
        let get = upgrade("GET", proxy, "websocket");
        let post = upgrade("POST", proxy, "websocket");
        assert!(!get.opens_a_pod_stream());
        let once = Approval::once("c", &get);
        assert!(!once.covers("c", &post, now), "a proxy's");
        let elsewhere = upgrade(
            "GET",
            "/apis/example.com/v1/namespaces/a/pods/p/exec",
            "websocket",
        );
        let created = upgrade(
            "POST",
            "/apis/example.com/v1/namespaces/a/pods/p/exec",
            "SPDY/3.1",
        );
        let once = Approval::once("c", &elsewhere);
        assert!(!once.covers("c", &created, now), "another group's");
    }

    #[test]
    fn a_lasting_one_covers_writes_and_exec_but_deletes_until_its_time() {
        let now = Timestamp::now();
        let until = now.checked_add(SignedDuration::from_mins(15)).unwrap();
        let lasting = Approval::until("c", until);
        let exec = Attributes::action("create", "pods", Some("exec"), Some("a"), Some("p"));
        for covered in [
            Attributes::request("POST", "/api/v1/namespaces/a/configmaps"),
            Attributes::request("PATCH", CONFIGMAP),
            Attributes::request("PUT", CONFIGMAP),
            Attributes::request("PATCH", "/apis/apps/v1/namespaces/a/deployments/d/scale"),
            exec,
        ] {
            assert!(lasting.covers("c", &covered, now), "{}", covered.verb);
            assert!(
                !lasting.covers("c", &covered, until),
                "{} at its end",
                covered.verb
            );
        }
        for delete in [
            Attributes::request("DELETE", CONFIGMAP),
            Attributes::request("DELETE", "/api/v1/namespaces/a/configmaps"),
            Attributes::request("POST", "/api/v1/namespaces/a/pods/p/eviction"),
            Attributes::request("DELETE", "/api/v1/proxy/namespaces/a/pods/p/x"),
        ] {
            assert!(!lasting.covers("c", &delete, now), "{}", delete.verb);
        }
        let write = Attributes::request("PATCH", CONFIGMAP);
        assert!(!lasting.covers("d", &write, now));
    }

    #[test]
    fn no_approval_covers_what_needs_none() {
        let now = Timestamp::now();
        let get = Attributes::request("GET", CONFIGMAP);
        let until = now.checked_add(SignedDuration::from_mins(15)).unwrap();
        assert!(!Approval::once("c", &get).covers("c", &get, now));
        assert!(!Approval::until("c", until).covers("c", &get, now));
    }
}
