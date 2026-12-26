//! The metrics a list of pods or nodes joins to its rows: each row reads the sample of its
//! namespace and name.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use twigo_ipc::{Largest, MetricsState};

use super::QueryView;
use super::sequence::Shown;
use crate::metrics::{self, Api, Kind, Sample, Scope};
use crate::store::RowKey;

pub(super) struct Metrics {
    kind: Kind,
    reported: Option<MetricsState>,
    stale: bool,
    /// By namespace, none for a node, and name.
    pub(super) names: HashMap<Box<str>, HashMap<Box<str>, RowKey>>,
}

/// The samples of the kept rows, by how many have each, which say the largest.
#[derive(Default)]
pub(super) struct Used {
    cpu: BTreeMap<i64, u32>,
    memory: BTreeMap<i64, u32>,
}

impl Used {
    pub(super) fn add(&mut self, sample: Option<&Sample>) {
        if let Some(sample) = sample {
            *self.cpu.entry(sample.cpu).or_default() += 1;
            *self.memory.entry(sample.memory).or_default() += 1;
        }
    }

    pub(super) fn remove(&mut self, sample: Option<&Sample>) {
        let Some(sample) = sample else {
            return;
        };
        for (held, value) in [
            (&mut self.cpu, sample.cpu),
            (&mut self.memory, sample.memory),
        ] {
            if let Some(count) = held.get_mut(&value) {
                *count -= 1;
                if *count == 0 {
                    held.remove(&value);
                }
            }
        }
    }

    fn largest(&self) -> Option<Largest> {
        Some(Largest {
            cpu: *self.cpu.last_key_value()?.0,
            memory: *self.memory.last_key_value()?.0,
        })
    }
}

impl QueryView {
    /// The largest CPU and the largest Memory among the workloads of a list grouped by workload,
    /// else among its rows; none without the metric columns.
    pub(super) fn largest(&self) -> Option<Largest> {
        if !self.layout.metrics {
            return None;
        }
        if !self.layout.by_workload {
            return self.used.largest();
        }
        self.groups
            .shown()
            .filter_map(|(_, group)| group.workload.as_ref()?.sample.as_ref())
            .map(|sample| Largest {
                cpu: sample.cpu,
                memory: sample.memory,
            })
            .reduce(|a, b| Largest {
                cpu: a.cpu.max(b.cpu),
                memory: a.memory.max(b.memory),
            })
    }

    pub fn sorts_by_metric(&self) -> bool {
        self.layout.sort_metric
    }

    /// The CPU and Memory columns come and go with the API, as a change of the columns.
    pub fn set_api(&mut self, api: Api) {
        let Some(kind) = self.spec.metrics else {
            return;
        };
        let served = api.columns(kind);
        let stale = api.stale();
        match (&mut self.metrics, served) {
            (Some(metrics), true) => {
                self.dirty |= metrics.stale != stale;
                metrics.stale = stale;
            }
            (None, false) => {}
            (_, served) => {
                self.dirty = true;
                self.metrics = served.then(|| Metrics {
                    kind,
                    reported: None,
                    stale,
                    names: HashMap::new(),
                });
                self.rebuild();
            }
        }
    }

    /// The hub settled the list's all namespaces on the namespaces the person
    /// may list, so the cluster's metrics are never asked for it.
    pub fn resolved(&mut self) {
        self.spec.cluster_wide = false;
    }

    /// The namespaces of the window's rows and workloads, or every one of the list when it is
    /// sorted by a metric, which for a list of all namespaces adds the cluster: one request, with the
    /// namespaces to fall back on when it is refused (ARCHITECTURE 3.6).
    pub fn wants(&mut self, reading: bool) -> HashSet<Scope> {
        if !reading || self.rejected {
            return HashSet::new();
        }
        let sequence = self.sequence();
        let Some(metrics) = &self.metrics else {
            return HashSet::new();
        };
        if self.rows.is_empty() {
            return HashSet::new();
        }
        if metrics.kind == Kind::Nodes {
            return HashSet::from([Scope::Cluster]);
        }
        let namespaces: HashSet<&str> = if self.layout.sort_metric {
            metrics.names.keys().map(|name| &**name).collect()
        } else {
            self.windowed(&sequence)
                .into_iter()
                .filter_map(|shown| match shown {
                    Shown::Row(entry) => self.rows[&entry.row].row.meta.namespace.as_deref(),
                    Shown::Group { id, .. } => {
                        let workload = self.groups.get(id).workload.as_ref()?;
                        workload.row.meta.namespace.as_deref()
                    }
                    Shown::Caption(_) => None,
                })
                .collect()
        };
        let cluster = self.layout.sort_metric && self.spec.cluster_wide;
        namespaces
            .into_iter()
            .map(|namespace| Scope::Namespace(namespace.into()))
            .chain(cluster.then_some(Scope::Cluster))
            .collect()
    }

