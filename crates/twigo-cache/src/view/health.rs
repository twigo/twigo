//! The health of each row (ARCHITECTURE 3.4): from the row's own cells for the kinds whose cells
//! say it, and for the kinds that own pods from the pods of the row's workload, which their list
//! joins: `failing` where one fails, `pending` where one waits or the row says that pods are
//! short, else `healthy`; none in a namespace whose pods the cluster refused where the row's own
//! columns say none. A kind the core has no rule for takes an extension's, where one says it.
//! A list reads this of its rows, and so does what keeps no list, through a [`Judge`].

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;
use twigo_extension::HealthRule;
use twigo_ipc::{HealthUnread, PodCounts, PodsJoin, RowHealth};

use super::QueryView;
use crate::hub::{Delta, JoinRead, Through};
use crate::owners::{Changed, Owners, PodCells, READY, STATUS, Standing, controller};
use crate::store::RowKey;
use crate::table::{Cell, Column, ColumnKind, Row, ratio};

const TYPE: &str = "Type";
/// The column that holds how many replicas a DaemonSet or a ReplicaSet wants.
const DESIRED: &str = "Desired";
/// What a Job's Status reads once it ran to completion or failed (`printJob` in kubernetes
/// v1.37.3).
const COMPLETE: &str = "Complete";
const FAILED: &str = "Failed";

