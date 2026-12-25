//! The health of each row (ARCHITECTURE 3.4): from the row's own cells for the kinds whose cells
//! say it, and for the kinds that own pods from the pods of the row's workload, which their list
//! joins: `failing` where one fails, `pending` where one waits or the row's Ready says that pods
//! are short, else `healthy`; none in a namespace whose pods the cluster refused where the row's
//! own columns say none.

use std::sync::Arc;

use twigo_ipc::{PodCounts, PodsJoin, RowHealth};
use twigo_kinds::pod;

use super::QueryView;
use crate::hub::{Delta, JoinRead};
use crate::owners::{Changed, Owners, Standing, controller};
use crate::store::RowKey;
use crate::table::{Cell, Column, ColumnKind, Row, ratio};

pub(super) const READY: &str = "Ready";
pub(super) const STATUS: &str = "Status";
const TYPE: &str = "Type";

/// What the rows of a resource say of their health.
#[derive(Debug, Clone, Copy)]
pub(super) enum Rule {
    /// A pod's Status and Ready say it.
    Pod,
    /// The row's cell of one column says it.
    Cell {
        column: &'static str,
        health: fn(&str) -> RowHealth,
        /// An annotated list says a second line under a row that fails or waits.
        second_line: bool,
    },
    /// The pods the list joins say it, and the row how many it wants.
    Wants(Wanted),
}

/// Where a row says how many pods it wants and how many of them are ready.
#[derive(Debug, Clone, Copy)]
pub(super) enum Wanted {
    /// Ready, as `ready/wanted`.
    Ratio,
    /// The numbers of Desired and Ready.
    Desired,
}

const NODE: Rule = Rule::Cell {
    column: STATUS,
    health: node,
    second_line: false,
};
const RELEASE: Rule = Rule::Cell {
    column: STATUS,
    health: release,
    second_line: false,
};
const EVENT: Rule = Rule::Cell {
    column: TYPE,
    health: event,
    second_line: true,
};

const RULES: &[(&str, &str, Rule)] = &[
    ("", "pods", Rule::Pod),
    ("", "nodes", NODE),
    ("helm.sh", "releases", RELEASE),
    ("", "events", EVENT),
    ("events.k8s.io", "events", EVENT),
    ("apps", "deployments", Rule::Wants(Wanted::Ratio)),
    ("apps", "statefulsets", Rule::Wants(Wanted::Ratio)),
    ("apps", "daemonsets", Rule::Wants(Wanted::Desired)),
    ("apps", "replicasets", Rule::Wants(Wanted::Desired)),
];

pub(super) fn rule(group: &str, resource: &str) -> Option<Rule> {
    RULES
        .iter()
        .find(|(of, plural, _)| *of == group && *plural == resource)
        .map(|(_, _, rule)| *rule)
}

fn node(status: &str) -> RowHealth {
    if status.starts_with("NotReady") || status.starts_with("Unknown") {
        RowHealth::Failing
    } else {
        RowHealth::Healthy
    }
}

/// Helm's words (`twigo_helm::Status`), and `unreadable`, which the releases list gives one it
/// cannot decode. A word that is none of these waits, as `unknown` and the `pending-` ones do.
fn release(status: &str) -> RowHealth {
    match status {
        "deployed" => RowHealth::Healthy,
        "failed" | "unreadable" => RowHealth::Failing,
        "superseded" | "uninstalled" => RowHealth::Finished,
        _ => RowHealth::Pending,
    }
}

fn event(kind: &str) -> RowHealth {
    if kind == "Warning" {
        RowHealth::Pending
    } else {
        RowHealth::Healthy
    }
}

/// Where the health of a list's rows comes from, resolved against the server's columns.
#[derive(Debug, Clone, Copy)]
pub(super) enum HealthFrom {
    Pod {
        status: usize,
        ready: Option<usize>,
    },
    Cell {
        at: usize,
        health: fn(&str) -> RowHealth,
        second_line: bool,
    },
    Joined,
}

