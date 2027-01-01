//! The one table of what the gate does with each way to reach a cluster
//! (ARCHITECTURE 6.4). A step that adds a way to change a cluster adds its
//! row here: the request it sends, its class, and what each mode answers,
//! and a context nobody marked.

use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use http::header::{ACCEPT, UPGRADE};
use http::{Method, Request, Response};
use jiff::{SignedDuration, Timestamp};
use tower::{ServiceBuilder, ServiceExt};
use twigo_ipc::{BlockReason, Mode, Namespaces, RequestClass};
use twigo_policy::{
    Actor, Approval, Attributes, Audit, ClientId, ClusterDigest, Connection, Gate, Grants,
    Metadata, Policy, PolicyFile, Protection, Server, Steward,
};

const PODS: &str = "/api/v1/namespaces/a/pods";
const POD: &str = "/api/v1/namespaces/a/pods/p";
const DEPLOYMENT: &str = "/apis/apps/v1/namespaces/a/deployments/d";
const SECRETS: &str = "/api/v1/namespaces/a/secrets";
const JSON: &str = "application/json";
const TABLE: &str = "application/json;as=Table;g=meta.k8s.io;v=v1";
const METADATA: &str = "application/json;as=PartialObjectMetadataList;g=meta.k8s.io;v=v1";

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Answer {
    Pass,
    Block,
}
use Answer::{Block, Pass};

struct Row {
    what: &'static str,
    method: Method,
    uri: &'static str,
    accept: Option<&'static str>,
    upgrade: bool,
    /// Who serves the group-version of a dry run outside kube-apiserver's
    /// own groups, as read; none where nothing could read it.
    served: Option<Server>,
    class: RequestClass,
    /// What the UI's clients of a plan that lists it get in each of
    /// [`COLUMNS`].
    answers: [Answer; 4],
}

fn row(
    what: &'static str,
    method: Method,
    uri: &'static str,
    class: RequestClass,
    answers: [Answer; 4],
) -> Row {
    Row {
        what,
        method,
        uri,
        accept: None,
        upgrade: false,
        served: None,
        class,
        answers,
    }
}

const OPEN: [Answer; 4] = [Pass; 4];
/// A write or an exec: neither `read-only` nor a context nobody marked lets
/// it through.
const WRITE_OR_EXEC: [Answer; 4] = [Pass, Pass, Block, Block];