/// What the rows of a resource say of their health.
#[derive(Debug, Clone)]
pub(super) enum Rule {
    /// A pod's Status, Ready and readiness gates say it.
    Pod,
    /// The row's cell of one column says it.
    Cell {
        column: &'static str,
        health: fn(&str) -> RowHealth,
        /// An annotated list says a second line under a row that fails or waits.
        second_line: bool,
    },
    /// The pods the list joins say it, and the row how many it wants, and how many are ready, of
    /// which some kinds count a pod that stops.
    Wants { wanted: Wanted, stopping: bool },
    /// An extension says it, of a kind the core has no rule for.
    Told(Arc<HealthRule>),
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

/// The StatefulSet and DaemonSet controllers count a pod that stops as ready while it is
/// (kubernetes v1.37.0, `pkg/controller/statefulset/stateful_set_control.go` and
/// `pkg/controller/daemon/daemon_controller.go`), those of ReplicaSets only pods that stay.
const fn wants(wanted: Wanted, stopping: bool) -> Rule {
    Rule::Wants { wanted, stopping }
}

const RULES: &[(&str, &str, Rule)] = &[
    ("", "pods", Rule::Pod),
    ("", "nodes", NODE),
    ("helm.sh", "releases", RELEASE),
    ("", "events", EVENT),
    ("events.k8s.io", "events", EVENT),
    ("apps", "deployments", wants(Wanted::Ratio, false)),
    ("apps", "statefulsets", wants(Wanted::Ratio, true)),
    ("apps", "daemonsets", wants(Wanted::Desired, true)),
    ("apps", "replicasets", wants(Wanted::Desired, false)),
];

pub(super) fn rule(group: &str, resource: &str) -> Option<Rule> {
    RULES
        .iter()
        .find(|(of, plural, _)| *of == group && *plural == resource)
        .map(|(_, _, rule)| rule.clone())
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
#[derive(Debug, Clone)]
pub(super) enum HealthFrom {
    Pod(PodCells),
    Cell {
        at: usize,
        health: fn(&str) -> RowHealth,
        second_line: bool,
    },
    Joined,
    /// An extension's rule over the cells of these columns, each under its name.
    Told {
        rule: Arc<HealthRule>,
        cells: Arc<[(Box<str>, usize)]>,
    },
}

impl HealthFrom {
    /// None where the list has no Health column: a list with a `rule` of its own has one where
    /// the server has the rule's column; any other one where it reads the pods it joins, or
    /// without them where its rows say how many are ready of how many are wanted, as `counted`
    /// says; and one that joins none where an extension tells its health, once it has columns.
    pub(super) fn of(
        rule: Option<&Rule>,
        server: &[Column],
        joins: Option<&PodsJoin>,
        counted: bool,
    ) -> Option<Self> {
        let text = |name: &str| {
            server
                .iter()
                .position(|column| &*column.name == name && column.kind == ColumnKind::String)
        };
        match rule {
            Some(Rule::Pod) => {
                text(STATUS)?;
                Some(HealthFrom::Pod(PodCells::of(server)))
            }
            Some(&Rule::Cell {
                column,
                health,
                second_line,
            }) => Some(HealthFrom::Cell {
                at: text(column)?,
                health,
                second_line,
            }),
            _ if server.is_empty() => None,
            Some(Rule::Wants { .. } | Rule::Told(_)) | None => match (joins, rule) {
                (Some(PodsJoin::Read | PodsJoin::RefusedIn { .. }), _) => Some(HealthFrom::Joined),
                (Some(PodsJoin::PastShare | PodsJoin::Refused { .. }), _) => {
                    counted.then_some(HealthFrom::Joined)
                }
                (None, Some(Rule::Told(rule))) => Some(HealthFrom::Told {
                    rule: Arc::clone(rule),
                    cells: named(server),
                }),
                (None, _) => None,
            },
        }
    }

    /// The health that the row's own cells say; none where they do not say it, and for an
    /// extension's rule, which may fail and is asked as the row is placed.
    pub(super) fn own(&self, row: &Row) -> Option<RowHealth> {
        match self {
            HealthFrom::Pod(cells) => cells.health(row),
            HealthFrom::Cell { at, health, .. } => match row.cells.get(*at) {
                Some(Cell::Text(text)) => Some(health(text)),
                _ => None,
            },
            HealthFrom::Joined | HealthFrom::Told { .. } => None,
        }
    }

    /// The health of a row: what its own cells say, or of a kind that joins pods, what `pods` say
    /// of its workload and whether they are read. None where that is not known, and for an
    /// extension's rule, which [`Told`] asks.
    fn health(
        &self,
        cells: &Cells,
        row: &Row,
        pods: Option<(&Owners, &PodsJoin)>,
    ) -> Option<RowHealth> {
        let HealthFrom::Joined = self else {
            return self.own(row);
        };
        let (owners, state) = pods?;
        if let Some(ended) = cells.ended(row) {
            return Some(ended);
        }
        match (standing(owners, row), cells.short(row)) {
            (Some(Standing::Failing), _) => Some(RowHealth::Failing),
            (Some(Standing::Waiting), _) | (None, Some(true)) => Some(RowHealth::Pending),
            (None, None) if refused_in(state, row) => None,
            (None, _) => Some(RowHealth::Healthy),
        }
    }

    /// The word the list prints for that health: the cell it is read from, or of a kind that wants
    /// pods how many are ready of how many. An extension's rule reads no one cell.
    fn word(&self, cells: &Cells, row: &Row) -> Option<String> {
        match self {
            HealthFrom::Pod(pod) => pod.status(row).map(str::to_owned),
            HealthFrom::Cell { at, .. } => match row.cells.get(*at) {
                Some(Cell::Text(text)) => Some(text.to_string()),
                _ => None,
            },
            HealthFrom::Joined => cells
                .wanted(row)
                .map(|(ready, wanted)| format!("{ready}/{wanted}"))
                .or_else(|| cells.status(row).map(str::to_owned)),
            HealthFrom::Told { .. } => None,
        }
    }
}

/// What the worst of the pods of a row's workload does.
fn standing(owners: &Owners, row: &Row) -> Option<Standing> {
    owners.standing(row.meta.uid.as_deref()?)
}

/// Where a row of a kind with pods says how they stand: its Status, and how many are ready of how
/// many it wants.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Cells {
    status: Option<usize>,
    /// Where it says how many are ready and, unless that cell says both, how many it wants.
    wanted: Option<(usize, Option<usize>)>,
}

impl Cells {
    pub(super) fn of(rule: Option<&Rule>, server: &[Column]) -> Self {
        let of_kind = |name: &str, kind| {
            server
                .iter()
                .position(|column| &*column.name == name && column.kind == kind)
        };
        let number = |name| of_kind(name, ColumnKind::Integer);
        let wanted = match rule {
            Some(Rule::Wants { wanted, .. }) => match wanted {
                Wanted::Ratio => of_kind(READY, ColumnKind::String).map(|ready| (ready, None)),
                Wanted::Desired => number(READY).zip(number(DESIRED).map(Some)),
            },
            _ => None,
        };
        Self {
            status: of_kind(STATUS, ColumnKind::String),
            wanted,
        }
    }

