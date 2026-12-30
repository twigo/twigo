//! One kind of an extension, compiled: what a row's health and an object's page are said by.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use cel::common::types::{CelList, CelMap, CelMapKey, CelString};
use cel::common::value::Val;
use serde_json::Value as Json;
use twigo_ipc::RowHealth;
use twigo_kinds::Resource;

use crate::action::{Action, Sight};
use crate::eval::{Allowance, Evaluation, Variable};
use crate::expression::{self, bind};
use crate::fault::Fault;
use crate::overview::{On, Overview};
use crate::page::{self, Page};
use crate::source::{Owned, Place};
use crate::template::Template;

/// What the expressions of one page have together of the thread's time, and those of an action's
/// form, of its write, and of one look at how it goes.
const PAGE: Duration = Duration::from_millis(100);
/// What one row's `health` has.
const ROW: Duration = Duration::from_millis(5);

/// What an extension says of one kind.
#[derive(Debug)]
pub struct Kind {
    /// The name of the extension it is of.
    pub extension: Arc<str>,
    /// That extension's title.
    pub extension_title: Arc<str>,
    /// Empty for the core group.
    pub group: String,
    pub kind: String,
    /// The kind's plural.
    pub resource: String,
    /// The served versions it was written for.
    pub versions: Vec<String>,
    pub place: Option<Place>,
    /// The kinds it says its controller makes.
    pub owns: Option<Vec<Owned>>,
    /// The types of conditions that tell a state, so that neither status is news.
    pub states: Vec<String>,
    /// The types of conditions whose True is the bad news.
    pub bad_when_true: Vec<String>,
    /// The other objects its expressions may read.
    pub reads: Vec<Read>,
    pub health: Option<Arc<HealthRule>>,
    pub actions: Vec<Action>,
    /// What the page reads, and what says which actions hold.
    pub page_needs: Needs,
    pub(crate) variables: Vec<Variable>,
    pub(crate) overview: Option<Overview>,
}

/// What expressions read beside the object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Needs {
    pub reads: Vec<Read>,
    /// The time, so that they say something else later.
    pub now: bool,
    /// Who the person is.
    pub user: bool,
}

/// Whom a page is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    Person,
    /// A person who looks at what an extension would show, and can do nothing with it.
    Preview,
    Agent,
}

/// A list that expressions see as `lists.<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub name: String,
    /// Read in the object's namespace; one that is not namespaced is read whole.
    pub resource: Resource,
}

/// What tells the health of a kind's rows.
#[derive(Debug)]
pub struct HealthRule {
    /// The title of the extension it is of.
    pub extension_title: Arc<str>,
    pub(crate) rule: Template,
}

/// Why a row has no health.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthFault {
    pub message: String,
    /// The rule ran out of its time or its steps, as it would for the rows that follow.
    pub spent: bool,
}

impl HealthRule {
    /// The health of the row with these cells, each under its column's name and in the columns'
    /// order: of two columns with one name the first counts.
    pub fn of<'a>(
        &self,
        cells: impl IntoIterator<Item = (&'a str, &'a Json)>,
    ) -> Result<RowHealth, HealthFault> {
        let mut row = HashMap::new();
        for (column, cell) in cells {
            row.entry(CelMapKey::from(column))
                .or_insert_with(|| bind(cell));
        }
        let allowance = Allowance::new(ROW);
        let mut evaluation = Evaluation::new(&allowance, &[]);
        evaluation.bind("cells", Box::new(CelMap::from(row)));
        match evaluation.read(&self.rule, None, "health", page::health) {
            Some(health) => Ok(health),
            None => Err(HealthFault {
                message: evaluation.faults.swap_remove(0).message,
                spent: evaluation.over_budget,
            }),
        }
    }
}

impl Kind {
    /// Whether its expressions were written for this served version.
    pub fn speaks(&self, version: &str) -> bool {
        self.versions.iter().any(|written| written == version)
    }

    pub fn tells_page(&self) -> bool {
        self.overview.is_some()
    }