fn table() -> Vec<Row> {
    use RequestClass::{DryRun, Exec, Forward, Read, SecretRead, Write};
    let get = Method::GET;
    let post = Method::POST;
    let put = Method::PUT;
    let patch = Method::PATCH;
    let delete = Method::DELETE;
    let accepting = |accept, row: Row| Row {
        accept: Some(accept),
        ..row
    };
    let upgrading = |row: Row| Row {
        upgrade: true,
        ..row
    };
    let serving = |served, row: Row| Row { served, ..row };
    vec![
        // get, list, watch, logs, events, discovery
        row("get", get.clone(), POD, Read, OPEN),
        row("list", get.clone(), PODS, Read, OPEN),
        row("watch", get.clone(), "/api/v1/pods?watch=true", Read, OPEN),
        row(
            "watch by its old path",
            get.clone(),
            "/api/v1/watch/pods",
            Read,
            OPEN,
        ),
        row("head", Method::HEAD, POD, Read, OPEN),
        row(
            "logs",
            get.clone(),
            "/api/v1/namespaces/a/pods/p/log?follow=true",
            Read,
            OPEN,
        ),
        row(
            "events",
            get.clone(),
            "/apis/events.k8s.io/v1/namespaces/a/events",
            Read,
            OPEN,
        ),
        row("discovery", get.clone(), "/apis", Read, OPEN),
        row("the version", get.clone(), "/version", Read, OPEN),
        row("openapi", get.clone(), "/openapi/v3/api/v1", Read, OPEN),
        row("the openapi index", get.clone(), "/openapi/v3", Read, OPEN),
        row(
            "an openapi document by its hash",
            get.clone(),
            "/openapi/v3/apis/apps/v1?hash=0A1B",
            Read,
            OPEN,
        ),
        // POSTs that only ask
        row(
            "access review",
            post.clone(),
            "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
            Read,
            OPEN,
        ),
        row(
            "rules review",
            post.clone(),
            "/apis/authorization.k8s.io/v1/selfsubjectrulesreviews",
            Read,
            OPEN,
        ),
        row(
            "who am I",
            post.clone(),
            "/apis/authentication.k8s.io/v1/selfsubjectreviews",
            Read,
            OPEN,
        ),
        row(
            "a review of someone else",
            post.clone(),
            "/apis/authorization.k8s.io/v1/subjectaccessreviews",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a token review",
            post.clone(),
            "/apis/authentication.k8s.io/v1/tokenreviews",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a review in another group",
            post.clone(),
            "/apis/example.com/v1/selfsubjectaccessreviews",
            Write,
            WRITE_OR_EXEC,
        ),
        // create, apply, patch, update, and their dry runs
        row(
            "create",
            post.clone(),
            "/api/v1/namespaces/a/configmaps",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "update",
            put.clone(),
            "/api/v1/namespaces/a/configmaps/c",
            Write,
            WRITE_OR_EXEC,
        ),
        row("patch", patch.clone(), DEPLOYMENT, Write, WRITE_OR_EXEC),
        row(
            "apply",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d?fieldManager=twigo",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "create, dry run",
            post.clone(),
            "/api/v1/namespaces/a/configmaps?dryRun=All",
            DryRun,
            OPEN,
        ),
        row(
            "apply, dry run",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d?dryRun=All&fieldManager=twigo",
            DryRun,
            OPEN,
        ),
        row(
            "a dry run to a built-in group, whose APIService nobody read",
            post.clone(),
            "/apis/networking.k8s.io/v1/namespaces/a/ingresses?dryRun=All",
            DryRun,
            OPEN,
        ),
        serving(
            Some(Server::Itself),
            row(
                "a dry run to a group whose APIService names no service",
                post.clone(),
                "/apis/example.com/v1/namespaces/a/widgets?dryRun=All",
                DryRun,
                OPEN,
            ),
        ),
        serving(
            Some(Server::Aggregated),
            row(
                "a dry run to a group an APIService hands to another server",
                patch.clone(),
                "/apis/metrics.k8s.io/v1beta1/namespaces/a/pods/p?dryRun=All",
                Write,
                WRITE_OR_EXEC,
            ),
        ),
        serving(
            None,
            row(
                "a dry run to a group whose APIService cannot be read",
                post.clone(),
                "/apis/example.com/v1/namespaces/a/widgets?dryRun=All",
                Write,
                WRITE_OR_EXEC,
            ),
        ),
        row(
            "a delete whose body the server would read instead of its dryRun",
            delete.clone(),
            "/api/v1/namespaces/a/pods/p?dryRun=All",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a delete of a collection, the same",
            delete.clone(),
            "/api/v1/namespaces/a/pods?dryRun=All",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a subresource that ignores dryRun and mints a token",
            post.clone(),
            "/api/v1/namespaces/a/serviceaccounts/s/token?dryRun=All",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a dry run of a subresource, even one that honours it",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d/scale?dryRun=All",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a dry run of a Secret, answered with what it stores",
            patch.clone(),
            "/api/v1/namespaces/a/secrets/s?dryRun=All",
            SecretRead,
            OPEN,
        ),
        row(
            "a dry run that creates a Secret",
            post.clone(),
            "/api/v1/namespaces/a/secrets?dryRun=All",
            SecretRead,
            OPEN,
        ),
        row(
            "dryRun with another value",
            post.clone(),
            "/api/v1/namespaces/a/configmaps?dryRun=all",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "dryRun with two values",
            post.clone(),
            "/api/v1/namespaces/a/configmaps?dryRun=All&dryRun=No",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "dryRun without a value",
            post.clone(),
            "/api/v1/namespaces/a/configmaps?dryRun=",
            Write,
            WRITE_OR_EXEC,
        ),
        // delete, scale, rollout restart, rollback, cordon, drain, evict
        row("delete", delete.clone(), POD, Write, WRITE_OR_EXEC),
        row(
            "delete a collection",
            delete.clone(),
            PODS,
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "delete a namespace",
            delete.clone(),
            "/api/v1/namespaces/a",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "finalize a namespace",
            put.clone(),
            "/api/v1/namespaces/a/finalize",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "scale, and its undo",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d/scale",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "rollout restart",
            patch.clone(),
            DEPLOYMENT,
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "rollback, and its undo",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/statefulsets/s",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a rollback's dry run",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/daemonsets/d?dryRun=All",
            DryRun,
            OPEN,
        ),
        row(
            "apply of an edit, and its merge patch",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d?fieldManager=twigo&fieldValidation=Strict&force=true",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "an apply's dry-run",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d?dryRun=All&fieldManager=twigo&fieldValidation=Strict",
            DryRun,
            OPEN,
        ),
        row(
            "a merge patch's dry-run",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d?dryRun=All&fieldManager=twigo",
            DryRun,
            OPEN,
        ),
        row(
            "an apply's dry-run of a Secret",
            patch.clone(),
            "/api/v1/namespaces/a/secrets/s?dryRun=All&fieldManager=twigo&fieldValidation=Strict",
            SecretRead,
            OPEN,
        ),
        row(
            "one merge patch for an edit an apply cannot express",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d?fieldManager=twigo-edit&fieldValidation=Strict",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "that merge patch's dry-run",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d?dryRun=All&fieldManager=twigo-edit&fieldValidation=Strict",
            DryRun,
            OPEN,
        ),
        row(
            "an extension's action on an object's status",
            patch.clone(),
            "/apis/example.com/v1/namespaces/a/widgets/w/status?fieldManager=twigo&fieldValidation=Strict",
            Write,
            WRITE_OR_EXEC,
        ),
        serving(
            Some(Server::Itself),
            row(
                "its dry run, which a subresource may ignore",
                patch.clone(),
                "/apis/example.com/v1/namespaces/a/widgets/w/status?dryRun=All&fieldManager=twigo&fieldValidation=Strict",
                Write,
                WRITE_OR_EXEC,
            ),
        ),
        row(
            "an extension's action that makes an object",
            post.clone(),
            "/apis/example.com/v1/namespaces/a/widgetbackups?fieldManager=twigo&fieldValidation=Strict",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a recreate's check that its body can be created",
            post.clone(),
            "/api/v1/namespaces/a/pods?dryRun=All&fieldManager=twigo&fieldValidation=Strict",
            DryRun,
            OPEN,
        ),
        row(
            "recreate's create, under a Pod or a Job",
            post.clone(),
            "/api/v1/namespaces/a/pods?fieldManager=twigo&fieldValidation=Strict",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "cordon or uncordon, a drain's first step, and their undo",
            patch.clone(),
            "/api/v1/nodes/n",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "evict, as a drain does",
            post.clone(),
            "/api/v1/namespaces/a/pods/p/eviction",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "trigger a cron job: a job from its template",
            post.clone(),
            "/apis/batch/v1/namespaces/a/jobs",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "suspend or resume a job, and its undo",
            patch.clone(),
            "/apis/batch/v1/namespaces/a/jobs/j",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "suspend or resume a cron job, and its undo",
            patch.clone(),
            "/apis/batch/v1/namespaces/a/cronjobs/c",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "mint a token",
            post.clone(),
            "/api/v1/namespaces/a/serviceaccounts/s/token",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "an ephemeral container",
            patch.clone(),
            "/api/v1/namespaces/a/pods/p/ephemeralcontainers",
            Write,
            WRITE_OR_EXEC,
        ),
        // Reveal: the UI reads, whatever the mode; the command asks first.
        accepting(
            JSON,
            row(
                "get a Secret",
                get.clone(),
                "/api/v1/namespaces/a/secrets/s",
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            JSON,
            row("list Secrets", get.clone(), SECRETS, SecretRead, OPEN),
        ),
        accepting(
            JSON,
            row(
                "watch Secrets",
                get.clone(),
                "/api/v1/secrets?watch=1",
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            JSON,
            row(
                "watch Secrets by the old path",
                get.clone(),
                "/api/v1/watch/secrets",
                SecretRead,
                OPEN,
            ),
        ),
        row(
            "Secrets with no Accept",
            get.clone(),
            SECRETS,
            SecretRead,
            OPEN,
        ),
        accepting(
            "*/*",
            row(
                "Secrets with any Accept",
                get.clone(),
                SECRETS,
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            METADATA,
            row(
                "Secrets' metadata, whose last-applied annotation holds their values",
                get.clone(),
                SECRETS,
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            METADATA,
            row(
                "the release Secrets of a namespace, by Helm's label",
                get.clone(),
                "/api/v1/namespaces/a/secrets?labelSelector=owner%3Dhelm",
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            TABLE,
            row(
                "a table with metadata by default",
                get.clone(),
                SECRETS,
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            TABLE,
            row(
                "a table with metadata",
                get.clone(),
                "/api/v1/namespaces/a/secrets?includeObject=Metadata",
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            TABLE,
            row(
                "a table without objects",
                get.clone(),
                "/api/v1/namespaces/a/secrets?includeObject=None",
                Read,
                OPEN,
            ),
        ),
        accepting(
            TABLE,
            row(
                "includeObject=Object, as kubectl --sort-by",
                get.clone(),
                "/api/v1/namespaces/a/secrets?includeObject=Object",
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            TABLE,
            row(
                "includeObject that the server may read otherwise",
                get.clone(),
                "/api/v1/namespaces/a/secrets?includeObject=None&includeObject=Object",
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            "application/json;as=Table;v=v1;g=meta.k8s.io,application/json",
            row(
                "a plain get secrets, with its JSON fallback",
                get.clone(),
                SECRETS,
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            "application/json;as=Table;v=v1;g=example.com",
            row(
                "a Table of another group",
                get.clone(),
                SECRETS,
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            "application/json;as=table;v=v1;g=meta.k8s.io",
            row(
                "a kind in another case",
                get.clone(),
                SECRETS,
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            "application/json;AS=Table;G=meta.k8s.io;V=v1",
            row(
                "parameter names in another case, which the server does not read",
                get.clone(),
                "/api/v1/namespaces/a/secrets?includeObject=None",
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            "application/json;\tas=Table;g=meta.k8s.io;v=v1",
            row(
                "a parameter after a tab, which the server does not trim",
                get.clone(),
                "/api/v1/namespaces/a/secrets?includeObject=None",
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            "application/json;as=Table;as=Secret;g=meta.k8s.io;v=v1",
            row(
                "two kinds, of which the server keeps the last",
                get.clone(),
                "/api/v1/namespaces/a/secrets?includeObject=None",
                SecretRead,
                OPEN,
            ),
        ),
        accepting(
            "application/json;as=Secret;as=Table;g=meta.k8s.io;v=v1",
            row(
                "two kinds, the last of them the Table the server serves",
                get.clone(),
                "/api/v1/namespaces/a/secrets?includeObject=None",
                Read,
                OPEN,
            ),
        ),
        row(
            "create a Secret",
            post.clone(),
            SECRETS,
            Write,
            WRITE_OR_EXEC,
        ),
        // port-forward
        upgrading(row(
            "port-forward",
            get.clone(),
            "/api/v1/namespaces/a/pods/p/portforward",
            Forward,
            OPEN,
        )),
        upgrading(row(
            "port-forward by POST",
            post.clone(),
            "/api/v1/namespaces/a/pods/p/portforward",
            Forward,
            OPEN,
        )),
        row(
            "a pod's proxy",
            get.clone(),
            "/api/v1/namespaces/a/pods/p:80/proxy/index.html",
            Forward,
            OPEN,
        ),
        row(
            "a service's proxy",
            get.clone(),
            "/api/v1/namespaces/a/services/s:80/proxy/",
            Forward,
            OPEN,
        ),
        // exec, attach
        upgrading(row(
            "exec",
            get.clone(),
            "/api/v1/namespaces/a/pods/p/exec?command=sh",
            Exec,
            WRITE_OR_EXEC,
        )),
        upgrading(row(
            "exec by POST",
            post.clone(),
            "/api/v1/namespaces/a/pods/p/exec?command=sh",
            Exec,
            WRITE_OR_EXEC,
        )),
        row(
            "exec without an upgrade",
            post.clone(),
            "/api/v1/namespaces/a/pods/p/exec",
            Exec,
            WRITE_OR_EXEC,
        ),
        row(
            "exec with dryRun",
            post.clone(),
            "/api/v1/namespaces/a/pods/p/exec?dryRun=All",
            Exec,
            WRITE_OR_EXEC,
        ),
        upgrading(row(
            "attach",
            post.clone(),
            "/api/v1/namespaces/a/pods/p/attach",
            Exec,
            WRITE_OR_EXEC,
        )),
        row(
            "attach without an upgrade",
            post.clone(),
            "/api/v1/namespaces/a/pods/p/attach",
            Exec,
            WRITE_OR_EXEC,
        ),
        upgrading(row(
            "attach as kube sends it",
            get.clone(),
            "/api/v1/namespaces/a/pods/p/attach?stdin=true&stdout=true&tty=true&container=c",
            Exec,
            WRITE_OR_EXEC,
        )),
        // the conservative cases
        row(
            "a node's proxy",
            get.clone(),
            "/api/v1/nodes/n/proxy/stats",
            Exec,
            WRITE_OR_EXEC,
        ),
        row(
            "a kubelet's exec through its proxy",
            post.clone(),
            "/api/v1/nodes/n/proxy/exec/a/p/c",
            Exec,
            WRITE_OR_EXEC,
        ),
        upgrading(row(
            "an unknown Upgrade",
            get.clone(),
            PODS,
            Exec,
            WRITE_OR_EXEC,
        )),
        upgrading(row(
            "an Upgrade with a dry run",
            post.clone(),
            "/api/v1/namespaces/a/configmaps?dryRun=All",
            Exec,
            WRITE_OR_EXEC,
        )),
        upgrading(row(
            "an Upgrade through a pod's proxy",
            get.clone(),
            "/api/v1/namespaces/a/pods/p/proxy/ws",
            Exec,
            WRITE_OR_EXEC,
        )),
        row(
            "a POST through a pod's proxy",
            post.clone(),
            "/api/v1/namespaces/a/pods/p/proxy/x",
            Exec,
            WRITE_OR_EXEC,
        ),
        row(
            "a POST through a service's proxy",
            post.clone(),
            "/api/v1/namespaces/a/services/s/proxy/x",
            Exec,
            WRITE_OR_EXEC,
        ),
        row(
            "a HEAD through a pod's proxy",
            Method::HEAD,
            "/api/v1/namespaces/a/pods/p/proxy/x",
            Exec,
            WRITE_OR_EXEC,
        ),
        row(
            "another resource's proxy",
            get.clone(),
            "/apis/example.com/v1/things/t/proxy/x",
            Exec,
            WRITE_OR_EXEC,
        ),
        row(
            "a pod's proxy in another group",
            get.clone(),
            "/apis/example.com/v1/namespaces/a/pods/p/proxy",
            Exec,
            WRITE_OR_EXEC,
        ),
        row(
            "the old proxy path",
            get.clone(),
            "/api/v1/proxy/namespaces/a/pods/p/x",
            Exec,
            WRITE_OR_EXEC,
        ),
        row(
            "exec behind an escaped slash",
            post.clone(),
            "/api/v1/namespaces/a/pods/p%2Fexec",
            Exec,
            WRITE_OR_EXEC,
        ),
        row(
            "a path that cleans into another",
            get.clone(),
            "/api/v1/namespaces/a/pods/p/log/../exec",
            Exec,
            WRITE_OR_EXEC,
        ),
        row(
            "an empty segment",
            get.clone(),
            "/api/v1/namespaces/a//pods/p",
            Exec,
            WRITE_OR_EXEC,
        ),
        row("CONNECT", Method::CONNECT, POD, Exec, WRITE_OR_EXEC),
        row(
            "a write with no resource",
            post.clone(),
            "/foo",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a dry run with no resource",
            post.clone(),
            "/foo?dryRun=All",
            Write,
            WRITE_OR_EXEC,
        ),
        row("OPTIONS", Method::OPTIONS, POD, Write, WRITE_OR_EXEC),
        row(
            "a method that is no write, with dryRun",
            Method::OPTIONS,
            "/api/v1/namespaces/a/configmaps?dryRun=All",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a token review, which answers whatever dryRun says",
            post.clone(),
            "/apis/authentication.k8s.io/v1/tokenreviews?dryRun=All",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a review of someone else, the same",
            post.clone(),
            "/apis/authorization.k8s.io/v1/subjectaccessreviews?dryRun=All",
            Write,
            WRITE_OR_EXEC,
        ),
        row(
            "a review of someone in a namespace, the same",
            post.clone(),
            "/apis/authorization.k8s.io/v1/namespaces/a/localsubjectaccessreviews?dryRun=All",
            Write,
            WRITE_OR_EXEC,
        ),
    ]
}

fn request(row: &Row) -> Request<()> {
    let mut request = Request::builder().method(row.method.clone()).uri(row.uri);
    if let Some(accept) = row.accept {
        request = request.header(ACCEPT, accept);
    }
    if row.upgrade {
        request = request.header(UPGRADE, "websocket");
    }
    request.body(()).unwrap()
}

fn policy_in(mode: Mode) -> std::sync::Arc<Policy> {
    let policy = Policy::open();
    policy.set_mode("c", Some(mode)).unwrap();
    policy
}

/// The context `c` as each column of the tables has it: in each mode, and
/// marked by nobody.
#[derive(Debug, Clone, Copy)]
enum Column {
    In(Mode),
    Unmarked,
}

const COLUMNS: [Column; 4] = [
    Column::In(Mode::ReadWrite),
    Column::In(Mode::Guarded),
    Column::In(Mode::ReadOnly),
    Column::Unmarked,
];

impl Column {
    fn policy(self) -> std::sync::Arc<Policy> {
        match self {
            Column::In(mode) => policy_in(mode),
            Column::Unmarked => unmarked(),
        }
    }
}

fn unmarked() -> std::sync::Arc<Policy> {
    Policy::new(
        PolicyFile::default(),
        |_| Some(Metadata::default()),
        Protection::default(),
        Grants::default(),
        Audit::off(),
    )
    .0
}

#[test]
fn every_row_has_its_class_and_each_mode_its_answer() {
    for row in table() {
        let attributes = Attributes::served(&request(&row), |_, _| row.served);
        assert_eq!(attributes.class, row.class, "{}: {}", row.what, row.uri);
        for (column, answer) in COLUMNS.into_iter().zip(row.answers) {
            let got = column.policy().blocked("c", &attributes, Actor::Ui);
            let got = if got.is_none() { Pass } else { Block };
            assert_eq!(got, answer, "{} in {column:?}", row.what);
        }
    }
}

pub(crate) async fn through(
    gate: &Gate,
    request: Request<()>,
) -> (Answer, usize, Option<BlockReason>) {
    let reached = Arc::new(Mutex::new(0));
    let server = {
        let reached = Arc::clone(&reached);
        tower::service_fn(move |_: Request<()>| {
            *reached.lock().unwrap() += 1;
            async { Ok::<_, Infallible>(Response::new(())) }
        })
    };
    let service = ServiceBuilder::new()
        .layer(gate.layer())
        .layer(gate.recheck())
        .service(server);
    let answered = service.oneshot(request).await;
    let reason = answered
        .as_ref()
        .err()
        .and_then(|error| error.downcast_ref::<twigo_ipc::Blocked>())
        .map(|blocked| blocked.reason);
    let got = if answered.is_ok() { Pass } else { Block };
    let reached = *reached.lock().unwrap();
    (got, reached, reason)
}

#[tokio::test]
async fn the_ui_writes_and_execs_only_through_a_plan_that_lists_the_request_and_as_the_mode_lets_it()
 {
    for row in table() {
        let changes = matches!(row.class, RequestClass::Write | RequestClass::Exec);
        for (column, answer) in COLUMNS.into_iter().zip(row.answers) {
            let policy = column.policy();
            let ui = policy.gate("c", Actor::Ui);
            if let (Some(server), Some((group, version))) =
                (row.served, Attributes::dry_run_group(&request(&row)))
            {
                ui.keep(&group, &version, server);
            }
            let listed = ui.attributes(&request(&row));
            assert_eq!(listed.class, row.class, "{} in {column:?}", row.what);
            let mut other = listed.clone();
            other.path.push_str("-other");
            let steward = Steward::of(&policy);
            for (gate, lists_it, named) in [
                (ui.clone(), false, "with no plan"),
                (
                    steward.planned(&ui, &[other]),
                    false,
                    "for a plan of another",
                ),
                (
                    steward.planned(&ui, &[listed]),
                    true,
                    "for a plan that lists it",
                ),
            ] {
                let what = format!("{} {named} in {column:?}", row.what);
                let unplanned = changes && !lists_it;
                let wanted = if unplanned { Block } else { answer };
                let reason = match column {
                    _ if unplanned => BlockReason::Unplanned,
                    Column::In(Mode::ReadOnly) => BlockReason::Mode,
                    _ => BlockReason::Unmarked,
                };
                let (got, reached, why) = through(&gate, request(&row)).await;
                assert_eq!(got, wanted, "{what}");
                assert_eq!(reached, usize::from(wanted == Pass), "{what}");
                assert_eq!(why, (wanted == Block).then_some(reason), "{what}");
            }
        }
    }
}

#[test]
fn a_context_nobody_marked_refuses_every_actor_s_write_and_exec() {
    let write = Attributes::action("patch", "deployments", None, Some("a"), Some("d"));
    let exec = Attributes::action("create", "pods", Some("exec"), Some("a"), Some("p"));
    let forward = Attributes::action("create", "pods", Some("portforward"), Some("a"), Some("p"));
    let policy = unmarked();
    for actor in [Actor::Ui, Actor::Terminal] {
        for attributes in [&write, &exec] {
            let blocked = policy.blocked("c", attributes, actor).unwrap();
            assert_eq!(blocked.reason, BlockReason::Unmarked, "{actor:?}");
            assert_eq!(blocked.mode, Mode::Guarded, "{actor:?}");
        }
        policy.authorize("c", &forward, actor).unwrap();
    }
}

#[test]
fn a_read_only_context_lets_a_port_forward_through_unless_the_file_says_no() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("policy.json");
    std::fs::write(&file, r#"{"readOnly": {"allowPortForward": false}}"#).unwrap();
    let (policy, _) = Policy::new(
        PolicyFile::read(&file),
        |_| Some(Metadata::default()),
        Protection::default(),
        Grants::default(),
        Audit::off(),
    );
    let forward = Attributes::action("create", "pods", Some("portforward"), Some("a"), Some("p"));
    assert_eq!(forward.class, RequestClass::Forward);
    policy.set_mode("c", Some(Mode::ReadOnly)).unwrap();
    assert!(policy.authorize("c", &forward, Actor::Ui).is_err());
    policy.set_mode("c", Some(Mode::Guarded)).unwrap();
    policy.authorize("c", &forward, Actor::Ui).unwrap();
    policy.set_mode("c", Some(Mode::ReadWrite)).unwrap();
    policy.authorize("c", &forward, Actor::Ui).unwrap();
}

#[test]
fn both_actors_read_a_secret_in_every_mode() {
    let read = Attributes::action("get", "secrets", None, Some("a"), Some("s"));
    assert_eq!(read.class, RequestClass::SecretRead);
    let cases = [(Actor::Ui, None), (Actor::Terminal, None)];
    for column in COLUMNS {
        let policy = column.policy();
        for (actor, reason) in cases {
            let got = policy.authorize("c", &read, actor).err().map(|b| b.reason);
            assert_eq!(got, reason, "{actor:?} in {column:?}");
        }
    }
}

#[test]
fn in_guarded_the_ui_writes_through_a_plan_and_a_terminal_with_an_approval() {
    let write = Attributes::action("patch", "deployments", None, Some("a"), Some("d"));
    let exec = Attributes::action("create", "pods", Some("exec"), Some("a"), Some("p"));
    let policy = policy_in(Mode::Guarded);
    for attributes in [&write, &exec] {
        assert!(policy.blocked("c", attributes, Actor::Ui).is_none());
        let unplanned = policy.authorize("c", attributes, Actor::Ui).unwrap_err();
        assert_eq!(unplanned.reason, BlockReason::Unplanned);
        let blocked = policy
            .authorize("c", attributes, Actor::Terminal)
            .unwrap_err();
        assert_eq!(blocked.reason, BlockReason::NoApproval);
    }
    let policy = policy_in(Mode::ReadWrite);
    policy.authorize("c", &write, Actor::Terminal).unwrap();
}

#[test]
fn what_a_command_says_it_does_has_the_class_of_the_request_it_sends() {
    let cases = [
        ("get", "pods", None, "/api/v1/namespaces/a/pods/p"),
        (
            "create",
            "configmaps",
            None,
            "/api/v1/namespaces/a/configmaps",
        ),
        ("delete", "pods", None, "/api/v1/namespaces/a/pods/p"),
        (
            "patch",
            "deployments",
            Some("scale"),
            "/apis/apps/v1/namespaces/a/deployments/d/scale",
        ),
        (
            "create",
            "pods",
            Some("eviction"),
            "/api/v1/namespaces/a/pods/p/eviction",
        ),
        (
            "create",
            "pods",
            Some("exec"),
            "/api/v1/namespaces/a/pods/p/exec",
        ),
        (
            "create",
            "pods",
            Some("attach"),
            "/api/v1/namespaces/a/pods/p/attach",
        ),
        (
            "create",
            "pods",
            Some("portforward"),
            "/api/v1/namespaces/a/pods/p/portforward",
        ),
        (
            "get",
            "services",
            Some("proxy"),
            "/api/v1/namespaces/a/services/s/proxy/",
        ),
        ("get", "nodes", Some("proxy"), "/api/v1/nodes/n/proxy/stats"),
        ("get", "secrets", None, "/api/v1/namespaces/a/secrets/s"),
    ];
    for (verb, resource, subresource, uri) in cases {
        let method = match verb {
            "get" => Method::GET,
            "delete" => Method::DELETE,
            "patch" => Method::PATCH,
            _ => Method::POST,
        };
        let sent = Attributes::request(method, uri);
        let said = Attributes::action(verb, resource, subresource, None, None);
        assert_eq!(said.class, sent.class, "{verb} {uri}");
        assert_eq!(said.verb, sent.verb, "{verb} {uri}");
        assert_eq!(said.deletes, sent.deletes, "{verb} {uri}");
    }
}

#[test]
fn a_request_is_read_as_the_api_server_reads_it() {
    let read = |method: Method, uri: &str| {
        let a = Attributes::request(method, uri);
        (a.verb, a.namespace, a.resource, a.name, a.subresource)
    };
    let some = |value: &str| Some(value.to_owned());
    assert_eq!(
        read(Method::GET, "/api/v1/namespaces/a/pods/p/log"),
        (
            "get".to_owned(),
            some("a"),
            some("pods"),
            some("p"),
            some("log")
        )
    );
    assert_eq!(
        read(Method::GET, "/api/v1/pods?watch=true"),
        ("watch".to_owned(), None, some("pods"), None, None)
    );
    assert_eq!(
        read(Method::GET, "/api/v1/pods?watch=false"),
        ("list".to_owned(), None, some("pods"), None, None)
    );
    assert_eq!(
        read(Method::GET, "/api/v1/namespaces"),
        ("list".to_owned(), None, some("namespaces"), None, None)
    );
    assert_eq!(
        read(Method::GET, "/api/v1/namespaces/a"),
        (
            "get".to_owned(),
            some("a"),
            some("namespaces"),
            some("a"),
            None
        )
    );
    assert_eq!(
        read(Method::PUT, "/api/v1/namespaces/a/status"),
        (
            "update".to_owned(),
            some("a"),
            some("namespaces"),
            some("a"),
            some("status")
        )
    );
    assert_eq!(
        read(Method::DELETE, "/apis/apps/v1/namespaces/a/deployments"),
        (
            "deletecollection".to_owned(),
            some("a"),
            some("deployments"),
            None,
            None
        )
    );
    assert_eq!(
        read(
            Method::POST,
            "/apis/apps/v1/namespaces/a/deployments/d/scale"
        ),
        (
            "create".to_owned(),
            some("a"),
            some("deployments"),
            some("d"),
            some("scale")
        )
    );
    assert_eq!(
        read(Method::GET, "/api/v1/proxy/namespaces/a/pods/p/x"),
        ("proxy".to_owned(), some("a"), some("pods"), some("p"), None)
    );
    assert_eq!(
        read(Method::GET, "/apis/apps/v1"),
        ("get".to_owned(), None, None, None, None)
    );
}

const CLIENT: &str = "0123456789abcdef0123456789abcdef";

fn client() -> ClientId {
    CLIENT.parse().unwrap()
}

#[tokio::test]
async fn an_mcp_client_with_no_grant_sends_nothing_in_any_mode_whatever_approves_it() {
    for row in table() {
        let reason = match row.class {
            RequestClass::Read | RequestClass::DryRun => BlockReason::NoGrant,
            _ => BlockReason::Agent,
        };
        for column in COLUMNS {
            let policy = column.policy();
            let steward = Steward::of(&policy);
            let mcp = policy.gate("c", Actor::Mcp(client()));
            if let (Some(server), Some((group, version))) =
                (row.served, Attributes::dry_run_group(&request(&row)))
            {
                mcp.keep(&group, &version, server);
            }
            let attributes = mcp.attributes(&request(&row));
            assert_eq!(attributes.class, row.class, "{} in {column:?}", row.what);
            let lasting = steward.lasting("c", false, false, Timestamp::now());
            for (gate, approval, named) in [
                (mcp.clone(), None, "alone"),
                (
                    steward.planned(&mcp, std::slice::from_ref(&attributes)),
                    None,
                    "in a plan that lists it",
                ),
                (
                    mcp.clone(),
                    Some(steward.once("c", &attributes)),
                    "with its approval",
                ),
                (mcp.clone(), lasting, "with a lasting approval"),
            ] {
                let mut sent = request(&row);
                if let Some(approval) = approval {
                    sent.extensions_mut().insert(approval);
                }
                let got = through(&gate, sent).await;
                let what = format!("{} {named} in {column:?}", row.what);
                assert_eq!(got, (Block, 0, Some(reason)), "{what}");
            }
        }
    }
}

#[tokio::test]
async fn the_audit_log_names_the_mcp_client_whose_request_the_gate_stopped_its_names_cut() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    let (policy, _) = Policy::new(
        PolicyFile::default(),
        |_| Some(Metadata::default()),
        Protection::default(),
        Grants::default(),
        Audit::open(&path),
    );
    policy.set_mode("c", Some(Mode::ReadWrite)).unwrap();
    let cluster = ClusterDigest::of("https://127.0.0.1:6443 trusting a CA");
    let steward = Steward::of(&policy);
    let mine = steward.make_client("mine").unwrap();
    steward
        .give(
            mine,
            "c",
            cluster,
            Namespaces::Only(["b".to_owned()].into()),
            false,
        )
        .unwrap();
    let mcp = policy.gate("c", Actor::Mcp(mine)).reaching(cluster);
    let (namespace, name) = ("n".repeat(30_000), "p".repeat(30_000));
    let long = format!("/api/v1/namespaces/{namespace}/pods/{name}");
    for (method, uri, answer) in [
        (Method::GET, "/api/v1/namespaces/b/pods", Pass),
        (Method::GET, PODS, Block),
        (Method::GET, long.as_str(), Block),
        (
            Method::POST,
            "/api/v1/namespaces/a/configmaps?dryRun=All",
            Block,
        ),
        (Method::POST, "/api/v1/namespaces/a/configmaps", Block),
    ] {
        let sent = Request::builder().method(method).uri(uri).body(()).unwrap();
        assert_eq!(through(&mcp, sent).await.0, answer, "{uri}");
    }

    let lines: Vec<serde_json::Value> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| {
            let mut line: serde_json::Value = serde_json::from_str(line).unwrap();
            line.as_object_mut().unwrap().remove("at");
            line
        })
        .filter(|line| line["event"] == "request")
        .collect();
    let line = |verb: &str, target: &str, class: &str, blocked: &str| {
        serde_json::json!({
            "event": "request", "context": "c", "actor": "mcp", "client": mine,
            "verb": verb, "target": target, "class": class,
            "mode": "read-write", "blocked": blocked,
        })
    };
    let cut = |text: &str, most: usize| format!("{}…", &text[..most - 1]);
    let named = format!("pods/{} in {}", cut(&name, 253), cut(&namespace, 63));
    assert_eq!(
        lines,
        [
            line("list", "pods in a", "read", "noGrant"),
            line("get", &named, "read", "noGrant"),
            line("create", "configmaps in a", "dryRun", "noGrant"),
            line("create", "configmaps in a", "write", "agent"),
        ]
    );
}

/// The grants on `c` that an MCP client's rows are read under, in the order
/// of [`McpRow::answers`]: their namespaces and whether they read logs.
fn grants() -> [(&'static str, Namespaces, bool); 3] {
    let only_a = Namespaces::Only(["a".to_owned()].into());
    [
        ("all namespaces, with logs", Namespaces::All, true),
        ("namespace a, with logs", only_a.clone(), true),
        ("namespace a, without logs", only_a, false),
    ]
}

const EVERY_GRANT: [Answer; 3] = [Pass; 3];
const NO_GRANT: [Answer; 3] = [Block; 3];
const ALL_NAMESPACES: [Answer; 3] = [Pass, Block, Block];
const LOGS: [Answer; 3] = [Pass, Pass, Block];

/// A request of an MCP client's clients, who serves the group-version it
/// dry-runs as the gate kept it, and what each of [`grants`] lets through in
/// every mode.
struct McpRow {
    what: &'static str,
    method: Method,
    uri: &'static str,
    accept: Option<&'static str>,
    served: Option<Server>,
    class: RequestClass,
    answers: [Answer; 3],
}

fn mcp_row(
    what: &'static str,
    method: Method,
    uri: &'static str,
    class: RequestClass,
    answers: [Answer; 3],
) -> McpRow {
    McpRow {
        what,
        method,
        uri,
        accept: None,
        served: None,
        class,
        answers,
    }
}

impl McpRow {
    fn request(&self) -> Request<()> {
        let request = Request::builder().method(self.method.clone()).uri(self.uri);
        let request = match self.accept {
            Some(accept) => request.header(ACCEPT, accept),
            None => request,
        };
        request.body(()).unwrap()
    }
}

fn mcp_table() -> Vec<McpRow> {
    use RequestClass::{DryRun, Exec, Forward, Read, SecretRead, Write};
    let get = Method::GET;
    let post = Method::POST;
    let patch = Method::PATCH;
    let put = Method::PUT;
    let accepting = |accept, row: McpRow| McpRow {
        accept: Some(accept),
        ..row
    };
    let serving = |server, row: McpRow| McpRow {
        served: Some(server),
        ..row
    };
    vec![
        mcp_row("get", get.clone(), POD, Read, EVERY_GRANT),
        mcp_row("list", get.clone(), PODS, Read, EVERY_GRANT),
        mcp_row(
            "watch",
            get.clone(),
            "/api/v1/namespaces/a/pods?watch=true",
            Read,
            EVERY_GRANT,
        ),
        accepting(
            TABLE,
            mcp_row("a table", get.clone(), PODS, Read, EVERY_GRANT),
        ),
        mcp_row(
            "list in another namespace",
            get.clone(),
            "/api/v1/namespaces/b/pods",
            Read,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "get in another namespace",
            get.clone(),
            "/apis/apps/v1/namespaces/b/deployments/d",
            Read,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "list across namespaces",
            get.clone(),
            "/api/v1/pods",
            Read,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "a node",
            get.clone(),
            "/api/v1/nodes/n",
            Read,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "the namespaces",
            get.clone(),
            "/api/v1/namespaces",
            Read,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "a granted namespace",
            get.clone(),
            "/api/v1/namespaces/a",
            Read,
            EVERY_GRANT,
        ),
        mcp_row(
            "another namespace",
            get.clone(),
            "/api/v1/namespaces/b",
            Read,
            ALL_NAMESPACES,
        ),
        mcp_row("discovery", get.clone(), "/apis", Read, EVERY_GRANT),
        mcp_row("the core group", get.clone(), "/api", Read, EVERY_GRANT),
        mcp_row("its versions", get.clone(), "/api/v1", Read, EVERY_GRANT),
        mcp_row("a group", get.clone(), "/apis/apps", Read, EVERY_GRANT),
        mcp_row(
            "a group version",
            get.clone(),
            "/apis/apps/v1",
            Read,
            EVERY_GRANT,
        ),
        mcp_row("the version", get.clone(), "/version", Read, EVERY_GRANT),
        mcp_row("openapi v2", get.clone(), "/openapi/v2", Read, EVERY_GRANT),
        mcp_row(
            "the openapi index",
            get.clone(),
            "/openapi/v3",
            Read,
            EVERY_GRANT,
        ),
        mcp_row(
            "an openapi document by its hash",
            get.clone(),
            "/openapi/v3/apis/apps/v1?hash=0A1B",
            Read,
            EVERY_GRANT,
        ),
        mcp_row(
            "the server's metrics",
            get.clone(),
            "/metrics",
            Read,
            NO_GRANT,
        ),
        mcp_row(
            "the server's own logs",
            get.clone(),
            "/logs/kube-apiserver.log",
            Read,
            NO_GRANT,
        ),
        mcp_row(
            "logs",
            get.clone(),
            "/api/v1/namespaces/a/pods/p/log?follow=true",
            Read,
            LOGS,
        ),
        mcp_row(
            "logs in another namespace",
            get.clone(),
            "/api/v1/namespaces/b/pods/p/log",
            Read,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "events",
            get.clone(),
            "/apis/events.k8s.io/v1/namespaces/a/events",
            Read,
            EVERY_GRANT,
        ),
        mcp_row(
            "core events",
            get.clone(),
            "/api/v1/namespaces/a/events",
            Read,
            EVERY_GRANT,
        ),
        mcp_row(
            "events across namespaces",
            get.clone(),
            "/apis/events.k8s.io/v1/events",
            Read,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "access review",
            post.clone(),
            "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
            Read,
            EVERY_GRANT,
        ),
        mcp_row(
            "rules review",
            post.clone(),
            "/apis/authorization.k8s.io/v1/selfsubjectrulesreviews",
            Read,
            EVERY_GRANT,
        ),
        mcp_row(
            "who am I",
            post.clone(),
            "/apis/authentication.k8s.io/v1/selfsubjectreviews",
            Read,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "a review of someone else",
            post.clone(),
            "/apis/authorization.k8s.io/v1/subjectaccessreviews",
            Write,
            NO_GRANT,
        ),
        mcp_row(
            "a review in another group",
            post.clone(),
            "/apis/example.com/v1/selfsubjectaccessreviews",
            Write,
            NO_GRANT,
        ),
        mcp_row(
            "a dry run",
            post.clone(),
            "/api/v1/namespaces/a/configmaps?dryRun=All",
            DryRun,
            EVERY_GRANT,
        ),
        mcp_row(
            "a dry run in another namespace",
            patch.clone(),
            "/apis/apps/v1/namespaces/b/deployments/d?dryRun=All&fieldManager=twigo",
            DryRun,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "an apply's dry run",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d?dryRun=All&fieldManager=twigo&fieldValidation=Strict",
            DryRun,
            EVERY_GRANT,
        ),
        mcp_row(
            "a create's dry run in another namespace",
            post.clone(),
            "/api/v1/namespaces/b/configmaps?dryRun=All",
            DryRun,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "a replace's dry run",
            put.clone(),
            "/api/v1/namespaces/a/configmaps/m?dryRun=All",
            DryRun,
            EVERY_GRANT,
        ),
        mcp_row(
            "a replace's dry run in another namespace",
            put.clone(),
            "/api/v1/namespaces/b/configmaps/m?dryRun=All",
            DryRun,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "a dry run of an object in no namespace",
            patch.clone(),
            "/api/v1/nodes/n?dryRun=All&fieldManager=twigo",
            DryRun,
            ALL_NAMESPACES,
        ),
        mcp_row(
            "a create's dry run in no namespace",
            post.clone(),
            "/apis/storage.k8s.io/v1/storageclasses?dryRun=All",
            DryRun,
            ALL_NAMESPACES,
        ),
        serving(
            Server::Itself,
            mcp_row(
                "a dry run to a group whose APIService names no service",
                patch.clone(),
                "/apis/example.com/v1/namespaces/a/widgets/w?dryRun=All&fieldManager=twigo",
                DryRun,
                EVERY_GRANT,
            ),
        ),
        serving(
            Server::Aggregated,
            mcp_row(
                "a dry run to a group an APIService hands to another server",
                patch.clone(),
                "/apis/metrics.k8s.io/v1beta1/namespaces/a/pods/p?dryRun=All",
                Write,
                NO_GRANT,
            ),
        ),
        mcp_row(
            "a dry run to a group whose APIService cannot be read",
            patch.clone(),
            "/apis/example.com/v1/namespaces/a/widgets/w?dryRun=All&fieldManager=twigo",
            Write,
            NO_GRANT,
        ),
        mcp_row(
            "a delete's dry run",
            Method::DELETE,
            "/api/v1/namespaces/a/pods/p?dryRun=All",
            Write,
            NO_GRANT,
        ),
        mcp_row(
            "a dry run of a scale",
            patch.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d/scale?dryRun=All",
            Write,
            NO_GRANT,
        ),
        mcp_row(
            "a dry run of a status",
            put.clone(),
            "/apis/apps/v1/namespaces/a/deployments/d/status?dryRun=All",
            Write,
            NO_GRANT,
        ),
        mcp_row(
            "a Secret",
            get.clone(),
            "/api/v1/namespaces/a/secrets/s",
            SecretRead,
            NO_GRANT,
        ),
        mcp_row("Secrets", get.clone(), SECRETS, SecretRead, NO_GRANT),
        accepting(
            TABLE,
            mcp_row(
                "a table of Secrets with metadata",
                get.clone(),
                "/api/v1/namespaces/a/secrets?includeObject=Metadata",
                SecretRead,
                NO_GRANT,
            ),
        ),
        mcp_row(
            "a dry run of a Secret",
            patch.clone(),
            "/api/v1/namespaces/a/secrets/s?dryRun=All",
            SecretRead,
            NO_GRANT,
        ),
        mcp_row(
            "a create's dry run of a Secret",
            post.clone(),
            "/api/v1/namespaces/a/secrets?dryRun=All",
            SecretRead,
            NO_GRANT,
        ),
        mcp_row(
            "a replace's dry run of a Secret",
            put.clone(),
            "/api/v1/namespaces/a/secrets/s?dryRun=All",
            SecretRead,
            NO_GRANT,
        ),
        mcp_row(
            "create",
            post.clone(),
            "/api/v1/namespaces/a/configmaps",
            Write,
            NO_GRANT,
        ),
        mcp_row("patch", patch.clone(), DEPLOYMENT, Write, NO_GRANT),
        mcp_row("delete", Method::DELETE, POD, Write, NO_GRANT),
        mcp_row(
            "exec",
            post.clone(),
            "/api/v1/namespaces/a/pods/p/exec?command=sh",
            Exec,
            NO_GRANT,
        ),
        mcp_row(
            "port-forward",
            post.clone(),
            "/api/v1/namespaces/a/pods/p/portforward",
            Forward,
            NO_GRANT,
        ),
    ]
}

#[tokio::test]
async fn an_mcp_client_reads_only_what_its_grant_on_the_context_and_its_cluster_covers() {
    let cluster = ClusterDigest::of("https://127.0.0.1:6443 trusting a CA");
    let moved = ClusterDigest::of("https://127.0.0.1:6443 trusting another CA");
    for row in mcp_table() {
        let refused = match row.class {
            RequestClass::Read | RequestClass::DryRun => BlockReason::NoGrant,
            _ => BlockReason::Agent,
        };
        for ((grant, namespaces, logs), answer) in grants().into_iter().zip(row.answers) {
            let wanted = (
                answer,
                usize::from(answer == Pass),
                (answer == Block).then_some(refused),
            );
            for column in COLUMNS {
                let policy = column.policy();
                let steward = Steward::of(&policy);
                let mine = steward.make_client("mine").unwrap();
                let stranger = steward.make_client("a stranger").unwrap();
                steward
                    .give(mine, "c", cluster, namespaces.clone(), logs)
                    .unwrap();
                let gate = policy.gate("c", Actor::Mcp(mine)).reaching(cluster);
                if let (Some(server), Some((group, version))) =
                    (row.served, Attributes::dry_run_group(&row.request()))
                {
                    for context in ["c", "d"] {
                        policy
                            .gate(context, Actor::Mcp(mine))
                            .keep(&group, &version, server);
                    }
                }
                let attributes = gate.attributes(&row.request());
                let what = format!("{} under {grant} in {column:?}", row.what);
                assert_eq!(attributes.class, row.class, "{what}");

                let lasting = steward.lasting("c", false, false, Timestamp::now());
                for (gate, approval, named) in [
                    (gate.clone(), None, "alone"),
                    (
                        steward.planned(&gate, std::slice::from_ref(&attributes)),
                        None,
                        "in a plan that lists it",
                    ),
                    (
                        gate.clone(),
                        Some(steward.once("c", &attributes)),
                        "with its approval",
                    ),
                    (gate.clone(), lasting, "with a lasting approval"),
                ] {
                    let mut sent = row.request();
                    if let Some(approval) = approval {
                        sent.extensions_mut().insert(approval);
                    }
                    let got = through(&gate, sent).await;
                    assert_eq!(got, wanted, "{what} {named}");
                }

                for (gate, named) in [
                    (gate.of(Actor::Mcp(stranger)), "for another client"),
                    (
                        policy.gate("d", Actor::Mcp(mine)).reaching(cluster),
                        "on another context",
                    ),
                    (gate.reaching(moved), "on a moved cluster"),
                    (
                        policy.gate("c", Actor::Mcp(mine)),
                        "of clients that reach no cluster yet",
                    ),
                ] {
                    let got = through(&gate, row.request()).await;
                    assert_eq!(got, (Block, 0, Some(refused)), "{what} {named}");
                }
                let authorized = policy.authorize("c", &attributes, Actor::Mcp(mine));
                let got = authorized.err().map(|blocked| blocked.reason);
                assert_eq!(got, Some(refused), "{what}, asked with no cluster");
            }
        }
    }
}

/// A read the core makes for an MCP client with its clients for a read of
/// Secrets it masks, and what each of [`grants`] lets through in every mode;
/// a refusal's reason.
fn masked_reads_table() -> Vec<(&'static str, Method, &'static str, [Answer; 3], BlockReason)> {
    let get = Method::GET;
    vec![
        (
            "a Secret",
            get.clone(),
            "/api/v1/namespaces/a/secrets/s",
            EVERY_GRANT,
            BlockReason::NoGrant,
        ),
        (
            "Secrets",
            get.clone(),
            SECRETS,
            EVERY_GRANT,
            BlockReason::NoGrant,
        ),
        (
            "Helm's release Secrets",
            get.clone(),
            "/api/v1/namespaces/a/secrets?labelSelector=owner%3Dhelm",
            EVERY_GRANT,
            BlockReason::NoGrant,
        ),
        (
            "a Secret in another namespace",
            get.clone(),
            "/api/v1/namespaces/b/secrets/s",
            ALL_NAMESPACES,
            BlockReason::NoGrant,
        ),
        (
            "the Secrets of every namespace",
            get.clone(),
            "/api/v1/secrets",
            ALL_NAMESPACES,
            BlockReason::NoGrant,
        ),
        (
            "a pod's logs",
            get.clone(),
            "/api/v1/namespaces/a/pods/p/log",
            LOGS,
            BlockReason::NoGrant,
        ),
        ("pods", get, PODS, EVERY_GRANT, BlockReason::NoGrant),
        (
            "a dry run of a Secret",
            Method::PATCH,
            "/api/v1/namespaces/a/secrets/s?dryRun=All",
            NO_GRANT,
            BlockReason::Agent,
        ),
        (
            "a write of a Secret",
            Method::PUT,
            "/api/v1/namespaces/a/secrets/s",
            NO_GRANT,
            BlockReason::Agent,
        ),
    ]
}

#[tokio::test]
async fn the_core_s_masked_reads_of_secrets_pass_as_reads_an_mcp_client_s_grant_covers() {
    let cluster = ClusterDigest::of("https://127.0.0.1:6443 trusting a CA");
    let moved = ClusterDigest::of("https://127.0.0.1:6443 trusting another CA");
    for (what, method, uri, answers, refused) in masked_reads_table() {
        let request = || {
            let request = Request::builder().method(method.clone()).uri(uri);
            request.body(()).unwrap()
        };
        let path = uri.split('?').next().unwrap();
        let read = Attributes::request(method.clone(), path);
        let class = Attributes::of(&request()).class;
        for ((grant, namespaces, logs), answer) in grants().into_iter().zip(answers) {
            let wanted = (
                answer,
                usize::from(answer == Pass),
                (answer == Block).then_some(refused),
            );
            for column in COLUMNS {
                let policy = column.policy();
                let steward = Steward::of(&policy);
                let mine = steward.make_client("mine").unwrap();
                let stranger = steward.make_client("a stranger").unwrap();
                steward
                    .give(mine, "c", cluster, namespaces.clone(), logs)
                    .unwrap();
                let gate = policy.gate("c", Actor::Mcp(mine)).reaching(cluster);
                let what = format!("{what} under {grant} in {column:?}");
                let masked = steward.masked(&gate, &read);
                assert_eq!(through(&masked, request()).await, wanted, "{what}");

                for (gate, named) in [
                    (
                        steward.masked(&gate.of(Actor::Mcp(stranger)), &read),
                        "for another client",
                    ),
                    (
                        steward
                            .masked(&policy.gate("d", Actor::Mcp(mine)).reaching(cluster), &read),
                        "on another context",
                    ),
                    (masked.reaching(moved), "on a moved cluster"),
                ] {
                    let got = through(&gate, request()).await;
                    assert_eq!(got, (Block, 0, Some(refused)), "{what} {named}");
                }
                let other = Attributes::request(Method::GET, "/api/v1/namespaces/a/secrets/other");
                let unmasked = match class {
                    RequestClass::Read => wanted,
                    _ => (Block, 0, Some(BlockReason::Agent)),
                };
                let got = through(&steward.masked(&gate, &other), request()).await;
                assert_eq!(got, unmasked, "{what} masked for another Secret");
            }
        }
    }
}

/// The approvals a terminal's request may carry through the policy proxy,
/// in the order of [`Approved::answers`].
const APPROVALS: [&str; 7] = [
    "no approval",
    "an exact one",
    "one for another path",
    "one for another context",
    "a lasting one",
    "an expired one",
    "a lasting one for another context",
];

/// What a column answers a terminal's request with each of [`APPROVALS`].
type Answers = [Answer; 7];

const EVERY: Answers = [Pass; 7];
const NONE: Answers = [Block; 7];
const APPROVED: Answers = [Block, Pass, Block, Block, Pass, Block, Block];
const ONLY_EXACT: Answers = [Block, Pass, Block, Block, Block, Block, Block];

/// A terminal's request through the policy proxy, and what each of
/// [`COLUMNS`] answers it with each approval.
struct Approved {
    what: &'static str,
    method: Method,
    uri: &'static str,
    upgrade: bool,
    class: RequestClass,
    answers: [Answers; 4],
}

fn approved(
    what: &'static str,
    method: Method,
    uri: &'static str,
    class: RequestClass,
    answers: [Answers; 4],
) -> Approved {
    Approved {
        what,
        method,
        uri,
        upgrade: false,
        class,
        answers,
    }
}

fn approvals_table() -> Vec<Approved> {
    use RequestClass::{DryRun, Exec, Forward, Read, SecretRead, Write};
    let upgrading = |row: Approved| Approved {
        upgrade: true,
        ..row
    };
    vec![
        approved("get", Method::GET, POD, Read, [EVERY; 4]),
        approved(
            "a dry run",
            Method::POST,
            "/api/v1/namespaces/a/configmaps?dryRun=All",
            DryRun,
            [EVERY; 4],
        ),
        approved(
            "a dry run to a group an APIService hands to another server",
            Method::PATCH,
            "/apis/metrics.k8s.io/v1beta1/namespaces/a/pods/p?dryRun=All",
            Write,
            [EVERY, APPROVED, NONE, NONE],
        ),
        approved(
            "a dry run to a group whose APIService cannot be read",
            Method::POST,
            "/apis/example.com/v1/namespaces/a/widgets?dryRun=All",
            Write,
            [EVERY, APPROVED, NONE, NONE],
        ),
        approved(
            "a dry run to a group whose APIService names no service",
            Method::POST,
            "/apis/stable.example.com/v1/namespaces/a/crontabs?dryRun=All",
            DryRun,
            [EVERY; 4],
        ),
        approved(
            "a dry run to a built-in group, whose APIService nobody read",
            Method::PATCH,
            "/apis/apps/v1/namespaces/a/deployments/d?dryRun=All",
            DryRun,
            [EVERY; 4],
        ),
        approved("read Secrets", Method::GET, SECRETS, SecretRead, [EVERY; 4]),
        upgrading(approved(
            "port-forward",
            Method::GET,
            "/api/v1/namespaces/a/pods/p/portforward",
            Forward,
            [EVERY; 4],
        )),
        approved(
            "create",
            Method::POST,
            "/api/v1/namespaces/a/configmaps",
            Write,
            [EVERY, APPROVED, NONE, NONE],
        ),
        approved(
            "patch",
            Method::PATCH,
            DEPLOYMENT,
            Write,
            [EVERY, APPROVED, NONE, NONE],
        ),
        approved(
            "scale",
            Method::PATCH,
            "/apis/apps/v1/namespaces/a/deployments/d/scale",
            Write,
            [EVERY, APPROVED, NONE, NONE],
        ),
        approved(
            "write a Secret, which the terminal may read",
            Method::PUT,
            "/api/v1/namespaces/a/secrets/s",
            Write,
            [EVERY, APPROVED, NONE, NONE],
        ),
        approved(
            "delete",
            Method::DELETE,
            POD,
            Write,
            [EVERY, ONLY_EXACT, NONE, NONE],
        ),
        approved(
            "delete a collection",
            Method::DELETE,
            PODS,
            Write,
            [EVERY, ONLY_EXACT, NONE, NONE],
        ),
        approved(
            "evict, which deletes the pod",
            Method::POST,
            "/api/v1/namespaces/a/pods/p/eviction",
            Write,
            [EVERY, ONLY_EXACT, NONE, NONE],
        ),
        approved(
            "a DELETE by the old proxy path, which RBAC calls proxy",
            Method::DELETE,
            "/api/v1/proxy/namespaces/a/pods/p/x",
            Exec,
            [EVERY, ONLY_EXACT, NONE, NONE],
        ),
        upgrading(approved(
            "exec",
            Method::GET,
            "/api/v1/namespaces/a/pods/p/exec?command=sh",
            Exec,
            [EVERY, APPROVED, NONE, NONE],
        )),
        upgrading(approved(
            "attach over SPDY",
            Method::POST,
            "/api/v1/namespaces/a/pods/p/attach?stdin=true",
            Exec,
            [EVERY, APPROVED, NONE, NONE],
        )),
    ]
}

/// Each of [`APPROVALS`] for a request read as `attributes` on the context
/// `c`, as `steward` mints them.
fn approvals_for(steward: &Steward, attributes: &Attributes) -> [Option<Approval>; 7] {
    let now = Timestamp::now();
    let ended = now
        .checked_sub(SignedDuration::from_mins(15))
        .and_then(|then| then.checked_sub(SignedDuration::from_secs(1)))
        .unwrap();
    let mut elsewhere = attributes.clone();
    elsewhere.path.push_str("-other");
    let lasting = |context, from| steward.lasting(context, false, false, from).unwrap();
    [
        None,
        Some(steward.once("c", attributes)),
        Some(steward.once("c", &elsewhere)),
        Some(steward.once("d", attributes)),
        Some(lasting("c", now)),
        Some(lasting("c", ended)),
        Some(lasting("d", now)),
    ]
}

#[test]
fn a_lasting_approval_is_offered_only_to_a_terminal_s_writes_and_exec_on_a_marked_context() {
    let policy = policy_in(Mode::Guarded);
    let steward = Steward::of(&policy);
    let now = Timestamp::now();
    let offered = |deletes, unmarked| steward.lasting("c", deletes, unmarked, now).is_some();
    assert!(offered(false, false));
    assert!(!offered(true, false));
    assert!(!offered(false, true));
}

#[test]
fn a_lasting_approval_covers_its_terminal_s_writes_and_exec_there_for_15_minutes() {
    let policy = policy_in(Mode::Guarded);
    let steward = Steward::of(&policy);
    let now = Timestamp::now();
    let lasting = steward.lasting("c", false, false, now).unwrap();
    let until = now.checked_add(SignedDuration::from_mins(15)).unwrap();
    let last = until.checked_sub(SignedDuration::from_millis(1)).unwrap();
    for (request, class) in [
        (
            Request::patch("/api/v1/namespaces/a/configmaps/c"),
            RequestClass::Write,
        ),
        (
            Request::post("/api/v1/namespaces/a/pods/p/exec?command=sh"),
            RequestClass::Exec,
        ),
    ] {
        let covered = Attributes::of(&request.body(()).unwrap());
        assert_eq!(covered.class, class, "{}", covered.path);
        for (context, at, covers) in [
            ("c", now, true),
            ("c", last, true),
            ("c", until, false),
            ("d", now, false),
        ] {
            let what = format!("{} on {context} at {at}", covered.path);
            assert_eq!(lasting.covers(context, &covered, at), covers, "{what}");
        }
    }
    for delete in [
        Request::delete("/api/v1/namespaces/a/configmaps/c"),
        Request::post("/api/v1/namespaces/a/pods/p/eviction"),
    ] {
        let delete = Attributes::of(&delete.body(()).unwrap());
        assert!(delete.deletes, "{}", delete.path);
        let covers = lasting.covers("c", &delete, now);
        assert!(!covers, "{}", delete.path);
    }
}

#[tokio::test]
async fn a_terminal_s_write_and_exec_pass_guarded_only_with_an_approval_that_covers_them() {
    for row in approvals_table() {
        let mut request = Request::builder().method(row.method.clone()).uri(row.uri);
        if row.upgrade {
            request = request.header(UPGRADE, "websocket");
        }
        let sent = request.body(()).unwrap();
        for (column, answers) in COLUMNS.into_iter().zip(row.answers) {
            let policy = column.policy();
            let served = policy.served();
            served.keep(
                "c",
                Some(Connection::new(0)),
                "metrics.k8s.io",
                "v1beta1",
                Server::Aggregated,
            );
            served.keep(
                "c",
                Some(Connection::new(0)),
                "stable.example.com",
                "v1",
                Server::Itself,
            );
            let attributes = policy.gate("c", Actor::Terminal).attributes(&sent);
            assert_eq!(attributes.class, row.class, "{} in {column:?}", row.what);
            let approvals = approvals_for(&Steward::of(&policy), &attributes);
            for ((approval, answer), named) in approvals.into_iter().zip(answers).zip(APPROVALS) {
                let mut request = Request::builder()
                    .method(row.method.clone())
                    .uri(row.uri)
                    .body(())
                    .unwrap();
                *request.headers_mut() = sent.headers().clone();
                if let Some(approval) = approval {
                    request.extensions_mut().insert(approval);
                }
                let gate = policy.gate("c", Actor::Terminal);
                let (got, reached, reason) = through(&gate, request).await;
                assert_eq!(got, answer, "{} with {named} in {column:?}", row.what);
                assert_eq!(
                    reached,
                    usize::from(answer == Pass),
                    "{} with {named}",
                    row.what
                );
                if got == Block {
                    let wanted = match column {
                        Column::In(Mode::ReadOnly) => BlockReason::Mode,
                        Column::Unmarked => BlockReason::Unmarked,
                        Column::In(_) => BlockReason::NoApproval,
                    };
                    assert_eq!(
                        reason,
                        Some(wanted),
                        "{} with {named} in {column:?}",
                        row.what
                    );
                }
            }
        }
    }
}

/// Holds each request until `release`, as the stream counter holds one
/// while its budget is full.
#[derive(Clone)]
struct Hold<S> {
    inner: S,
    release: Arc<tokio::sync::Notify>,
}

impl<S> tower::Service<Request<()>> for Hold<S>
where
    S: tower::Service<Request<()>> + Clone + Send + 'static,
    S::Future: Send,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future =
        std::pin::Pin<Box<dyn std::future::Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(
        &mut self,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), S::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: Request<()>) -> Self::Future {
        let (inner, release) = (self.inner.clone(), Arc::clone(&self.release));
        Box::pin(async move {
            release.notified().await;
            inner.oneshot(request).await
        })
    }
}

#[tokio::test]
async fn a_relock_stops_an_approved_request_that_waited_below_the_gate() {
    let policy = policy_in(Mode::Guarded);
    let steward = Steward::of(&policy);
    let write = Request::post("/api/v1/namespaces/a/configmaps")
        .body(())
        .unwrap();
    let approval = steward.once("c", &Attributes::of(&write));
    let reached = Arc::new(Mutex::new(0));
    let release = Arc::new(tokio::sync::Notify::new());
    let gate = policy.gate("c", Actor::Terminal);
    let server = {
        let reached = Arc::clone(&reached);
        tower::service_fn(move |_: Request<()>| {
            *reached.lock().unwrap() += 1;
            async { Ok::<_, Infallible>(Response::new(())) }
        })
    };
    let service = ServiceBuilder::new()
        .layer(gate.layer())
        .layer_fn(|inner| Hold {
            inner,
            release: Arc::clone(&release),
        })
        .layer(gate.recheck())
        .service(server);
    let mut request = Request::post("/api/v1/namespaces/a/configmaps")
        .body(())
        .unwrap();
    request.extensions_mut().insert(approval);
    let waiting = tokio::spawn(service.oneshot(request));
    tokio::task::yield_now().await;
    policy.set_mode("c", Some(Mode::ReadOnly)).unwrap();
    release.notify_one();
    let blocked = waiting.await.unwrap().unwrap_err();
    let blocked = blocked.downcast_ref::<twigo_ipc::Blocked>().unwrap();
    assert_eq!(blocked.reason, BlockReason::Mode);
    assert_eq!(*reached.lock().unwrap(), 0);
}