    pub(super) fn status<'a>(&self, row: &'a Row) -> Option<&'a str> {
        match row.cells.get(self.status?)? {
            Cell::Text(status) => Some(status),
            _ => None,
        }
    }

    /// Whether the list's rows say how many pods they want.
    pub(super) fn counted(&self) -> bool {
        self.wanted.is_some()
    }

    /// How many of the pods a row wants are ready, of how many; none for a kind without pods.
    pub(super) fn wanted(&self, row: &Row) -> Option<(u64, u64)> {
        let (ready, wanted) = self.wanted?;
        match wanted {
            None => match row.cells.get(ready)? {
                Cell::Text(text) => ratio(text),
                _ => None,
            },
            Some(wanted) => match (row.cells.get(ready)?, row.cells.get(wanted)?) {
                (Cell::Int(ready), Cell::Int(wanted)) => {
                    Some((u64::try_from(*ready).ok()?, u64::try_from(*wanted).ok()?))
                }
                _ => None,
            },
        }
    }

    /// Whether the row says that fewer pods are ready than it wants, none where the list's rows
    /// do not say how many they want.
    pub(super) fn short(&self, row: &Row) -> Option<bool> {
        self.wanted?;
        let short = self
            .wanted(row)
            .is_some_and(|(ready, wanted)| ready < wanted);
        Some(short)
    }

    /// The health the row's Status says its object ended in, whatever pods of its tries are
    /// left: finished once it ran to completion, failing once it failed, as the job controller
    /// deletes the pods that still run when it fails a Job.
    pub(super) fn ended(&self, row: &Row) -> Option<RowHealth> {
        match self.status(row) {
            Some(COMPLETE) => Some(RowHealth::Finished),
            Some(FAILED) => Some(RowHealth::Failing),
            _ => None,
        }
    }
}

/// What a list of a resource says of each of its rows, for a reader that keeps no list of them, as
/// an object's tree does: the health, by the core's rule or else an extension's, and the word
/// beside it.
pub struct Judge {
    rule: Option<Rule>,
    through: Option<Through>,
    columns: Arc<[Column]>,
    /// Whether the pods of a kind that joins them are read.
    pods: Option<PodsJoin>,
    cells: Cells,
    from: Option<HealthFrom>,
    told: Told,
    /// What an extension's rule answered of each row, by uid, with the row it was asked of.
    asked: HashMap<Arc<str>, (Arc<Row>, Option<RowHealth>)>,
}

impl Judge {
    /// None where a list of the resource has no health: neither the core nor `told`, the rule of
    /// an extension, has one for it, and it joins no pods.
    pub fn new(group: &str, plural: &str, told: Option<Arc<HealthRule>>) -> Option<Self> {
        let rule = rule(group, plural).or_else(|| told.map(Rule::Told));
        let through = Through::of(group, plural);
        (rule.is_some() || through.is_some()).then(|| Self {
            rule,
            through,
            columns: Arc::default(),
            pods: None,
            cells: Cells::default(),
            from: None,
            told: Told::default(),
            asked: HashMap::new(),
        })
    }

    /// How the resource's rows reach the pods their health is read from, none where they read
    /// none.
    pub fn through(&self) -> Option<Through> {
        self.through
    }