    /// What the page of `object` says, and to a person which actions hold on it now. `lists` holds
    /// what each of the page's reads found, under its name; one that is not there is empty. The
    /// expressions see the release that Helm keeps in a ConfigMap as its size, as every view shows
    /// it.
    pub fn page(
        &self,
        object: &Json,
        lists: &HashMap<&str, &[Json]>,
        now: jiff::Timestamp,
        reader: Reader,
    ) -> Page {
        if self.overview.is_none() && (self.actions.is_empty() || reader != Reader::Person) {
            return Page::default();
        }
        let namespace = object.pointer("/metadata/namespace").and_then(Json::as_str);
        let sight = Sight {
            object,
            lists,
            user: None,
            now,
        };
        let agent = reader == Reader::Agent;
        let (mut page, faults) = self.evaluated(&sight, None, agent, |evaluation| {
            let actions: Vec<String> = self
                .actions
                .iter()
                .filter(|action| reader == Reader::Person && action.holds(evaluation))
                .map(|action| action.name.clone())
                .collect();
            let on = On {
                namespace,
                actions: &actions,
            };
            let page = match &self.overview {
                Some(overview) => overview.page(evaluation, on),
                None => Page::default(),
            };
            Page { actions, ..page }
        });
        page.faults = faults;
        page
    }

    /// What `run` makes of the object in one evaluation, and what failed in it.
    pub(crate) fn evaluated<T>(
        &self,
        sight: &Sight<'_>,
        created: Option<&Json>,
        agent: bool,
        run: impl FnOnce(&mut Evaluation<'_>) -> T,
    ) -> (T, Vec<Fault>) {
        let seen = |object| seen(object, agent);
        let object = seen(sight.object);
        let created = created.map(seen);
        let user = sight
            .user
            .map(|user| serde_json::to_value(user).expect("a user is texts, which JSON has"));
        let lists: Vec<(&str, Vec<Cow<'_, Json>>)> = self
            .reads
            .iter()
            .map(|read| {
                let found = sight.lists.get(read.name.as_str()).copied();
                let found = found.unwrap_or_default();
                (read.name.as_str(), found.iter().map(seen).collect())
            })
            .collect();
        let lists: HashMap<_, _> = lists
            .iter()
            .map(|(name, found)| {
                let list = CelList::from(found.iter().map(|one| bind(one)).collect::<Vec<_>>());
                (CelMapKey::from(*name), Box::new(list) as Box<dyn Val>)
            })
            .collect();
        let object = bind(&object);
        let allowance = Allowance::new(PAGE);
        let mut evaluation = Evaluation::new(&allowance, &self.variables);
        evaluation.bind("object", object);
        evaluation.bind("lists", Box::new(CelMap::from(lists)));
        evaluation.bind("now", time(sight.now));
        for (name, value) in [("user", user.as_ref()), ("created", created.as_deref())] {
            if let Some(value) = value {
                evaluation.bind(name, bind(value));
            }
        }
        let result = run(&mut evaluation);
        (result, evaluation.faults)
    }
}

/// `object` as an expression sees it. An agent's is masked by its kind by then
/// ([`twigo_redact::mask_for_agent`]), and the credentials in its texts here, as an expression could
/// cut one past the scan of the answer.
fn seen(object: &Json, agent: bool) -> Cow<'_, Json> {
    let release = twigo_redact::holds_helm_release(object);
    if !(agent || release) {
        return Cow::Borrowed(object);
    }
    let mut object = object.clone();
    if release {
        object = twigo_redact::for_view(object);
    }
    if agent {
        twigo_redact::mask_credentials(&mut object);
    }
    Cow::Owned(object)
}

/// `now` as CEL holds a time, by way of CEL's own `timestamp()`.
fn time(now: jiff::Timestamp) -> Box<dyn Val> {
    expression::call("timestamp", Box::new(CelString::from(now.to_string())))
        .and_then(|time| Box::<dyn Val>::try_from(time).map_err(|error| error.to_string()))
        .expect("CEL reads the RFC 3339 that jiff writes")
}