    pub fn samples(&mut self, update: metrics::Update) {
        if self.rejected {
            return;
        }
        let Some(metrics) = &mut self.metrics else {
            return;
        };
        let reported = update.said().or(metrics.reported);
        self.dirty |= reported != metrics.reported;
        metrics.reported = reported;
        for reset in update.resets {
            for (namespace, name, key) in self.named_in(&reset.scope) {
                self.set_sample(&key, reset.samples.get(&namespace, &name).cloned());
            }
        }
        for change in update.changes {
            let key = self
                .metrics
                .as_ref()
                .and_then(|metrics| metrics.names.get(&change.namespace)?.get(&change.name))
                .cloned();
            if let Some(key) = key {
                self.set_sample(&key, change.sample);
            }
        }
    }

    /// Gives the rows that entered the index since the last call the sample the poller already
    /// holds, which it tells no more of until it changes.
    pub fn sample_entered(&mut self, held: impl Fn(&str, &str) -> Option<Arc<Sample>>) {
        for key in std::mem::take(&mut self.entered) {
            let Some(tracked) = self
                .rows
                .get(&key)
                .filter(|tracked| tracked.sample.is_none())
            else {
                continue;
            };
            let found = held(
                tracked.row.meta.namespace.as_deref().unwrap_or_default(),
                &tracked.row.meta.name,
            )
            .filter(|found| found.taken_since(tracked.row.meta.created));
            if found.is_some() {
                self.set_sample(&key, found);
            }
        }
    }

    fn named_in(&self, scope: &Scope) -> Vec<(Box<str>, Box<str>, RowKey)> {
        let Some(metrics) = &self.metrics else {
            return Vec::new();
        };
        let all = |namespace: &str, names: &HashMap<Box<str>, RowKey>| -> Vec<_> {
            names
                .iter()
                .map(|(name, key)| (namespace.into(), name.clone(), key.clone()))
                .collect()
        };
        match scope {
            Scope::Cluster => metrics
                .names
                .iter()
                .flat_map(|(namespace, names)| all(namespace, names))
                .collect(),
            Scope::Namespace(namespace) => metrics
                .names
                .get(namespace)
                .map(|names| all(namespace, names))
                .unwrap_or_default(),
            Scope::Named { namespace, name } => metrics
                .names
                .get(namespace)
                .and_then(|names| names.get(name))
                .map(|key| (namespace.clone(), name.clone(), key.clone()))
                .into_iter()
                .collect(),
        }
    }

    /// Nothing says how old a figure is, so one that is read no more goes.
    pub(super) fn forget_samples(&mut self) {
        if let Some(awaiting) = &mut self.awaiting {
            awaiting.clear();
        }
        let sampled = self.rows.iter().filter(|(_, row)| row.sample.is_some());
        for key in sampled.map(|(key, _)| key.clone()).collect::<Vec<_>>() {
            self.set_sample(&key, None);
        }
    }

    fn set_sample(&mut self, key: &RowKey, sample: Option<Arc<Sample>>) {
        let Some(tracked) = self.rows.get_mut(key) else {
            return;
        };
        if tracked.sample == sample {
            return;
        }
        self.dirty = true;
        if tracked.kept {
            self.used.remove(tracked.sample.as_deref());
            self.used.add(sample.as_deref());
        }
        if let Some(group) = &tracked.group {
            self.groups.touch(group);
        }
        tracked.sample = sample;
        if !self.layout.sort_metric {
            return;
        }
        let moved = self.layout.sort_key(&tracked.row, tracked.joins());
        if let (Some(index), Some(entry)) = (&mut self.index, &mut tracked.entry)
            && moved != entry.key
        {
            index.remove(&**entry);
            if tracked.lined {
                self.lined.remove(&**entry);
            }
            entry.key = moved;
            index.insert((**entry).clone());
            if tracked.lined {
                self.lined.insert((**entry).clone());
            }
        }
    }

    /// The state its scopes last said, or the failure they last ended in before their first
    /// answer, kept while it reads nothing; none until there is one, but `unavailable` for a
    /// stale API, which discovery knows without a request, once the server's columns are known:
    /// the metric columns, and so the state, come with them.
    pub(super) fn metrics_state(&self) -> Option<MetricsState> {
        let metrics = self.metrics.as_ref().filter(|_| self.layout.metrics)?;
        metrics
            .reported
            .or_else(|| metrics.stale.then_some(MetricsState::Unavailable))
    }
}