    /// Takes the rule that the extensions in use give the resource, where it is another one and
    /// the core has none for it, as [`QueryView::told_by`] does.
    pub fn told_by(&mut self, told: Option<Arc<HealthRule>>) {
        if same_rule(self.rule.as_ref(), told.as_ref()) {
            return;
        }
        self.rule = told.map(Rule::Told);
        self.told = Told::default();
        self.asked.clear();
        self.resolve();
    }

    /// Takes the columns of the rows, and whether the pods they join are read, none for rows that
    /// join none.
    pub fn follow(&mut self, columns: Option<Arc<[Column]>>, pods: Option<PodsJoin>) {
        let columns = columns.filter(|columns| !Arc::ptr_eq(columns, &self.columns));
        if columns.is_none() && self.pods == pods {
            return;
        }
        if let Some(columns) = columns {
            self.columns = columns;
            self.asked.clear();
        }
        self.pods = pods;
        self.resolve();
    }

    fn resolve(&mut self) {
        self.cells = Cells::of(self.rule.as_ref(), &self.columns);
        self.from = HealthFrom::of(
            self.rule.as_ref(),
            &self.columns,
            self.pods.as_ref(),
            self.cells.counted(),
        );
    }

    /// The health of a row and the word its list prints for it, `owners` holding the pods its
    /// workload's health is read from. An extension's rule is asked once of a row until it
    /// changes, and no more once it ran out of its budget.
    pub fn of(&mut self, row: &Arc<Row>, owners: &Owners) -> (Option<RowHealth>, Option<String>) {
        let Some(from) = &self.from else {
            return (None, None);
        };
        let health = match (from, &row.meta.uid) {
            (HealthFrom::Told { rule, cells }, Some(uid)) => match self.asked.get(uid) {
                Some((asked, health)) if Arc::ptr_eq(asked, row) => *health,
                _ => {
                    let health = self.told.ask(rule, cells, &row.cells);
                    self.asked
                        .insert(Arc::clone(uid), (Arc::clone(row), health));
                    health
                }
            },
            _ => {
                let pods = self.pods.as_ref().map(|state| (owners, state));
                from.health(&self.cells, row, pods)
            }
        };
        (health, from.word(&self.cells, row))
    }

    /// Lets go of what was answered of the rows that `shown` no longer names.
    pub fn retain(&mut self, shown: impl Fn(&str) -> bool) {
        self.asked.retain(|uid, _| shown(uid));
    }

    /// What an extension's rule could not tell of the rows asked, as [`QueryView::health_unread`]
    /// says it of a list's.
    pub fn health_unread(&mut self) -> Option<HealthUnread> {
        let Some(Rule::Told(rule)) = &self.rule else {
            return None;
        };
        let rows = self
            .asked
            .values()
            .filter(|(_, health)| health.is_none())
            .count();
        if rows == 0 {
            self.told.forget_why();
        }
        self.told
            .unread_of(rule, u32::try_from(rows).unwrap_or(u32::MAX))
    }

    #[cfg(test)]
    pub(super) fn evaluations(&self) -> u32 {
        self.told.evaluations
    }
}

/// Whether the rule of an extension, `told`, leaves `held` as it is: the core's rule stands
/// whatever an extension says.
fn same_rule(held: Option<&Rule>, told: Option<&Arc<HealthRule>>) -> bool {
    match (held, told) {
        (Some(Rule::Told(held)), Some(told)) => Arc::ptr_eq(held, told),
        (Some(Rule::Told(_)), None) => false,
        (Some(_), _) => true,
        (None, told) => told.is_none(),
    }
}

/// The cells an extension's rule sees, by their columns' names: all the server prints but those
/// that print an age.
pub(super) fn named(server: &[Column]) -> Arc<[(Box<str>, usize)]> {
    server
        .iter()
        .enumerate()
        .filter(|(_, column)| {
            !matches!(column.kind, ColumnKind::Age | ColumnKind::Annotation)
                && !column.prints_duration
        })
        .map(|(at, column)| (column.name.clone(), at))
        .collect()
}

