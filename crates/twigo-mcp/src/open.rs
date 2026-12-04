//! The arguments and result of `open_in_twigo`, which name what Twigo's window
//! opens as `twigo_core::opening::Target` does.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use twigo_core::opening::{Filters, Health, OpenArgs, Opened, Target};
use twigo_ipc::{ErrorCode, Gvr, IpcError};

/// What Twigo's window shows.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum View {
    /// One object: `group`, `version`, `resource`, `name`, and `namespace` for a kind that
    /// lives in a namespace.
    Object,
    /// A kind's table: `group`, `version`, `resource`, and the filters `namespaces`, `text`,
    /// `labelSelector` and `health`.
    List,
    /// The logs of a pod, or of a workload's pods: `group`, `version`, `resource`, `namespace`
    /// and `name`.
    Logs,
    /// One Helm release: `namespace`, `name`, and `revision` for one that is not the latest.
    Helm,
    /// The Helm releases as a table, with the filters.
    HelmList,
}

/// Which rows of a table are kept.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum HealthFilter {
    Ok,
    Warn,
    Error,
}

/// What `open_in_twigo` takes.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OpenInTwigoArgs {
    /// The context, by its name in `contexts`.
    context: String,
    view: View,
    /// The kind's API group as the cluster serves it, empty for the core group: `apps`.
    #[serde(default)]
    group: String,
    /// The kind's API version: `v1`.
    #[serde(default)]
    version: Option<String>,
    /// The kind's plural name: `deployments`.
    #[serde(default)]
    resource: Option<String>,
    #[serde(default)]
    namespace: Option<String>,
    #[serde(default)]
    name: Option<String>,
    /// A Helm release's revision; its latest when not given.
    #[serde(default)]
    revision: Option<u32>,
    /// A table's namespaces; every namespace when not given.
    #[serde(default)]
    namespaces: BTreeSet<String>,
    /// A table's rows that hold this text.
    #[serde(default)]
    text: Option<String>,
    /// A table's rows that a label selector keeps, as kubectl's `-l`.
    #[serde(default)]
    label_selector: Option<String>,
    /// A table's rows that are healthy, that warn or that fail.
    #[serde(default)]
    health: Option<HealthFilter>,
}

/// What became of what the agent asked to open.
#[derive(Serialize, JsonSchema)]
pub(crate) struct OpenedResult {
    /// Whether a page of Twigo's window opened it.
    opened: bool,
    /// What happened, in words.
    message: String,
}

impl OpenInTwigoArgs {
    /// The window's target these arguments name, or what is missing to name one.
    pub(crate) fn into_open(self) -> Result<OpenArgs, IpcError> {
        let Self {
            context,
            view,
            group,
            version,
            resource,
            namespace,
            name,
            revision,
            namespaces,
            text,
            label_selector,
            health,
        } = self;
        let filters = Filters {
            namespaces,
            text,
            labels: label_selector,
            health: health.map(|health| match health {
                HealthFilter::Ok => Health::Ok,
                HealthFilter::Warn => Health::Warn,
                HealthFilter::Error => Health::Error,
            }),
        };
        let target = match view {
            View::Object => Target::Object {
                gvr: gvr(group, version, resource)?,
                namespace,
                name: needed(name, "name")?,
            },
            View::List => Target::List {
                gvr: gvr(group, version, resource)?,
                filters,
            },
            View::Logs => Target::Logs {
                gvr: gvr(group, version, resource)?,
                namespace: needed(namespace, "namespace")?,
                name: needed(name, "name")?,
            },
            View::Helm => Target::Helm {
                namespace: needed(namespace, "namespace")?,
                name: needed(name, "name")?,
                revision,
            },
            View::HelmList => Target::HelmList(filters),
        };
        Ok(OpenArgs { context, target })
    }
}

fn gvr(group: String, version: Option<String>, resource: Option<String>) -> Result<Gvr, IpcError> {
    Ok(Gvr {
        group,
        version: needed(version, "version")?,
        resource: needed(resource, "resource")?,
    })
}

fn needed(value: Option<String>, name: &str) -> Result<String, IpcError> {
    value.ok_or_else(|| {
        IpcError::new(
            ErrorCode::McpInvalidArgument,
            format!("this view needs `{name}`"),
        )
    })
}

impl From<Opened> for OpenedResult {
    fn from(opened: Opened) -> Self {
        Self {
            opened: opened == Opened::Opened,
            message: opened.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn named(arguments: Value) -> Result<OpenArgs, IpcError> {
        serde_json::from_value::<OpenInTwigoArgs>(arguments)
            .unwrap()
            .into_open()
    }

    fn pods() -> Gvr {
        Gvr {
            group: String::new(),
            version: "v1".to_owned(),
            resource: "pods".to_owned(),
        }
    }

    fn of_pods(view: Value) -> Value {
        let mut arguments = json!({"context": "kind-a", "version": "v1", "resource": "pods"});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(view.as_object().unwrap().clone());
        arguments
    }

    #[test]
    fn each_view_names_the_target_of_the_window_it_opens() {
        let target = |arguments| named(arguments).unwrap().target;

        assert_eq!(
            target(of_pods(
                json!({"view": "object", "namespace": "a", "name": "p"})
            )),
            Target::Object {
                gvr: pods(),
                namespace: Some("a".to_owned()),
                name: "p".to_owned()
            }
        );
        assert_eq!(
            target(of_pods(
                json!({"view": "logs", "namespace": "a", "name": "p"})
            )),
            Target::Logs {
                gvr: pods(),
                namespace: "a".to_owned(),
                name: "p".to_owned()
            }
        );
        assert_eq!(
            target(of_pods(json!({
                "view": "list", "namespaces": ["b", "a"], "text": "web",
                "labelSelector": "app=web", "health": "warn"
            }))),
            Target::List {
                gvr: pods(),
                filters: Filters {
                    namespaces: ["a", "b"].map(str::to_owned).into(),
                    text: Some("web".to_owned()),
                    labels: Some("app=web".to_owned()),
                    health: Some(Health::Warn),
                }
            }
        );
        let release = json!({"context": "kind-a", "view": "helm", "namespace": "a", "name": "web", "revision": 3});
        assert_eq!(
            target(release),
            Target::Helm {
                namespace: "a".to_owned(),
                name: "web".to_owned(),
                revision: Some(3)
            }
        );
        let releases = json!({"context": "kind-a", "view": "helm-list", "health": "error"});
        assert_eq!(
            target(releases),
            Target::HelmList(Filters {
                health: Some(Health::Error),
                ..Filters::default()
            })
        );
    }

    #[test]
    fn a_view_without_what_it_needs_is_an_invalid_argument() {
        for arguments in [
            json!({"context": "c", "view": "object", "version": "v1", "resource": "pods"}),
            json!({"context": "c", "view": "object", "resource": "pods", "name": "p"}),
            json!({"context": "c", "view": "list", "version": "v1"}),
            json!({"context": "c", "view": "logs", "version": "v1", "resource": "pods", "name": "p"}),
            json!({"context": "c", "view": "helm", "namespace": "a"}),
        ] {
            let refused = named(arguments.clone()).unwrap_err();
            assert_eq!(refused.code, ErrorCode::McpInvalidArgument, "{arguments}");
        }
    }
}
