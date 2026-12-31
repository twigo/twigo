//! Describes an object for people (ARCHITECTURE 4.3): the Overview document
//! that the drawer, the Overview tab and MCP's describe-style summaries
//! share.
//!
//! Its state comes first, as the owner chose on 2026-11-03: what is wrong
//! with it when anything is, then what a triage of its kind reads, down to
//! how it is configured and what it is; a Deployment's What changed comes
//! before them all. The order, and which sections open
//! of themselves, is data of the kind's `layout`; a kind without one
//! shows its first section, its conditions, its other sections, then
//! events and metadata. The describer is looked up by group and kind; any
//! other kind gets the server's printer columns and its spec and status as
//! trees. A describer may need other objects, such as a
//! Deployment its ReplicaSets: it names them, and twigo-core lists and
//! follows them while the Overview is shown.
//!
//! The extensions in use add to the page of the kinds they speak of, and take nothing from it.

mod batch;
mod changes;
mod containers;
mod crash;
mod data;
mod events;
mod extension;
mod header;
mod layout;
mod metadata;
mod network;
mod node;
mod pod;
pub mod revisions;
mod show;
mod storage;
mod template;
mod tree;
mod usage;
mod volumes;
mod workloads;

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use twigo_extension::{Extensions, Reader};
pub use twigo_ipc::Printed;
use twigo_ipc::{
    ActionRef, Block, Condition, EventList, Field, Finding, Header, Overview, Section, Span, Tone,
    Value as Shown, Vital,
};
use twigo_kinds::{Resource, group_version};

use layout::Layout;
use show::{Summary, named};

pub use crash::{failing_pods, running_pods};
pub use data::withheld;
pub use events::{event, newest_first, newness};
pub use extension::{kinds, read_need, speaking};
pub use pod::exited;
pub use show::{counted, section};
pub use usage::{Figures, Subject, Used, absent, usage, waiting};

/// What an object is described from.
#[derive(Debug, Clone, Copy)]
pub struct Input<'a> {
    pub object: &'a Value,
    /// The server's printer columns for it, Name, Namespace and Age left out.
    pub printed: &'a [Printed],
    pub events: &'a EventList,
    /// The objects it [`needs`], each once it is listed.
    pub facts: &'a [Fact],
    /// The pods of its namespace by controller, those that fail or wait and for a Deployment's page
    /// the uids of the others, once the page reads them; none until it does, or where it cannot,
    /// and then a describer says what it did without them.
    pub pods: &'a [Controlled],
    /// Why the page did not read the pods of its namespace, where the cluster refused them or the
    /// ReplicaSets that say whose they are: the refusal's message, which the Diagnostics leave out
    /// where a need the describer prints says the same.
    pub pods_unread: Option<&'a str>,
    /// The extensions in use.
    pub extensions: &'a Extensions,
    /// The time the extensions' expressions see as `now`.
    pub now: jiff::Timestamp,
    /// Whom the extensions say it to: an expression sees for an MCP client what is masked for one,
    /// and only a person at the object's own page is offered what can be done with it.
    pub reader: Reader,
}

/// The pods of one controller, by its uid: those that fail or wait, as the Status the pod list
/// prints says, and for a Deployment's page the uids of the others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Controlled {
    pub controller: String,
    pub failing: u32,
    pub waiting: u32,
    /// The Status most of the failing pods print, and how many do.
    pub status: Option<(String, u32)>,
    /// The pods that fail or wait, whose events a Deployment's page counts and whose restarts it says
    /// where no event is left.
    #[serde(default)]
    pub pods: Vec<Unwell>,
    /// The uids of its other pods, which a Deployment's page counts the events of as well, since
    /// a pod that runs again keeps the events of its crashes.
    #[serde(default)]
    pub well: Vec<String>,
}

/// A pod that fails or waits, by its uid, with the restarts its row prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unwell {
    pub uid: String,
    pub restarts: u32,
}

