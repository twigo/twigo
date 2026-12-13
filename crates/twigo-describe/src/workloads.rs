//! Deployments, StatefulSets and DaemonSets: what kubectl describe prints
//! of them (kubectl v1.37.1, `describeDeployment`, `describeStatefulSet`,
//! `describeDaemonSet`), their rollout and their pods as a live list.

use serde_json::Value;
use twigo_ipc::{
    Block, Finding, ReplicaSetPods, Replicas, Section, Span, Tone, Value as Shown, Vital,
};

use crate::changes;
use crate::crash::{self, Crash};
use crate::revisions::{self, REVISION, controlled, same_template};
use crate::show::{
    Fields, REPLICA_SET, SERVICE, Summary, code, counted, link, object_ref, plain, said, section,
    toned,
};
use crate::template::{self, PODS};
use crate::{Controlled, Described, Fact, Found, Input, Need, text};

const ROLLOUT: &str = "core.rollout";
const PODS_SECTION: &str = "core.pods";

/// The ReplicaSets of a Deployment's namespace, to find its own.
fn replica_sets(object: &Value) -> Vec<Need> {
    revisions::source(object).into_iter().collect()
}

pub(crate) fn deployment_needs(object: &Value) -> Vec<Need> {
    let mut needs = replica_sets(object);
    needs.extend(changes::back_off_need(object));
    needs
}

/// Pods that are ready or updated against the ones wanted, short of them
/// toned when `short_is_wrong`.
fn count(label: &str, have: u64, want: u64, short_is_wrong: bool) -> Vital {
    let shown = format!("{have}/{want}");
    Vital {
        label: label.to_owned(),
        value: if short_is_wrong && have < want {
            toned(shown, Tone::Warning)
        } else {
            plain(shown)
        },
        note: Vec::new(),
    }
}

