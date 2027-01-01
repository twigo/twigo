//! What the command bus plans (ARCHITECTURE 5.1, 6.4): each action finds
//! what it acts on, says what it will do and what it risks, and holds its
//! run.

mod apply;
mod cordon;
mod debug;
mod delete;
mod dependents;
mod drain;
mod extension;
mod grant;
mod protection;
mod restart;
mod reveal;
pub(crate) mod rollback;
mod rollout;
mod scale;
mod shell;
mod start_over;
mod suspend;
mod trigger;
pub(crate) mod undo;

use std::collections::HashSet;

pub(crate) use apply::{
    Failed, Live, Prepared, Preview, Previewing, apply, dry_run_edit, dry_run_probe, preview,
    previewing, send, sides, unsure_server,
};
pub(crate) use cordon::cordon;
pub(crate) use debug::{debug, debug_containers};
pub(crate) use delete::delete;
pub(crate) use drain::drain;
pub(crate) use extension::{extension, form};
use futures::future::join_all;
pub(crate) use grant::grant;
use http::Method;
use http::header::CONTENT_TYPE;
pub(crate) use protection::{protection, refused};
pub(crate) use restart::restart;
pub(crate) use reveal::{reveal, reveal_helm};
pub(crate) use scale::scale;
use serde_json::Value;
pub(crate) use shell::{containers, shell};
pub(crate) use start_over::{start_over, start_over_refused};
pub(crate) use suspend::suspend;
pub(crate) use trigger::trigger;
use twigo_cache::hub::Subscription;
use twigo_cache::table::Row;
use twigo_extension::shown_json;
use twigo_ipc::{ErrorCode, Gvr, IpcError, ObjectRef, ResourceRef};
use twigo_kinds::Resource;
use twigo_kube::client::{Clients, Cluster};
use twigo_kube::errors::Class;
use twigo_policy::Attributes;
pub(crate) use undo::undo;

use crate::Core;
use crate::bus::Finished;

pub(crate) const MERGE_PATCH: &str = "application/merge-patch+json";
pub(crate) const STRATEGIC_MERGE_PATCH: &str = "application/strategic-merge-patch+json";

/// How many times a write tied to what it read reads again after losing to
/// another write, before it gives up.
pub(crate) const ATTEMPTS: usize = 5;

/// An object a plan acts on, from what the webview named.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub context: String,
    pub resource: Resource,
    /// None for a cluster-scoped object.
    pub namespace: Option<String>,
    pub name: String,
    pub path: String,
}

impl Target {
    /// Refused where a name can be no path segment, or a namespaced
    /// resource names no namespace.
    pub(crate) fn of(core: &Core, space: &str, target: ResourceRef) -> Result<Self, IpcError> {
        Self::in_ref(core.context(space)?, target)
    }

    /// The targets of an action, `verb` in its refusals, on several objects,
    /// each once: at least one, all of one resource.
    pub(crate) fn several(
        core: &Core,
        space: &str,
        targets: Vec<ResourceRef>,
        verb: &str,
    ) -> Result<Vec<Self>, IpcError> {
        let Some(first) = targets.first() else {
            return Err(IpcError::new(
                ErrorCode::ActionNoTarget,
                format!("nothing to {verb}"),
            ));
        };
        if targets
            .iter()
            .any(|target| target.gvr != first.gvr || target.namespaced != first.namespaced)
        {
            return Err(IpcError::new(
                ErrorCode::ActionMixedTargets,
                format!("a {verb} of several objects takes them from one resource"),
            ));
        }
        let mut names = HashSet::new();
        let mut each = targets
            .into_iter()
            .map(|target| Self::of(core, space, target))
            .collect::<Result<Vec<_>, _>>()?;
        each.retain(|target| names.insert((target.namespace.clone(), target.name.clone())));
        Ok(each)
    }

    /// [`Target::of`] for a context already read.
    pub(crate) fn in_ref(context: String, target: ResourceRef) -> Result<Self, IpcError> {
        let resource = Resource::new(target.gvr, target.namespaced);
        Self::in_context(context, resource, target.namespace, target.name)
    }