/// Objects of one resource a describer reads besides its own.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Need {
    #[serde(flatten)]
    pub resource: Resource,
    /// None for every namespace, or a cluster-scoped resource.
    pub namespace: Option<String>,
    pub field_selector: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_selector: Option<String>,
}

/// What a [`Need`] found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub need: Need,
    pub found: Found,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Found {
    Listed {
        objects: Arc<Vec<Value>>,
    },
    /// Why they cannot be listed, as when the person may not list them.
    Unavailable {
        message: String,
    },
}

/// What a kind's describer adds to the shared sections and the header.
#[derive(Default)]
pub(crate) struct Described {
    /// For the Diagnostics section, which comes first.
    pub findings: Vec<Finding>,
    pub sections: Vec<Section>,
    /// What the header says of the object's vitals in words, which a finding's
    /// title replaces, unless the sentence `leads`.
    pub sentence: Vec<Span>,
    /// The sentence tells more than any finding's title does, so it stays where there are findings.
    pub leads: bool,
    pub vitals: Vec<Vital>,
    /// The condition types whose cause its findings say in their own words,
    /// which the layout does not take as stated by any finding.
    pub explained: Vec<String>,
    pub node: Option<String>,
    /// Rows for the Metadata section, after the object's age.
    pub metadata: Vec<Field>,
    /// Its labels are in a section of the describer's, not in Metadata.
    pub labels_apart: bool,
    /// What an extension says can be done with the object now.
    pub actions: Vec<ActionRef>,
}