impl HealthFrom {
    /// None where the list has no Health column: a list with a `rule` of its own has one where
    /// the server has the rule's column; any other one where it reads the pods it joins, or
    /// without them where its rows say how many are ready of how many are wanted.
    pub(super) fn of(
        rule: Option<Rule>,
        server: &[Column],
        joins: Option<&PodsJoin>,
    ) -> Option<Self> {
        let text = |name: &str| {
            server
                .iter()
                .position(|column| &*column.name == name && column.kind == ColumnKind::String)
        };
        match rule {
            Some(Rule::Pod) => Some(HealthFrom::Pod {
                status: text(STATUS)?,
                ready: text(READY),
            }),
            Some(Rule::Cell {
                column,
                health,
                second_line,
            }) => Some(HealthFrom::Cell {
                at: text(column)?,
                health,
                second_line,
            }),
            Some(Rule::Wants(_)) | None => match joins? {
                _ if server.is_empty() => None,
                PodsJoin::Read | PodsJoin::RefusedIn { .. } => Some(HealthFrom::Joined),
                PodsJoin::PastShare | PodsJoin::Refused { .. } => {
                    text(READY).map(|_| HealthFrom::Joined)
                }
            },
        }
    }

    /// The health that the row's own cells say; none where they do not say it.
    pub(super) fn own(self, row: &Row) -> Option<RowHealth> {
        let text = |at: usize| match row.cells.get(at) {
            Some(Cell::Text(text)) => Some(&**text),
            _ => None,
        };
        match self {
            HealthFrom::Pod { status, ready } => Some(pod::health(
                text(status)?,
                ready.and_then(text).and_then(ratio),
            )),
            HealthFrom::Cell { at, health, .. } => text(at).map(health),
            HealthFrom::Joined => None,
        }
    }
}

/// Where a row's health stands in the order of the worst first: one not known comes last.
pub(super) fn rank(health: Option<RowHealth>) -> u8 {
    health.map_or(4, |health| health as u8)
}

/// What the Health cell says.
pub(super) fn word(health: RowHealth) -> &'static str {
    match health {
        RowHealth::Failing => "failing",
        RowHealth::Pending => "pending",
        RowHealth::Healthy => "healthy",
        RowHealth::Finished => "finished",
    }
}

pub(super) struct Pods {
    owners: Owners,
    state: PodsJoin,
}

impl Pods {
    pub(super) fn owners(&self) -> &Owners {
        &self.owners
    }
}

impl QueryView {
    /// The list joins the pods of its rows, as a Health column laid out when its columns come,
    /// or of a pods list the ReplicaSets of its pods, which it says nothing of: called on a view
    /// that holds none yet.
    pub fn joining(&mut self) {
        if self.spec.is_pods() {
            return;
        }
        self.pods = Some(Pods {
            owners: Owners::default(),
            state: PodsJoin::Read,
        });
    }

    /// Whether the list reads what it joins now: a pods list only while it is grouped by
    /// workload.
    pub fn reads_join(&self) -> bool {
        !self.spec.is_pods() || self.spec.groups_by_workload()
    }

    /// Whether the list reads the pods of its rows, and why not, as the webview is told.
    pub(super) fn joined(&self) -> Option<&PodsJoin> {
        self.pods.as_ref().map(|pods| &pods.state)
    }

    pub(super) fn health_of(&self, row: &Row) -> Option<RowHealth> {
        let from = self.layout.health?;
        let HealthFrom::Joined = from else {
            return from.own(row);
        };
        let pods = self.pods.as_ref()?;
        if let Some(ended) = self.layout.ended(row) {
            return Some(ended);
        }
        match (self.standing(row), self.layout.short(row)) {
            (Some(Standing::Failing), _) => Some(RowHealth::Failing),
            (Some(Standing::Waiting), _) | (None, Some(true)) => Some(RowHealth::Pending),
            (None, None) if refused_in(&pods.state, row) => None,
            (None, _) => Some(RowHealth::Healthy),
        }
    }

    /// What the worst of the pods of a row's workload does, where the list joins them.
    fn standing(&self, row: &Row) -> Option<Standing> {
        let uid = row.meta.uid.as_deref()?;
        self.pods.as_ref()?.owners.standing(uid)
    }

    /// Whether a row of this health fails or waits and has something to say under its name: of
    /// itself, or of a pod of its workload. A pod under its workload has not, whose line says it.
    pub(super) fn second_line(&self, row: &Row, health: Option<RowHealth>) -> bool {
        if !matches!(health, Some(RowHealth::Failing | RowHealth::Pending)) {
            return false;
        }
        match self.layout.health {
            Some(HealthFrom::Pod { .. }) => !self.layout.by_workload,
            Some(HealthFrom::Cell { second_line, .. }) => second_line,
            Some(HealthFrom::Joined) => self.standing(row).is_some(),
            None => false,
        }
    }