    pub(crate) fn in_context(
        context: String,
        resource: Resource,
        namespace: Option<String>,
        name: String,
    ) -> Result<Self, IpcError> {
        let namespace = namespace.filter(|_| resource.namespaced);
        let path = resource.object_path(namespace.as_deref(), &name)?;
        Ok(Self {
            context,
            resource,
            namespace,
            name,
            path,
        })
    }

    /// The object as the webview named it.
    pub(crate) fn reference(&self) -> ResourceRef {
        let Resource {
            group,
            version,
            resource,
            namespaced,
        } = self.resource.clone();
        ResourceRef {
            gvr: Gvr {
                group,
                version,
                resource,
            },
            namespaced,
            namespace: self.namespace.clone(),
            name: self.name.clone(),
        }
    }

    /// Whether it is of `group`'s `resources`.
    pub(crate) fn is(&self, group: &str, resources: &[&str]) -> bool {
        self.resource.group == group && resources.contains(&self.resource.resource.as_str())
    }

    pub(crate) fn is_secret(&self) -> bool {
        self.is("", &["secrets"])
    }

    /// ` in default`, or nothing for a cluster-scoped object.
    pub(crate) fn place(&self) -> String {
        self.namespace
            .as_deref()
            .map(|namespace| format!(" in {namespace}"))
            .unwrap_or_default()
    }

    /// `kubectl --context <context> <words> [-n <namespace>]`.
    pub(crate) fn kubectl(&self, words: &[&str]) -> Result<String, IpcError> {
        let mut line = vec!["kubectl", "--context", &self.context];
        line.extend_from_slice(words);
        if let Some(namespace) = &self.namespace {
            line.extend(["-n", namespace]);
        }
        shell_line(&line)
    }

    /// What the gate reads of a request of `method` to its path, or to one
    /// of its subresources.
    pub(crate) fn attributes(&self, method: Method, subresource: Option<&str>) -> Attributes {
        Attributes::request(method, &self.subpath(subresource))
    }

    pub(crate) fn subpath(&self, subresource: Option<&str>) -> String {
        match subresource {
            Some(subresource) => format!("{}/{subresource}", self.path),
            None => self.path.clone(),
        }
    }
}

/// [`within`] the namespaces of `targets`.
pub(crate) fn place(targets: &[Target]) -> String {
    within(
        targets
            .iter()
            .filter_map(|target| target.namespace.as_deref()),
    )
}

/// ` in default`, ` in 3 namespaces`, or nothing where there is none, as for
/// cluster-scoped objects.
pub(crate) fn within<'a>(namespaces: impl Iterator<Item = &'a str>) -> String {
    let mut namespaces: Vec<&str> = namespaces.collect();
    namespaces.sort_unstable();
    namespaces.dedup();
    match namespaces[..] {
        [] => String::new(),
        [only] => format!(" in {only}"),
        _ => format!(" in {} namespaces", namespaces.len()),
    }
}

/// What a read of an object found.
pub(crate) enum Found<T = Value> {
    Object(T),
    /// The server's `404`, as the error it answers with.
    Missing(IpcError),
}

/// The object at `path`, as JSON, or the server's `404`, which a read of an
/// object that may be gone tells from a failure.
pub(crate) async fn find(clients: &Clients, path: &str) -> Result<Found, IpcError> {
    Ok(match find_text(clients, path).await? {
        Found::Object(text) => Found::Object(decoded(&text)?),
        Found::Missing(error) => Found::Missing(error),
    })
}

/// The object a read's `text` holds.
pub(crate) fn decoded(text: &str) -> Result<Value, IpcError> {
    serde_json::from_str(text)
        .map_err(|error| twigo_kube::errors::request(&kube::Error::SerdeError(error)))
}

/// [`find`] with the object as the server's text, for a caller that parses
/// it elsewhere; `internal.request` where `path` makes no request, as one
/// past a URI's limit.
pub(crate) async fn find_text(clients: &Clients, path: &str) -> Result<Found<String>, IpcError> {
    let request = http::Request::get(path)
        .body(Vec::new())
        .map_err(|error| twigo_kube::errors::request(&kube::Error::HttpError(error)))?;
    match clients.api.request_text(request).await {
        Ok(text) => Ok(Found::Object(text)),
        Err(error) => {
            let refused = twigo_kube::errors::request(&error);
            match twigo_kube::errors::classify(&error) {
                Class::NotFound => Ok(Found::Missing(refused)),
                _ => Err(refused),
            }
        }
    }
}