/// What an extension's rule came to on the rows the view holds.
#[derive(Debug, Default)]
pub(super) struct Told {
    /// The rows it told no health of.
    unread: u32,
    /// Why, of one of them.
    message: Option<String>,
    /// It ran out of its budget, so it is asked of no further row.
    spent: bool,
    /// How often the rule was evaluated.
    #[cfg(test)]
    evaluations: u32,
}

impl Told {
    pub(super) fn ask(
        &mut self,
        rule: &HealthRule,
        cells: &[(Box<str>, usize)],
        row: &[Cell],
    ) -> Option<RowHealth> {
        if !self.spent {
            #[cfg(test)]
            {
                self.evaluations += 1;
            }
            let values: Vec<Value> = cells
                .iter()
                .map(|&(_, at)| row.get(at).map_or(Value::Null, json))
                .collect();
            let named = cells.iter().map(|(name, _)| &**name).zip(&values);
            match rule.of(named) {
                Ok(health) => return Some(health),
                Err(fault) if fault.spent => {
                    self.spent = true;
                    self.message = Some(format!(
                        "{}; Twigo asks no further row until the extension changes",
                        fault.message
                    ));
                }
                Err(fault) => {
                    self.message.get_or_insert(fault.message);
                }
            }
        }
        None
    }

    /// What `rule` could not tell of `rows` rows, none where there are none.
    fn unread_of(&self, rule: &HealthRule, rows: u32) -> Option<HealthUnread> {
        (rows > 0).then(|| HealthUnread {
            rows,
            extension: rule.extension_title.to_string(),
            message: self.message.clone().unwrap_or_default(),
        })
    }

    /// Takes back a row it told no health of.
    pub(super) fn forget_one(&mut self) {
        self.unread -= 1;
        if self.unread == 0 && !self.spent {
            self.message = None;
        }
    }

    /// Takes back every row, to count them as they are placed again.
    pub(super) fn clear(&mut self) {
        self.unread = 0;
    }

    /// Forgets why, as the rows it was said of go, unless the rule ran out.
    pub(super) fn forget_why(&mut self) {
        if !self.spent {
            self.message = None;
        }
    }
}

