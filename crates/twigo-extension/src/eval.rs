//! One evaluation of a kind's templates under one deadline: a variable once and only where it is
//! used, and a fault for each place that failed.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use cel::common::types::{CelMap, CelMapKey};
use cel::common::value::{CowVal, Val};
use cel::context::VariableResolver;
use cel::objects::Map;
use cel::{Context, Deadline, ExecutionError, Interrupt, Value as Computed};

use crate::expression::{ENV, Expression};
use crate::fault::Fault;
use crate::page;
use crate::template::{Entry, Part, Template};

#[derive(Debug)]
pub(crate) struct Variable {
    pub name: String,
    pub template: Template,
    /// The variables its expressions read, by their place in the kind's list.
    pub uses: Vec<usize>,
}

pub(crate) struct Evaluation<'a> {
    context: Context<'a, 'a>,
    deadline: &'a Deadline,
    time: Duration,
    variables: &'a [Variable],
    /// Whether each variable that has been asked for came out.
    evaluated: Vec<Option<bool>>,
    /// The time ran out: nothing more is evaluated, and nothing more is said.
    spent: bool,
    /// An evaluation ran out of its time or of its steps.
    pub over_budget: bool,
    /// How often something was not evaluated, whether or not it was said.
    failures: usize,
    pub faults: Vec<Fault>,
}

/// The element of an `each`, under its name, without a copy for each expression.
struct Item<'a>(&'a dyn Val);

impl VariableResolver for Item<'_> {
    fn resolve<'b>(&'b self, variable: &str) -> Option<CowVal<'b, 'b>> {
        (variable == "item").then_some(CowVal::Borrowed(self.0))
    }
}

impl<'a> Evaluation<'a> {
    /// `deadline` stands `time` from now.
    pub(crate) fn new(deadline: &'a Deadline, time: Duration, variables: &'a [Variable]) -> Self {
        let mut context = Context::with_env(Arc::clone(&ENV));
        context.set_interrupt(deadline);
        Evaluation {
            context,
            deadline,
            time,
            variables,
            evaluated: vec![None; variables.len()],
            spent: false,
            over_budget: false,
            failures: 0,
            faults: Vec::new(),
        }
    }

    pub(crate) fn bind(&mut self, name: &str, value: Box<dyn Val + 'a>) {
        self.context.add_variable_as_val(name, value);
    }

    /// The template as `decode` takes it; none where either failed.
    pub(crate) fn read<T>(
        &mut self,
        template: &Template,
        item: Option<&dyn Val>,
        at: &str,
        decode: impl FnOnce(&Computed) -> Result<T, String>,
    ) -> Option<T> {
        let value = self.render(template, item, at)?;
        self.said(decode(&value), at)
    }

    pub(crate) fn render(
        &mut self,
        template: &Template,
        item: Option<&dyn Val>,
        at: &str,
    ) -> Option<Computed> {
        match template {
            Template::Constant(value) => Some(value.clone()),
            Template::Expression(expression) => self.evaluate(expression, item, at),
            Template::Text(parts) => {
                let mut text = String::new();
                for part in parts {
                    match part {
                        Part::Literal(literal) => text.push_str(literal),
                        Part::Expression(expression) => {
                            let value = self.evaluate(expression, item, at)?;
                            text.push_str(&self.said(page::text(&value), at)?);
                        }
                    }
                }
                Some(Computed::String(Arc::new(text)))
            }
            Template::List(entries) => {
                let before = self.failures;
                let items = self.entries(entries, item, at, Evaluation::render);
                (self.failures == before).then(|| Computed::List(Arc::new(items)))
            }
            Template::Map(fields) => {
                let mut map = HashMap::new();
                for (key, field) in fields {
                    let value = self.render(field, item, &format!("{at}.{key}"))?;
                    map.insert(key.clone(), value);
                }
                Some(Computed::Map(Map::from(map)))
            }
        }
    }