/// The object at `path`, as JSON, which must be there.
pub(crate) async fn get(clients: &Clients, path: &str) -> Result<Value, IpcError> {
    match find(clients, path).await? {
        Found::Object(object) => Ok(object),
        Found::Missing(error) => Err(error),
    }
}

/// Which of several objects are there.
pub(crate) struct Present {
    pub targets: Vec<Target>,
    /// Those of `targets`, in their order.
    pub objects: Vec<Value>,
    /// The others.
    pub gone: Vec<Target>,
}

/// Reads each of `targets`, and refuses with the server's `404` where none is
/// there.
pub(crate) async fn present(clients: &Clients, targets: Vec<Target>) -> Result<Present, IpcError> {
    let read = join_all(targets.iter().map(|target| find(clients, &target.path))).await;
    let mut present = Present {
        targets: Vec::new(),
        objects: Vec::new(),
        gone: Vec::new(),
    };
    let mut missing = None;
    for (target, read) in targets.into_iter().zip(read) {
        match read? {
            Found::Object(object) => {
                present.targets.push(target);
                present.objects.push(object);
            }
            Found::Missing(error) => {
                present.gone.push(target);
                missing.get_or_insert(error);
            }
        }
    }
    match missing {
        Some(error) if present.targets.is_empty() => Err(error),
        _ => Ok(present),
    }
}

/// How a plan says that these objects are not there any more.
pub(crate) fn gone_already(gone: &[Target]) -> Option<String> {
    let names: Vec<&str> = gone.iter().map(|target| target.name.as_str()).collect();
    (!gone.is_empty()).then(|| format!("Gone already, so not in this: {}.", names.join(", ")))
}

/// Waits after the try `attempt` of a write that lost to another, longer
/// each time, so a busy object's status settles before the next; nothing
/// after the last.
pub(crate) async fn lost(attempt: usize) {
    if attempt + 1 < ATTEMPTS {
        tokio::time::sleep(std::time::Duration::from_millis(50 << attempt)).await;
    }
}

/// What a run's check of the object it just read decides.
pub(crate) enum Check<T, E = Finished> {
    /// Write as of that read, keeping what the check read beside it.
    Write(T),
    /// End without writing, as it says.
    End(E),
}

/// How a write as of a read went.
pub(crate) enum AsOf<T, E = Finished> {
    /// The server's answer to the write, and what the check kept.
    Written {
        answer: Value,
        kept: T,
    },
    Ended(E),
}

/// Reads the object at `read`, which `check` refuses, ends the run on or
/// lets through, and sends `patch` to `patched` as of that read: with its
/// resourceVersion, so a write in between makes it fail with a `409`
/// instead of being lost to it. A write that lost reads again, up to
/// [`ATTEMPTS`] times, before the run gives up with `changing`.
pub(crate) async fn write_as_of<T, E, Checked>(
    clients: &Clients,
    read: &str,
    patched: &str,
    content_type: &str,
    patch: &Value,
    mut check: impl FnMut(Value) -> Checked,
    changing: IpcError,
) -> Result<AsOf<T, E>, IpcError>
where
    Checked: Future<Output = Result<Check<T, E>, IpcError>>,
{
    let mut patch = patch.clone();
    for attempt in 0..ATTEMPTS {
        let object = get(clients, read).await?;
        patch["metadata"]["resourceVersion"] = object["metadata"]["resourceVersion"].clone();
        let kept = match check(object).await? {
            Check::Write(kept) => kept,
            Check::End(finished) => return Ok(AsOf::Ended(finished)),
        };
        match clients
            .api
            .request::<Value>(write(Method::PATCH, patched, content_type, &patch))
            .await
        {
            Ok(answer) => return Ok(AsOf::Written { answer, kept }),
            Err(kube::Error::Api(status)) if status.code == 409 => lost(attempt).await,
            Err(error) => return Err(twigo_kube::errors::request(&error)),
        }
    }
    Err(changing)
}

/// The uid that a plan holds its object to.
pub(crate) fn uid(object: &Value, name: &str) -> Result<String, IpcError> {
    let uid = object["metadata"]["uid"].as_str().map(str::to_owned);
    uid.ok_or_else(|| IpcError::new(ErrorCode::AnswerUndecodable, format!("{name} has no uid")))
}