struct Describer {
    group: &'static str,
    kind: &'static str,
    needs: fn(&Value) -> Vec<Need>,
    pod_needs: fn(&Value) -> Vec<Need>,
    describe: fn(&Input<'_>) -> Described,
    layout: &'static Layout,
}

fn nothing(_: &Value) -> Vec<Need> {
    Vec::new()
}

/// The kinds with sections of their own, by group and kind.
const DESCRIBERS: &[Describer] = &[
    Describer {
        group: "",
        kind: "Pod",
        needs: pod::needs,
        pod_needs: nothing,
        describe: pod::describe,
        layout: &layout::POD,
    },
    Describer {
        group: "apps",
        kind: "Deployment",
        needs: workloads::deployment_needs,
        pod_needs: workloads::deployment_pod_needs,
        describe: workloads::deployment,
        layout: &layout::DEPLOYMENT,
    },
    Describer {
        group: "apps",
        kind: "StatefulSet",
        needs: nothing,
        pod_needs: nothing,
        describe: workloads::stateful_set,
        layout: &layout::WORKLOAD,
    },
    Describer {
        group: "apps",
        kind: "DaemonSet",
        needs: nothing,
        pod_needs: nothing,
        describe: workloads::daemon_set,
        layout: &layout::WORKLOAD,
    },
    Describer {
        group: "apps",
        kind: "ReplicaSet",
        needs: nothing,
        pod_needs: nothing,
        describe: workloads::replica_set,
        layout: &layout::OTHER,
    },
    Describer {
        group: "batch",
        kind: "Job",
        needs: nothing,
        pod_needs: nothing,
        describe: batch::job,
        layout: &layout::JOB,
    },
    Describer {
        group: "batch",
        kind: "CronJob",
        needs: nothing,
        pod_needs: nothing,
        describe: batch::cron_job,
        layout: &layout::OTHER,
    },
    Describer {
        group: "",
        kind: "Service",
        needs: network::service_needs,
        pod_needs: nothing,
        describe: network::service,
        layout: &layout::OTHER,
    },
    Describer {
        group: "networking.k8s.io",
        kind: "Ingress",
        needs: network::ingress_needs,
        pod_needs: nothing,
        describe: network::ingress,
        layout: &layout::OTHER,
    },
    Describer {
        group: "",
        kind: "Node",
        needs: node::needs,
        pod_needs: nothing,
        describe: node::describe,
        layout: &layout::NODE,
    },
    Describer {
        group: "",
        kind: "PersistentVolumeClaim",
        needs: storage::needs,
        pod_needs: nothing,
        describe: storage::describe,
        layout: &layout::OTHER,
    },
    Describer {
        group: "",
        kind: "ConfigMap",
        needs: nothing,
        pod_needs: nothing,
        describe: data::config_map,
        layout: &layout::OTHER,
    },
    Describer {
        group: "",
        kind: "Secret",
        needs: nothing,
        pod_needs: nothing,
        describe: data::secret,
        layout: &layout::OTHER,
    },
];

/// The objects that the describer of `object`'s kind and the pages of `extensions` read besides
/// it, each once.
pub fn needs(object: &Value, extensions: &Extensions) -> Vec<Need> {
    let mut needs = describer_needs(object);
    for need in extension::needs(object, extensions) {
        if !needs.contains(&need) {
            needs.push(need);
        }
    }
    needs
}

fn describer_needs(object: &Value) -> Vec<Need> {
    describer(object).map_or_else(Vec::new, |describer| (describer.needs)(object))
}

/// The objects it reads besides those of [`needs`], for a reader that holds the pods of the
/// namespace as well: the events that say a Deployment's pods back off count only against them.
pub fn pod_needs(object: &Value) -> Vec<Need> {
    describer(object).map_or_else(Vec::new, |describer| (describer.pod_needs)(object))
}

pub fn describe(input: Input<'_>) -> Overview {
    let object = input.object;
    let found = describer(object);
    let layout = found.map_or(&layout::OTHER, |found| found.layout);
    let mut spoken = extension::spoken(&input);
    let described = match found {
        Some(describer) => (describer.describe)(&input),
        None => {
            let printed = if spoken.tells { &[] } else { input.printed };
            Described {
                sections: generic(object, printed, std::mem::take(&mut spoken.unwritten)),
                ..Described::default()
            }
        }
    };
    let Described {
        mut findings,
        sections: mut own,
        mut sentence,
        leads,
        mut vitals,
        mut explained,
        node,
        mut metadata,
        labels_apart,
        mut actions,
    } = described;
    let mut added = spoken.described;
    if !leads {
        sentence = header::sentence(&findings, sentence);
    }
    if sentence.is_empty() {
        sentence = if added.sentence.is_empty() {
            header::sentence(&added.findings, Vec::new())
        } else {
            added.sentence
        };
    }
    let worst_own = layout::worst(&findings);
    let own_found = findings.len();
    findings.append(&mut added.findings);
    vitals.append(&mut added.vitals);
    actions.append(&mut added.actions);
    explained.append(&mut added.explained);
    metadata.append(&mut spoken.unwritten);
    let worst = layout::worst(&findings);
    let mut sections = Vec::new();
    let mut triage = Vec::new();
    if !findings.is_empty() {
        triage.push(Block::Diagnostics {
            findings: findings.clone(),
        });
    }
    if let Some(message) = input
        .pods_unread
        .filter(|message| !refused(object, input.facts, message))
    {
        triage.push(Block::Fields {
            fields: vec![Field {
                default: false,
                label: "Pods".to_owned(),
                value: Shown::Text {
                    text: format!("not read: {message}"),
                },
            }],
        });
    }
    if !triage.is_empty() {
        sections.push(Section {
            tone: worst,
            ..section("core.diagnostics", "Diagnostics", triage)
        });
    }
    // What the extensions tell of a kind without a describer comes first.
    let told_first = found.is_none() && spoken.tells;
    let first = added
        .sections
        .first()
        .filter(|_| told_first)
        .or(own.first())
        .map(|first| first.id.clone());
    if layout.order.is_empty()
        && own.iter().all(|section| section.tone.is_none())
        && let (Some(section), Some(finding)) = (own.first_mut(), findings[..own_found].first())
    {
        section.tone = worst_own;
        section.summary = named(finding);
    }
    let mut own = own.into_iter();
    if told_first {
        sections.append(&mut added.sections);
    } else if layout.order.is_empty() {
        sections.extend(own.next());
    }
    let said = (spoken.states.as_slice(), spoken.bad_when_true.as_slice());
    sections.extend(conditions(object, layout, own_found > 0, &explained, said));
    sections.extend(own);
    sections.append(&mut added.sections);
    sections.push(events::section(input.events));
    sections.push(metadata::section(object, metadata, labels_apart));
    layout.arrange(&mut sections);
    layout.settle(&mut sections, first.as_deref());
    Overview {
        header: Header {
            owner: header::owner(object, input.facts),
            node,
            created: text(&object["metadata"]["creationTimestamp"]),
            generated: None,
            printed: input.printed.to_vec(),
            sentence,
            vitals,
            actions,
        },
        sections,
    }
}

/// Whether a need the describer prints where it is unavailable says that the cluster refused it
/// with `message`, as a Deployment's Rollout says of its ReplicaSets; the needs read beside the
/// pods are printed only with them.
fn refused(object: &Value, facts: &[Fact], message: &str) -> bool {
    let printed = describer_needs(object);
    facts
        .iter()
        .filter(|fact| printed.contains(&fact.need))
        .any(|fact| matches!(&fact.found, Found::Unavailable { message: said } if said == message))
}

fn describer(object: &Value) -> Option<&'static Describer> {
    let (group, _) = group_version(object);
    let kind = object["kind"].as_str()?;
    DESCRIBERS
        .iter()
        .find(|describer| describer.group == group && describer.kind == kind)
}