/// A cell as an extension's expressions see it, an empty one as `null`.
fn json(cell: &Cell) -> Value {
    match cell {
        Cell::Bool(value) => (*value).into(),
        Cell::Int(value) => (*value).into(),
        Cell::Number(value) => (*value).into(),
        Cell::Text(text) if !text.is_empty() => Value::String(text.to_string()),
        Cell::Text(_) | Cell::Null | Cell::Age => Value::Null,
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
    /// The pods have listed, so that a row with none that fails or waits is known to have none.
    listed: bool,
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
            listed: false,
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

    /// Takes the rule that the extensions in use give the list's rows, where it is another one
    /// and the core has none for them: every row's health is told anew, and the Health column
    /// comes or goes with it.
    pub fn told_by(&mut self, rule: Option<Arc<HealthRule>>) {
        if same_rule(self.spec.health.as_ref(), rule.as_ref()) {
            return;
        }
        self.spec.health = rule.map(Rule::Told);
        self.told = Told::default();
        for tracked in self.rows.values_mut() {
            tracked.told = false;
        }
        self.dirty = true;
        self.rebuild();
    }

    /// What the extension's rule could not tell, none where it told every row.
    pub(super) fn health_unread(&self) -> Option<HealthUnread> {
        let Some(Rule::Told(rule)) = &self.spec.health else {
            return None;
        };
        self.told.unread_of(rule, self.told.unread)
    }

    /// The health of a row as it is placed, and whether an extension's rule answered it. The
    /// rule is asked once of a row: `answered` is what it said of one that is placed again.
    pub(super) fn placed_health(
        &mut self,
        row: &Row,
        answered: Option<Option<RowHealth>>,
    ) -> (Option<RowHealth>, bool) {
        let Some(HealthFrom::Told { rule, cells }) = &self.layout.health else {
            return (self.health_of(row), false);
        };
        let health = answered.unwrap_or_else(|| self.told.ask(rule, cells, &row.cells));
        self.told.unread += u32::from(health.is_none());
        (health, true)
    }

    pub(super) fn health_of(&self, row: &Row) -> Option<RowHealth> {
        let from = self.layout.health.as_ref()?;
        let pods = self.pods.as_ref().map(|pods| (&pods.owners, &pods.state));
        from.health(&self.layout.cells, row, pods)
    }

    /// What the worst of the pods of a row's workload does, where the list joins them.
    fn standing(&self, row: &Row) -> Option<Standing> {
        standing(&self.pods.as_ref()?.owners, row)
    }

    /// Whether a row of this health fails or waits and has something to say under its name: of
    /// itself, of a pod of its workload, or, where its pods are short and none of them fails or
    /// waits, of its owner's events. A pod under its workload has not, whose line says it.
    pub(super) fn second_line(&self, row: &Row, health: Option<RowHealth>) -> bool {
        if !matches!(health, Some(RowHealth::Failing | RowHealth::Pending)) {
            return false;
        }
        match self.layout.health {
            Some(HealthFrom::Pod(_)) => !self.layout.by_workload,
            Some(HealthFrom::Cell { second_line, .. }) => second_line,
            Some(HealthFrom::Joined) => {
                self.standing(row).is_some() || self.short_of_read_pods(row)
            }
            Some(HealthFrom::Told { .. }) | None => false,
        }
    }

    /// The row wants more pods than it has ready, and its pods are read.
    fn short_of_read_pods(&self, row: &Row) -> bool {
        let read = self.pods.as_ref().is_some_and(|pods| {
            pods.listed
                && match &pods.state {
                    PodsJoin::Read => true,
                    PodsJoin::RefusedIn { .. } => !refused_in(&pods.state, row),
                    PodsJoin::PastShare | PodsJoin::Refused { .. } => false,
                }
        });
        read && self.layout.cells.short(row) == Some(true)
    }

    /// How the pods of a row of a kind with pods stand: those ready healthy, less those that stop
    /// where the row counts them ready too, which only its pods past what it wants tell; those
    /// that fail failing, and as many pending as wait or, where that is more, as are missing from
    /// what the row wants; none where all are zero.
    pub(super) fn pods_of(&self, row: &Row) -> Option<PodCounts> {
        let pods = self.pods.as_ref()?;
        let (ready, wanted) = self.layout.cells.wanted(row)?;
        let tally = row
            .meta
            .uid
            .as_deref()
            .and_then(|uid| pods.owners.tally(uid));
        let (failing, waiting, stopping) = tally.map_or((0, 0, 0), |tally| {
            let stopping = match self.layout.counts_stopping {
                true => tally.stopping_ready,
                false => 0,
            };
            (
                u64::from(tally.failing),
                u64::from(tally.waiting),
                u64::from(stopping),
            )
        });
        let pending = waiting.max(wanted.saturating_sub(ready).saturating_sub(failing));
        let twice = (ready + failing + pending).saturating_sub(wanted);
        let ready = ready.saturating_sub(stopping.min(twice));
        let count = |pods: u64| u32::try_from(pods).unwrap_or(u32::MAX);
        (ready > 0 || failing > 0 || pending > 0).then(|| PodCounts {
            failing: count(failing),
            pending: count(pending),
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
            // Which ReplicaSet is a Deployment's newest says whose events say why it is short.
            self.dirty |= !delta.is_empty();
        }
        if let Some(delta) = &read.pods {
            changed.extend(pods.owners.pods(delta));
        }
        let listed = pods.listed || read.settled;
        if pods.state != read.state || pods.listed != listed {
            pods.state = read.state;
            pods.listed = listed;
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
    /// are placed again where that names them another workload, and their workloads' rows made anew.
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
                    let tracked = &self.rows[&key];
                    let workload = self.workload_of(&tracked.row);
                    match &tracked.group {
                        Some(group) if workload.as_deref() == Some(&**group) => {
                            self.groups.touch(group);
                            self.dirty = true;
                        }
                        _ => self.place_one(&key),
                    }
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
        self.insert(row, sample, None);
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