/// Refuses a run whose read found another object than its plan's: one of
/// the same name made since, whose state the plan never showed.
pub(crate) fn same(object: &Value, uid: &str, what: &str, sent: &str) -> Result<(), IpcError> {
    if object["metadata"]["uid"].as_str() == Some(uid) {
        return Ok(());
    }
    Err(IpcError::new(
        ErrorCode::ActionObjectChanged,
        format!(
            "{} was replaced since Twigo asked, so it {sent}",
            sentence(what)
        ),
    ))
}

/// A request that sends `body` as `content_type`.
pub(crate) fn write(
    method: Method,
    path: &str,
    content_type: &str,
    body: &Value,
) -> http::Request<Vec<u8>> {
    http::Request::builder()
        .method(method)
        .uri(path)
        .header(CONTENT_TYPE, content_type)
        .body(serde_json::to_vec(body).expect("JSON serializes"))
        .expect("an object's path makes a request")
}

/// An object as a plan lists it.
pub(crate) fn object_ref(object: &Value) -> ObjectRef {
    let api_version = object["apiVersion"].as_str().unwrap_or_default();
    let (group, version) = api_version.rsplit_once('/').unwrap_or(("", api_version));
    let metadata = &object["metadata"];
    ObjectRef {
        group: group.to_owned(),
        version: version.to_owned(),
        kind: object["kind"].as_str().unwrap_or_default().to_owned(),
        namespace: metadata["namespace"].as_str().map(str::to_owned),
        name: metadata["name"].as_str().unwrap_or_default().to_owned(),
    }
}