/// The text the server printed in a column.
pub(crate) fn printed<'a>(printed: &'a [Printed], column: &str) -> Option<&'a str> {
    printed
        .iter()
        .find(|cell| cell.column == column)
        .map(|cell| cell.value.as_str())
}

/// For a kind without a describer: what the server prints for it and `more` rows with that,
/// then its spec, its other fields and its status, as kubectl's generic describer shows the
/// whole object.
fn generic(object: &Value, printed: &[Printed], more: Vec<Field>) -> Vec<Section> {
    let mut sections = Vec::new();
    let fields: Vec<Field> = printed
        .iter()
        .map(|cell| Field {
            default: false,
            label: cell.column.clone(),
            value: Shown::Text {
                text: cell.value.clone(),
            },
        })
        .chain(more)
        .collect();
    if !fields.is_empty() {
        sections.push(section(
            "core.summary",
            "Summary",
            vec![Block::Fields { fields }],
        ));
    }
    let fields = object.as_object();
    if let Some(spec) = fields.and_then(|fields| fields.get("spec")) {
        sections.extend(tree::section("core.spec", "Spec", spec, &[]));
    }
    if let Some(fields) = fields {
        let rest: serde_json::Map<String, Value> = fields
            .iter()
            .filter(|(key, _)| {
                !matches!(
                    key.as_str(),
                    "apiVersion" | "kind" | "metadata" | "spec" | "status"
                )
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        sections.extend(tree::section(
            "core.fields",
            "Fields",
            &Value::Object(rest),
            &[],
        ));
    }
    if let Some(status) = fields.and_then(|fields| fields.get("status")) {
        sections.extend(tree::section(
            "core.status",
            "Status",
            status,
            &["conditions"],
        ));
    }
    sections
}

/// Condition types whose True is bad news, from the core kinds (k8s.io/api
/// v0.37.1): a node's pressures, a ReplicaSet's or Deployment's
/// ReplicaFailure, a Job's Failed, a claim's resize and modify errors, a
/// pod about to be disrupted, a namespace that cannot be deleted.
const TRUE_IS_BAD: &[&str] = &[
    "MemoryPressure",
    "DiskPressure",
    "PIDPressure",
    "NetworkUnavailable",
    "ReplicaFailure",
    "Failed",
    "FailureTarget",
    "ControllerResizeError",
    "NodeResizeError",
    "ModifyVolumeError",
    "DisruptionTarget",
    "NamespaceDeletionDiscoveryFailure",
    "NamespaceDeletionContentFailure",
    "NamespaceDeletionGroupVersionParsingFailure",
];

/// Condition types that tell a state rather than health, so neither status
/// is wrong: a claim in use or resizing, a pod or node in a planned change,
/// a suspended Job, a namespace still emptying.
const STATES: &[&str] = &[
    "Unused",
    "Resizing",
    "FileSystemResizePending",
    "ModifyingVolume",
    "PodResizePending",
    "PodResizeInProgress",
    "AllContainersRestarting",
    "GracefulNodeShutdownInProgress",
    "DrainInProgress",
    "Drained",
    "MaintenancePlanned",
    "MaintenanceInProgress",
    "Suspended",
    "NamespaceContentRemaining",
    "NamespaceFinalizersRemaining",
];

/// The object's conditions, read by the core's lists of types and by `states` and
/// `bad_when_true` of the extensions.
fn conditions(
    object: &Value,
    layout: &Layout,
    findings: bool,
    explained: &[String],
    (states, bad_when_true): (&[String], &[String]),
) -> Option<Section> {
    let finished = !layout.follows.is_empty()
        && matches!(
            object["status"]["phase"].as_str(),
            Some("Succeeded" | "Failed")
        );
    let listed = |list: &[String], kind: &str| list.iter().any(|listed| listed == kind);
    let state = |kind: &str| {
        STATES.contains(&kind)
            || listed(states, kind)
            || (finished && layout.follows.contains(&kind))
    };
    let conditions: Vec<Condition> = object["status"]["conditions"]
        .as_array()?
        .iter()
        .filter_map(|condition| {
            let kind = condition["type"].as_str()?.to_owned();
            let status = condition["status"].as_str().unwrap_or("Unknown").to_owned();
            let bad_when_true = listed(bad_when_true, &kind)
                || match layout.good_when_true {
                    Some(good) => !good(&kind),
                    None => TRUE_IS_BAD.contains(&kind.as_str()),
                };
            let tone = match (status.as_str(), bad_when_true) {
                _ if state(&kind) => Tone::Neutral,
                ("True", false) | ("False", true) => Tone::Success,
                ("True", true) => Tone::Danger,
                ("Unknown", _) => layout.unknown,
                _ => Tone::Warning,
            };
            Some(Condition {
                explained: layout::wrong(tone).is_some()
                    && (listed(explained, &kind)
                        || (findings && layout.explains.contains(&kind.as_str()))),
                kind,
                status,
                tone,
                reason: text(&condition["reason"]),
                message: text(&condition["message"]),
                last_transition: text(&condition["lastTransitionTime"]),
                last_heartbeat: text(&condition["lastHeartbeatTime"]),
            })
        })
        .collect();
    if conditions.is_empty() {
        return None;
    }
    let health: Vec<&Condition> = conditions
        .iter()
        .filter(|condition| condition.tone != Tone::Neutral)
        .collect();
    let ok = health
        .iter()
        .filter(|condition| condition.tone == Tone::Success)
        .count();
    let unexplained: Vec<&Condition> = conditions
        .iter()
        .filter(|condition| layout.unexplained(condition))
        .collect();
    let mut summary = Summary::default();
    if let [first, more @ ..] = unexplained.as_slice() {
        summary = summary.part(match more.len() {
            0 => format!("{} is {}", first.kind, first.status),
            others => format!("{} is {} and {others} more", first.kind, first.status),
        });
    }
    Some(Section {
        summary: if health.is_empty() {
            Vec::new()
        } else {
            summary.part(format!("{ok} of {} ok", health.len())).done()
        },
        ..section(
            "core.conditions",
            "Conditions",
            vec![Block::Conditions { conditions }],
        )
    })
}

/// What a component said, without the line ends it wrote around it, as a
/// termination message read from a log ends.
pub(crate) fn message(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// A non-empty string.
pub(crate) fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}