pub(crate) fn deployment(input: &Input<'_>) -> Described {
    let object = input.object;
    let spec = &object["spec"];
    let status = &object["status"];
    let namespace = text(&object["metadata"]["namespace"]);
    let uid = text(&object["metadata"]["uid"]).unwrap_or_default();
    let desired = spec["replicas"].as_u64().unwrap_or(1);
    let number = |key: &str| status[key].as_u64().unwrap_or_default();
    let (ready, updated, total) = (
        number("readyReplicas"),
        number("updatedReplicas"),
        number("replicas"),
    );
    let revision = text(&object["metadata"]["annotations"][REVISION]);
    let found = fact(input.facts, &replica_sets(object)[0]);
    let owned: Option<Vec<&Value>> = match found {
        Some(Found::Listed { objects }) => Some(controlled(objects, &uid)),
        _ => None,
    };
    let new = owned
        .as_deref()
        .and_then(|owned| new_replica_set(object, owned));
    let crash = owned
        .as_deref()
        .and_then(|owned| Crash::newest(owned, input.pods, revision_of));
    let mut findings = deployment_findings(object);
    if let Some(crash) = &crash {
        findings.insert(0, (crash.finding(), ROLLOUT));
    }
    let about = |id: &str| {
        findings
            .iter()
            .find_map(|(finding, subject)| (*subject == id).then_some(finding))
    };
    let danger = about(ROLLOUT).is_some_and(|finding| finding.tone == Tone::Danger);
    let paused = spec["paused"] == true;
    let rolling = updated < desired || total > updated;
    let (summary, tone) = said(about(ROLLOUT), || {
        if paused {
            Summary::default()
                .part("paused")
                .part(format!("{updated}/{desired} updated"))
                .done()
        } else if rolling {
            Summary::default()
                .part(format!("{updated}/{desired} updated"))
                .done()
        } else {
            revision_line(Summary::default(), revision.as_deref(), new).done()
        }
    });
    let mut sections = vec![Section {
        summary,
        tone,
        ..rollout(
            found,
            owned.as_deref().unwrap_or_default(),
            namespace.as_deref(),
            desired,
            status,
            danger,
            input.pods,
        )
    }];
    if let Some(owned) = &owned {
        sections.push(pods(
            namespace.as_deref(),
            owned
                .iter()
                .filter_map(|rs| text(&rs["metadata"]["uid"]))
                .collect(),
            ready,
            desired,
            about(PODS_SECTION),
        ));
    }
    sections.extend(match found {
        Some(Found::Listed { .. }) => {
            let owned = owned.as_deref().unwrap_or_default();
            let back_off = changes::back_off_need(object)
                .and_then(|need| changes::back_off(fact(input.facts, &need), owned, input.pods));
            changes::deployment(object, owned, new, back_off)
        }
        Some(Found::Unavailable { .. }) => changes::writers(object),
        None => None,
    });
    sections.push(template::section(&spec["template"], namespace.as_deref()));
    let mut strategy = Fields::default();
    strategy.maybe(
        "Selector",
        crate::show::selector(&spec["selector"]).map(code),
    );
    strategy.maybe("Strategy", strategy_of(&spec["strategy"]).map(plain));
    strategy.scalar("Min ready seconds", &spec["minReadySeconds"]);
    strategy.maybe(
        "Progress deadline",
        spec["progressDeadlineSeconds"]
            .as_i64()
            .map(|seconds| plain(format!("{seconds} s"))),
    );
    strategy.scalar("Revision history limit", &spec["revisionHistoryLimit"]);
    strategy.flag("Paused", &spec["paused"]);
    sections.push(strategy_section(
        strategy,
        text(&spec["strategy"]["type"]),
        Some(desired),
        paused,
    ));
    let sentence = if let (Some(crash), Some(owned)) = (&crash, &owned) {
        crash.sentence(owned, desired, revision_of)
    } else if paused {
        let at = match &revision {
            Some(revision) => format!("Paused at revision {revision}"),
            None => "Paused".to_owned(),
        };
        Summary::default()
            .part(format!("{at}: {updated}/{desired} updated"))
            .done()
    } else if rolling {
        let rolling = match &revision {
            Some(revision) => format!("Rolling out revision {revision}"),
            None => "Rolling out".to_owned(),
        };
        Summary::default()
            .part(format!(
                "{rolling}: {updated}/{desired} updated, {ready}/{desired} ready"
            ))
            .done()
    } else {
        revision_line(
            Summary::default().part(format!("{ready}/{desired} ready")),
            revision.as_deref(),
            new,
        )
        .done()
    };
    let mut revision_vital = Vital {
        label: "Revision".to_owned(),
        value: plain(revision.clone().unwrap_or_default()),
        note: Vec::new(),
    };
    if let Some(tag) = single_tag(&spec["template"]["spec"]) {
        revision_vital.note = vec![Span::Text { text: tag }];
    }
    let mut vitals = vec![
        count("Ready", ready, desired, true),
        count("Updated", updated, desired, false),
    ];
    if revision.is_some() {
        vitals.push(revision_vital);
    }
    Described {
        findings: findings.into_iter().map(|(finding, _)| finding).collect(),
        sections,
        sentence,
        leads: crash.is_some(),
        vitals,
        ..Described::default()
    }
}

/// `revision 12, 3d ago`: the revision the Deployment is at and when its
/// ReplicaSet was made; the time is left out where that ReplicaSet is not
/// listed.
fn revision_line(summary: Summary, revision: Option<&str>, new: Option<&Value>) -> Summary {
    let Some(revision) = revision else {
        return summary;
    };
    match new.and_then(|new| text(&new["metadata"]["creationTimestamp"])) {
        Some(at) => summary.ago(&format!("revision {revision}, "), at),
        None => summary.part(format!("revision {revision}")),
    }
}

/// The tag of the one container's image, which says what revision it is.
fn single_tag(pod: &Value) -> Option<String> {
    let [container] = pod["containers"].as_array()?.as_slice() else {
        return None;
    };
    let image = container["image"].as_str()?;
    let (reference, _) = image.split_once('@').unwrap_or((image, ""));
    let (_, tag) = reference.rsplit('/').next()?.split_once(':')?;
    Some(tag.to_owned())
}