/// A kind as a sentence names it: `pod`, `stateful set`, `API service`.
pub(crate) fn kind_words(kind: &str) -> String {
    let chars: Vec<char> = kind.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    for (index, &c) in chars.iter().enumerate() {
        let starts = index > 0
            && c.is_uppercase()
            && (chars[index - 1].is_lowercase()
                || chars.get(index + 1).is_some_and(|next| next.is_lowercase()));
        if starts && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        word.push(c);
    }
    words.push(word);
    words
        .into_iter()
        .map(|word| {
            let acronym = word.chars().count() > 1 && word.chars().all(|c| !c.is_lowercase());
            if acronym { word } else { word.to_lowercase() }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// How many of the objects `uids` names a whole list still holds, or `None`
/// once it no longer reads all of where they are: `cluster`, which its
/// context may name no more.
pub(crate) fn left(
    followed: &Subscription<Row>,
    cluster: &Cluster,
    uids: &HashSet<String>,
) -> Option<usize> {
    // First, since a list that starts over stops being whole before its rows go.
    let rows = followed.items();
    followed.listed_in(cluster).then(|| {
        rows.iter()
            .filter(|row| {
                row.meta
                    .uid
                    .as_deref()
                    .is_some_and(|uid| uids.contains(uid))
            })
            .count()
    })
}

/// `count` of a kind's words, as a sentence counts them: `1 pod`, `3 network
/// policies`, `2 endpoints`.
pub(crate) fn counted(count: usize, words: &str) -> String {
    if count == 1 {
        format!("1 {words}")
    } else {
        format!("{count} {}", plural(words))
    }
}

/// A kind's words for more than one: `pods`, `network policies`.
pub(crate) fn plural(words: &str) -> String {
    if words.ends_with("ss") || words.ends_with('x') || words.ends_with("ch") {
        format!("{words}es")
    } else if words.ends_with('s') {
        words.to_owned()
    } else if let Some(stem) = words.strip_suffix('y')
        && !stem.ends_with(['a', 'e', 'o', 'u'])
    {
        format!("{stem}ies")
    } else {
        format!("{words}s")
    }
}

/// `text` with its first letter in capitals, to start a sentence.
pub(crate) fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// Five characters that make a generated name its own, as apimachinery's
/// `rand.String` picks them: no vowels, nor what reads as one.
pub(crate) fn suffix() -> String {
    const PICKED: &[u8] = b"bcdfghjklmnpqrstvwxz2456789";
    (0..5)
        .map(|_| char::from(PICKED[fastrand::usize(..PICKED.len())]))
        .collect()
}

/// `kubectl`, a line that reads its object at `-f -`, given `body` there.
pub(crate) fn piped(body: &Value, kubectl: &str) -> Result<String, IpcError> {
    let printf = shell_line(&["printf", "%s", &shown_json(body)])?;
    Ok(format!("{printf} | {kubectl}"))
}

/// A command line, each word quoted as a POSIX shell reads it.
pub(crate) fn shell_line(words: &[&str]) -> Result<String, IpcError> {
    shlex::try_join(words.iter().copied()).map_err(|error| {
        IpcError::new(
            ErrorCode::ActionUnquotable,
            format!("no shell can take these words: {error}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use twigo_kube::client::Budgets;

    use super::*;
    use crate::testing::Script;

    fn status(code: u16, reason: &str, message: &str) -> (u16, String) {
        let status = serde_json::json!({
            "kind": "Status",
            "apiVersion": "v1",
            "status": "Failure",
            "reason": reason,
            "code": code,
            "message": message,
        });
        (code, status.to_string())
    }

    #[tokio::test]
    async fn a_404_is_a_missing_object_with_the_servers_words_and_any_other_refusal_fails() {
        let script = Script::new(|line, _| match line {
            "GET /api/v1/namespaces/a/pods/here" => (200, r#"{"kind":"Pod"}"#.to_owned()),
            "GET /api/v1/namespaces/a/pods/gone" => {
                status(404, "NotFound", "pods \"gone\" not found")
            }
            _ => status(403, "Forbidden", "pods \"hidden\" is forbidden"),
        });
        let clients = Clients::over(script.pipe(), Budgets::default());
        let path = |name: &str| format!("/api/v1/namespaces/a/pods/{name}");

        assert!(matches!(
            find(&clients, &path("here")).await,
            Ok(Found::Object(object)) if object["kind"] == "Pod"
        ));
        let Ok(Found::Missing(gone)) = find(&clients, &path("gone")).await else {
            panic!("a 404 is a missing object");
        };
        assert_eq!(gone.code, ErrorCode::ServerNotFound);
        assert_eq!(gone.message, "pods \"gone\" not found");
        let refused = find(&clients, &path("hidden")).await.err();
        assert_eq!(
            refused.map(|error| error.code),
            Some(ErrorCode::ServerForbidden)
        );

        let required = get(&clients, &path("gone")).await.unwrap_err();
        assert_eq!(required.code, gone.code);
        assert_eq!(required.message, gone.message);
        assert_eq!(required.server, gone.server);
    }

    #[test]
    fn a_kind_reads_as_words_and_keeps_its_acronyms() {
        for (kind, words) in [
            ("Pod", "pod"),
            ("StatefulSet", "stateful set"),
            ("PersistentVolumeClaim", "persistent volume claim"),
            ("APIService", "API service"),
            ("CSIDriver", "CSI driver"),
            ("IPAddress", "IP address"),
            ("Ec2NodeClass", "ec2 node class"),
        ] {
            assert_eq!(kind_words(kind), words, "{kind}");
        }
    }

    #[test]
    fn a_count_of_a_kind_reads_as_english_counts_it() {
        for (count, words, counted_words) in [
            (1, "pod", "1 pod"),
            (3, "pod", "3 pods"),
            (2, "network policy", "2 network policies"),
            (2, "gateway", "2 gateways"),
            (2, "ingress", "2 ingresses"),
            (2, "storage class", "2 storage classes"),
            (2, "endpoints", "2 endpoints"),
            (2, "API service", "2 API services"),
        ] {
            assert_eq!(counted(count, words), counted_words);
        }
    }

    #[test]
    fn a_kubectl_line_quotes_only_what_a_shell_would_split() {
        assert_eq!(
            shell_line(&["kubectl", "--context", "kind-a", "delete", "pods", "web-1"]).unwrap(),
            "kubectl --context kind-a delete pods web-1"
        );
        assert_eq!(
            shell_line(&[
                "kubectl",
                "--context",
                "my cluster",
                "-o",
                "go-template={{.x}}"
            ])
            .unwrap(),
            "kubectl --context 'my cluster' -o 'go-template={{.x}}'"
        );
    }
}