    /// What `take` makes of each entry of the list at `at`: of each element of its `each`, where
    /// its `when` is true.
    pub(crate) fn entries<T, U>(
        &mut self,
        entries: &[Entry<T>],
        item: Option<&dyn Val>,
        at: &str,
        mut take: impl FnMut(&mut Self, &T, Option<&dyn Val>, &str) -> Option<U>,
    ) -> Vec<U> {
        let mut taken = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let at = format!("{at}[{index}]");
            let Some(each) = &entry.each else {
                if self.holds(entry, item, &at) {
                    taken.extend(take(self, &entry.body, item, &at));
                }
                continue;
            };
            let place = format!("{at}.each");
            let Some(value) = self.evaluate(each, item, &place) else {
                continue;
            };
            let Some(elements) = self.said(page::list(&value), &place) else {
                continue;
            };
            for element in elements.iter() {
                let element = Box::<dyn Val>::try_from(element.clone());
                let Some(element) = self.said(element, &place) else {
                    continue;
                };
                if self.holds(entry, Some(element.as_ref()), &at) {
                    taken.extend(take(self, &entry.body, Some(element.as_ref()), &at));
                }
            }
        }
        taken
    }

    fn holds<T>(&mut self, entry: &Entry<T>, item: Option<&dyn Val>, at: &str) -> bool {
        let Some(when) = &entry.when else {
            return true;
        };
        let at = format!("{at}.when");
        self.evaluate(when, item, &at)
            .and_then(|value| self.said(page::boolean(&value), &at))
            .unwrap_or(false)
    }

    pub(crate) fn evaluate(
        &mut self,
        expression: &Expression,
        item: Option<&dyn Val>,
        at: &str,
    ) -> Option<Computed> {
        // A variable that failed has its own fault, so what uses it adds none.
        let ready = expression
            .variables
            .iter()
            .all(|&variable| self.variable(variable));
        if !ready || self.spent {
            self.failures += 1;
            return None;
        }
        if self.deadline.is_interrupted() {
            return self.spend(at);
        }
        match self.execute(expression, item) {
            Ok(value) => Some(value),
            Err(ExecutionError::Interrupted) => self.spend(at),
            Err(error) => {
                self.over_budget |= matches!(error, ExecutionError::IterationBudgetExceeded { .. });
                self.fail(at, error.to_string());
                None
            }
        }
    }

    fn execute(
        &self,
        expression: &Expression,
        item: Option<&dyn Val>,
    ) -> Result<Computed, ExecutionError> {
        if item.is_none() && !expression.vars_map {
            return expression.program.execute(&self.context);
        }
        let item = item.map(Item);
        let mut scope = self.context.new_inner_scope();
        if let Some(item) = &item {
            scope.set_variable_resolver(item);
        }
        if expression.vars_map {
            let vars: HashMap<CelMapKey<'_>, Box<dyn Val + '_>> = expression
                .variables
                .iter()
                .filter_map(|&variable| {
                    let name = &self.variables[variable].name;
                    let value = self.context.get_variable(format!("vars.{name}"))?;
                    Some((CelMapKey::from(name.as_str()), value.clone_as_boxed()))
                })
                .collect();
            scope.add_variable_as_val("vars", Box::new(CelMap::from(vars)));
        }
        expression.program.execute(&scope)
    }

    /// Whether the variable came out, evaluating it, and first what it uses, the first time it
    /// is asked for. The reader refuses a circle among them.
    fn variable(&mut self, index: usize) -> bool {
        let variables = self.variables;
        // A stack of its own, so that no chain of variables is too long for the thread's.
        let mut pending = vec![index];
        while let Some(&next) = pending.last() {
            if self.evaluated[next].is_none() {
                let before = pending.len();
                let uses = variables[next].uses.iter().copied();
                pending.extend(uses.filter(|&used| self.evaluated[used].is_none()));
                if pending.len() > before {
                    continue;
                }
                self.compute(&variables[next], next);
            }
            pending.pop();
        }
        self.evaluated[index] == Some(true)
    }

    fn compute(&mut self, variable: &Variable, index: usize) {
        let at = format!("variables.{}", variable.name);
        let value = self
            .render(&variable.template, None, &at)
            .and_then(|value| self.said(Box::<dyn Val>::try_from(value), &at));
        self.evaluated[index] = Some(value.is_some());
        if let Some(value) = value {
            self.context
                .add_variable_as_val(format!("vars.{}", variable.name), value);
        }
    }

    fn spend(&mut self, at: &str) -> Option<Computed> {
        self.spent = true;
        self.over_budget = true;
        let time = self.time.as_millis();
        self.fail(at, format!("stopped: the {time} ms for this ran out"));
        None
    }

    pub(crate) fn said<T, E: ToString>(&mut self, result: Result<T, E>, at: &str) -> Option<T> {
        result
            .map_err(|error| self.fail(at, error.to_string()))
            .ok()
    }

    /// One fault for a place, however many elements of an `each` fail there.
    fn fail(&mut self, at: &str, message: String) {
        self.failures += 1;
        if !self
            .faults
            .iter()
            .any(|fault| fault.at.as_deref() == Some(at))
        {
            self.faults.push(Fault::new(at, message));
        }
    }
}