/// `RollingUpdate, 0 max unavailable, 25% max surge`, or the type alone.
fn strategy_of(strategy: &Value) -> Option<String> {
    let kind = text(&strategy["type"])?;
    let rolling = &strategy["rollingUpdate"];
    Some(if rolling.is_object() {
        let mut parts = vec![kind];
        if let Some(unavailable) = crate::show::scalar(&rolling["maxUnavailable"]) {
            parts.push(format!("{unavailable} max unavailable"));
        }
        if let Some(surge) = crate::show::scalar(&rolling["maxSurge"]) {
            parts.push(format!("{surge} max surge"));
        }
        if let Some(partition) = rolling["partition"]
            .as_i64()
            .filter(|partition| *partition > 0)
        {
            parts.push(format!("partition {partition}"));
        }
        parts.join(", ")
    } else {
        kind
    })
}

/// How it updates and how many it runs: `RollingUpdate · 3 replicas`, and
/// `paused` while its updates are held.
fn strategy_section(
    fields: Fields,
    kind: Option<String>,
    replicas: Option<u64>,
    paused: bool,
) -> Section {
    let summary = Summary::default().part(kind.unwrap_or_default());
    let summary = match replicas {
        Some(replicas) => summary.part(counted(replicas as usize, "replica")),
        None => summary,
    };
    Section {
        summary: summary.part(if paused { "paused" } else { "" }).done(),
        ..section(
            "core.strategy",
            "Strategy and scaling",
            vec![Block::Fields { fields: fields.0 }],
        )
    }
}

/// The live list of what a workload controls: `2/3 ready`, or the finding
/// about it.
fn pods(
    namespace: Option<&str>,
    owners: Vec<String>,
    ready: u64,
    desired: u64,
    finding: Option<&Finding>,
) -> Section {
    let (summary, tone) = said(finding, || {
        Summary::default()
            .part(format!("{ready}/{desired} ready"))
            .done()
    });
    Section {
        summary,
        tone,
        ..template::owned_list(PODS_SECTION, "Pods", PODS, namespace, owners)
    }
}

pub(crate) fn fact<'a>(facts: &'a [Fact], need: &Need) -> Option<&'a Found> {
    facts
        .iter()
        .find(|fact| &fact.need == need)
        .map(|fact| &fact.found)
}

/// The ReplicaSet whose template is the Deployment's.
fn new_replica_set<'a>(deployment: &Value, owned: &[&'a Value]) -> Option<&'a Value> {
    owned
        .iter()
        .find(|rs| same_template(&rs["spec"]["template"], &deployment["spec"]["template"]))
        .copied()
}

/// What the Deployment's rollout is at: its pods by the ReplicaSet that runs
/// them, or, where its ReplicaSets are not listed, its own counts; its
/// revisions are the History view's.
fn rollout(
    found: Option<&Found>,
    owned: &[&Value],
    namespace: Option<&str>,
    desired: u64,
    status: &Value,
    danger: bool,
    pods: &[Controlled],
) -> Section {
    let blocks = if matches!(found, Some(Found::Listed { .. })) {
        vec![Block::Replicas(replicas(
            desired, owned, namespace, danger, pods,
        ))]
    } else {
        let mut fields = Fields::default();
        fields.add("Replicas", own_counts(desired, status));
        if let Some(Found::Unavailable { message }) = found {
            fields.add("ReplicaSets", plain(message.clone()));
        }
        vec![Block::Fields { fields: fields.0 }]
    };
    section(ROLLOUT, "Rollout", blocks)
}

/// The counts the Deployment's own status holds, in kubectl's words
/// (`describeDeployment`).
fn own_counts(desired: u64, status: &Value) -> Shown {
    let number = |key: &str| status[key].as_u64().unwrap_or_default();
    plain(format!(
        "{desired} desired | {} updated | {} total | {} available | {} unavailable",
        number("updatedReplicas"),
        number("replicas"),
        number("availableReplicas"),
        number("unavailableReplicas"),
    ))
}