    /// How the pods of a row of a kind with pods stand: those ready healthy, of the missing as
    /// many failing as fail, and the rest pending; none where it wants none.
    pub(super) fn pods_of(&self, row: &Row) -> Option<PodCounts> {
        let pods = self.pods.as_ref()?;
        let (ready, wanted) = self.layout.wanted(row)?;
        if wanted == 0 {
            return None;
        }
        let tally = row
            .meta
            .uid
            .as_deref()
            .and_then(|uid| pods.owners.tally(uid));
        let missing = wanted.saturating_sub(ready);
        let failing = u64::from(tally.map_or(0, |tally| tally.failing)).min(missing);
        let count = |pods: u64| u32::try_from(pods).unwrap_or(u32::MAX);
        Some(PodCounts {
            failing: count(failing),
            pending: count(missing - failing),
            healthy: count(ready),
            finished: 0,
        })
    }

    /// What its pods and ReplicaSets changed: the rows whose workloads' pods now say another
    /// health are placed again, and every row where whether and where the pods are read changed,
    /// the column coming or going with it.
    pub fn join(&mut self, read: JoinRead) {
        if self.spec.is_pods() {
            if let Some(delta) = &read.replica_sets {
                self.follow(delta);
            }
            return;
        }
        let Some(pods) = &mut self.pods else {
            return;
        };
        let mut changed = Changed::new();
        if let Some(delta) = &read.replica_sets {
            changed.extend(pods.owners.replica_sets(delta));
        }
        if let Some(delta) = &read.pods {
            changed.extend(pods.owners.pods(delta));
        }
        if pods.state != read.state {
            pods.state = read.state;
            self.dirty = true;
            self.rebuild();
            return;
        }
        // A row's pod counts change with its tally, its health and its place staying.
        self.dirty |= !changed.is_empty();
        for uid in changed {
            let key = RowKey::Uid(uid);
            let Some(tracked) = self.rows.get(&key) else {
                continue;
            };
            let health = self.health_of(&tracked.row);
            let lined = self.spec.annotated && self.second_line(&tracked.row, health);
            if tracked.health == health && tracked.lined == lined {
                continue;
            }
            self.place_one(&key);
        }
    }

    /// Takes in what changed in the ReplicaSets of a pods list grouped by workload: the pods of
    /// those that came, went, or changed their controller, their revision or whether they replace
    /// are placed again.
    fn follow(&mut self, delta: &Delta<Row>) {
        let named: Vec<Box<str>> = match delta {
            Delta::Reset { .. } => self.made.keys().cloned().collect(),
            Delta::Changed { upserted, removed } => upserted
                .iter()
                .filter_map(|row| row.meta.uid.as_deref())
                .chain(removed.iter().filter_map(|key| match key {
                    RowKey::Uid(uid) => Some(&**uid),
                    RowKey::Name { .. } => None,
                }))
                .filter(|uid| self.made.contains_key(*uid))
                .map(Box::from)
                .collect(),
        };
        let said = |view: &Self, uid: &str| {
            view.replica_sets.replica_set(uid).map(|row| {
                let of = controller(&row.meta).map(str::to_owned);
                let revision = view.replica_sets.revision(row);
                (of, view.replica_sets.complete(uid), revision)
            })
        };
        let before: Vec<_> = named.iter().map(|uid| said(self, uid)).collect();
        self.replica_sets.replica_sets(delta);
        for (uid, before) in named.iter().zip(before) {
            if said(self, uid) != before {
                let keys: Vec<RowKey> = self.made[uid].iter().cloned().collect();
                for key in keys {
                    self.place_one(&key);
                }
            }
        }
    }

    fn place_one(&mut self, key: &RowKey) {
        let Some(tracked) = self.rows.get(key) else {
            return;
        };
        let row = Arc::clone(&tracked.row);
        let sample = self.remove(key);
        self.insert(row, sample);
        self.dirty = true;
    }
}

/// The row is of a namespace whose pods the cluster refused while it answered in others.
fn refused_in(state: &PodsJoin, row: &Row) -> bool {
    let PodsJoin::RefusedIn { namespaces, .. } = state else {
        return false;
    };
    row.meta
        .namespace
        .as_deref()
        .is_some_and(|namespace| namespaces.iter().any(|name| name == namespace))
}