fn saturating(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// The ReplicaSets that have pods or want them, oldest revision first, each
/// with the pods it has ready, the pods it has not, and the pods it wants and
/// has not made. A ReplicaSet scaled to zero is History's.
fn replicas(
    desired: u64,
    owned: &[&Value],
    namespace: Option<&str>,
    danger: bool,
    pods: &[Controlled],
) -> Replicas {
    let count = |value: &Value| saturating(value.as_u64().unwrap_or_default());
    let mut running: Vec<&Value> = owned
        .iter()
        .copied()
        .filter(|rs| count(&rs["spec"]["replicas"]) > 0 || count(&rs["status"]["replicas"]) > 0)
        .collect();
    running.sort_by_key(|rs| revision_of(rs));
    let groups = running
        .into_iter()
        .map(|rs| {
            let ready = count(&rs["status"]["readyReplicas"]);
            let made = count(&rs["status"]["replicas"]);
            let unready = made.saturating_sub(ready);
            let missing = count(&rs["spec"]["replicas"]).saturating_sub(made);
            let crashing = crash::of_replica_set(pods, rs, unready);
            let tone = match (unready == 0 && missing == 0, danger || crashing > 0) {
                (true, _) => Tone::Success,
                (false, true) => Tone::Danger,
                (false, false) => Tone::Warning,
            };
            ReplicaSetPods {
                revision: revision_of(rs),
                replica_set: object_ref(
                    REPLICA_SET,
                    namespace,
                    rs["metadata"]["name"].as_str().unwrap_or_default(),
                ),
                ready,
                unready,
                missing,
                crashing,
                tone,
            }
        })
        .collect();
    Replicas {
        desired: saturating(desired),
        groups,
    }
}

/// A ReplicaSet's number in the Deployment's history; none where it has none
/// or kubectl cannot read it.
pub(crate) fn revision_of(replica_set: &Value) -> Option<u64> {
    text(&replica_set["metadata"]["annotations"][REVISION])?
        .parse()
        .ok()
}

fn span(text: &str) -> Span {
    Span::Text {
        text: text.to_owned(),
    }
}

fn condition<'a>(object: &'a Value, kind: &str) -> Option<&'a Value> {
    object["status"]["conditions"]
        .as_array()?
        .iter()
        .find(|condition| condition["type"] == kind)
}

/// A rollout past its deadline, pods the ReplicaSet cannot create, or
/// fewer available pods than the Deployment needs, each with the section it
/// is about.
fn deployment_findings(deployment: &Value) -> Vec<(Finding, &'static str)> {
    let mut findings = Vec::new();
    if let Some(progressing) = condition(deployment, "Progressing")
        && progressing["status"] == "False"
    {
        findings.push((
            Finding {
                logs: None,
                tone: Tone::Danger,
                title: "The rollout is stuck".to_owned(),
                detail: since(progressing, "Not progressing since "),
                message: crate::message(&progressing["message"]),
            },
            ROLLOUT,
        ));
    }
    if let Some(failure) = condition(deployment, "ReplicaFailure")
        && failure["status"] == "True"
    {
        findings.push((
            Finding {
                logs: None,
                tone: Tone::Danger,
                title: "Its ReplicaSet cannot create pods".to_owned(),
                detail: since(failure, "Failing since "),
                message: crate::message(&failure["message"]),
            },
            ROLLOUT,
        ));
    }
    if let Some(available) = condition(deployment, "Available")
        && available["status"] == "False"
    {
        let desired = deployment["spec"]["replicas"].as_u64().unwrap_or(1);
        let ready = deployment["status"]["availableReplicas"]
            .as_u64()
            .unwrap_or_default();
        let mut detail = vec![span(&format!("{ready} of {desired} pods are available"))];
        if let Some(at) = text(&available["lastTransitionTime"]) {
            detail.push(span(", since "));
            detail.push(Span::Ago { at });
        }
        detail.push(span("."));
        findings.push((
            Finding {
                logs: None,
                tone: Tone::Warning,
                title: "Fewer pods are available than it needs".to_owned(),
                detail,
                message: crate::message(&available["message"]),
            },
            PODS_SECTION,
        ));
    }
    findings
}

fn since(condition: &Value, words: &str) -> Vec<Span> {
    match text(&condition["lastTransitionTime"]) {
        Some(at) => vec![span(words), Span::Ago { at }, span(".")],
        None => Vec::new(),
    }
}

/// Ready pods short of the replicas a controller wants.
fn short(ready: u64, desired: u64) -> Option<Finding> {
    (ready < desired).then(|| Finding {
        logs: None,
        tone: Tone::Warning,
        title: "Not every pod is ready".to_owned(),
        detail: vec![span(&format!("{ready} of {desired} pods are ready."))],
        message: None,
    })
}

/// The finding of a workload whose own pods fail, none where none do or the page does not read
/// them.
pub(crate) fn failing_pods(input: &Input<'_>, uid: &str) -> Option<Finding> {
    crash::failing(input.pods, uid).map(crash::own)
}

/// A ReplicaSet's own page: the generic one, with its pods that fail.
pub(crate) fn replica_set(input: &Input<'_>) -> Described {
    let uid = text(&input.object["metadata"]["uid"]).unwrap_or_default();
    Described {
        findings: failing_pods(input, &uid).into_iter().collect(),
        sections: crate::generic(input.object, input.printed),
        ..Described::default()
    }
}

pub(crate) fn stateful_set(input: &Input<'_>) -> Described {
    let object = input.object;
    let spec = &object["spec"];
    let status = &object["status"];
    let namespace = text(&object["metadata"]["namespace"]);
    let uid = text(&object["metadata"]["uid"]).unwrap_or_default();
    let desired = spec["replicas"].as_u64().unwrap_or(1);
    let number = |key: &str| status[key].as_u64().unwrap_or_default();
    let (ready, updated) = (number("readyReplicas"), number("updatedReplicas"));
    let mut rollout = Fields::default();
    rollout.add(
        "Replicas",
        plain(format!("{desired} desired | {} total", number("replicas"))),
    );
    rollout.add("Ready", plain(format!("{ready}/{desired}")));
    rollout.text("Current revision", &status["currentRevision"]);
    rollout.text("Update revision", &status["updateRevision"]);
    let mut strategy = Fields::default();
    strategy.maybe(
        "Selector",
        crate::show::selector(&spec["selector"]).map(code),
    );
    strategy.maybe(
        "Service",
        text(&spec["serviceName"])
            .map(|name| link(SERVICE, namespace.as_deref(), &name, name.clone())),
    );
    strategy.maybe(
        "Update strategy",
        strategy_of(&spec["updateStrategy"]).map(plain),
    );
    strategy.text("Pod management", &spec["podManagementPolicy"]);
    if spec["persistentVolumeClaimRetentionPolicy"].is_object() {
        let policy = &spec["persistentVolumeClaimRetentionPolicy"];
        strategy.add(
            "Claim retention",
            plain(format!(
                "{} when deleted, {} when scaled",
                policy["whenDeleted"].as_str().unwrap_or("Retain"),
                policy["whenScaled"].as_str().unwrap_or("Retain")
            )),
        );
    }
    strategy.scalar("Ordinals start", &spec["ordinals"]["start"]);
    strategy.scalar("Min ready seconds", &spec["minReadySeconds"]);
    let findings: Vec<Finding> = failing_pods(input, &uid)
        .into_iter()
        .chain(short(ready, desired))
        .collect();
    let mut sections = vec![
        Section {
            summary: Summary::default()
                .part(format!("{updated}/{desired} updated"))
                .done(),
            ..section(
                ROLLOUT,
                "Rollout",
                vec![Block::Fields { fields: rollout.0 }],
            )
        },
        pods(
            namespace.as_deref(),
            vec![uid],
            ready,
            desired,
            findings.first(),
        ),
        template::section(&spec["template"], namespace.as_deref()),
    ];
    sections.extend(changes::writers(object));
    sections.extend(claim_templates(&spec["volumeClaimTemplates"]));
    sections.push(strategy_section(
        strategy,
        text(&spec["updateStrategy"]["type"]),
        Some(desired),
        false,
    ));
    Described {
        findings,
        sections,
        vitals: vec![
            count("Ready", ready, desired, true),
            count("Updated", updated, desired, false),
        ],
        ..Described::default()
    }
}

/// A StatefulSet's claim templates, as kubectl's
/// `describeVolumeClaimTemplates` prints them.
fn claim_templates(templates: &Value) -> Option<Section> {
    let rows: Vec<Vec<Shown>> = templates
        .as_array()?
        .iter()
        .map(|claim| {
            let spec = &claim["spec"];
            let modes: Vec<&str> = spec["accessModes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            vec![
                plain(claim["metadata"]["name"].as_str().unwrap_or_default()),
                plain(text(&spec["storageClassName"]).unwrap_or_else(|| "default".to_owned())),
                plain(
                    text(&spec["resources"]["requests"]["storage"])
                        .unwrap_or_else(|| "default".to_owned()),
                ),
                plain(modes.join(",")),
            ]
        })
        .collect();
    let count = rows.len();
    (!rows.is_empty()).then(|| Section {
        summary: Summary::default().count(count, "claim").done(),
        ..section(
            "core.claims",
            "Volume claims",
            vec![Block::Table {
                columns: ["Name", "Storage class", "Capacity", "Access modes"]
                    .map(str::to_owned)
                    .to_vec(),
                rows,
            }],
        )
    })
}

pub(crate) fn daemon_set(input: &Input<'_>) -> Described {
    let object = input.object;
    let spec = &object["spec"];
    let status = &object["status"];
    let namespace = text(&object["metadata"]["namespace"]);
    let uid = text(&object["metadata"]["uid"]).unwrap_or_default();
    let number = |key: &str| status[key].as_u64().unwrap_or_default();
    let desired = number("desiredNumberScheduled");
    let ready = number("numberReady");
    let updated = number("updatedNumberScheduled");
    let misscheduled = number("numberMisscheduled");
    let mut rollout = Fields::default();
    let nodes = format!(
        "{desired} desired | {} current | {ready} ready | {updated} up-to-date | {} available",
        number("currentNumberScheduled"),
        number("numberAvailable"),
    );
    rollout.add("Nodes", plain(nodes));
    if misscheduled > 0 {
        rollout.add(
            "Misscheduled",
            toned(misscheduled.to_string(), Tone::Warning),
        );
    }
    let mut strategy = Fields::default();
    strategy.maybe(
        "Selector",
        crate::show::selector(&spec["selector"]).map(code),
    );
    strategy.maybe(
        "Update strategy",
        strategy_of(&spec["updateStrategy"]).map(plain),
    );
    strategy.scalar("Min ready seconds", &spec["minReadySeconds"]);
    strategy.scalar("Revision history limit", &spec["revisionHistoryLimit"]);
    let mut findings: Vec<Finding> = failing_pods(input, &uid)
        .into_iter()
        .chain(short(ready, desired))
        .collect();
    let about_pods = findings.len();
    if misscheduled > 0 {
        findings.push(Finding {
            logs: None,
            tone: Tone::Warning,
            title: "Some of its pods run where they should not".to_owned(),
            detail: vec![span(&format!(
                "{misscheduled} nodes run a pod that its node selector or tolerations exclude."
            ))],
            message: None,
        });
    }
    let (summary, tone) = said(findings.get(about_pods), || {
        Summary::default()
            .part(format!("{updated}/{desired} updated"))
            .done()
    });
    let mut sections = vec![
        Section {
            summary,
            tone,
            ..section(
                ROLLOUT,
                "Rollout",
                vec![Block::Fields { fields: rollout.0 }],
            )
        },
        pods(
            namespace.as_deref(),
            vec![uid],
            ready,
            desired,
            findings.first().filter(|_| about_pods > 0),
        ),
        template::section(&spec["template"], namespace.as_deref()),
        strategy_section(strategy, text(&spec["updateStrategy"]["type"]), None, false),
    ];
    sections.extend(changes::writers(object));
    Described {
        findings,
        sections,
        vitals: vec![
            count("Ready", ready, desired, true),
            count("Updated", updated, desired, false),
        ],
        ..Described::default()
    }
}
