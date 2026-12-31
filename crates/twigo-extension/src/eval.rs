//! One evaluation of a kind's templates under one deadline: a variable once and only where it is
//! used, and a fault for each place that failed.

use std::collections::HashMap;
use std::mem;
use std::sync::Arc;
use std::time::Duration;

use cel::common::value::{CowVal, Val};
use cel::context::VariableResolver;
use cel::objects::Map;
use cel::{Context, ExecutionError, Interrupt, Value as Computed};
use nix::time::{ClockId, clock_gettime};
use serde_json::Value as Json;

use crate::expression::{self, ENV, Expression, Used};
use crate::fault::{Fault, one_line};
use crate::page;
use crate::template::{Entry, Part, Template};

#[derive(Debug)]
pub(crate) struct Variable {
    pub name: String,
    pub template: Template,
    /// What its expressions read.
    pub used: Used,
}

/// How deep a variable's value may nest. Each may build on another, and what reads a value
/// recurses with its depth.
const DEPTH: usize = 200;

/// The longest message of a fault, in characters: an error may quote the whole object.
const MESSAGE: usize = 300;

/// What an evaluation may take of its thread's own time, so that a busy machine is not held
/// against an expression.
pub(crate) struct Allowance {
    time: Duration,
    until: Duration,
}

impl Allowance {
    pub(crate) fn new(time: Duration) -> Self {
        Allowance {
            time,
            until: thread_time() + time,
        }
    }
}

impl Interrupt for Allowance {
    fn is_interrupted(&self) -> bool {
        thread_time() >= self.until
    }
}

fn thread_time() -> Duration {
    clock_gettime(ClockId::CLOCK_THREAD_CPUTIME_ID)
        .expect("a thread has a clock of its own")
        .into()
}

pub(crate) struct Evaluation<'a> {
    context: Context<'a, 'a>,
    allowance: &'a Allowance,
    variables: &'a [Variable],
    /// What failed in each variable that has been evaluated, nothing where it came out.
    evaluated: Vec<Option<Vec<Fault>>>,
    /// What failed in each input of the action, none where it came out.
    inputs: Vec<Option<Vec<Fault>>>,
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
    pub(crate) fn new(allowance: &'a Allowance, variables: &'a [Variable]) -> Self {
        let mut context = Context::with_env(Arc::clone(&ENV));
        context.set_interrupt(allowance);
        Evaluation {
            context,
            allowance,
            variables,
            evaluated: vec![None; variables.len()],
            inputs: Vec::new(),
            spent: false,
            over_budget: false,
            failures: 0,
            faults: Vec::new(),
        }
    }

    pub(crate) fn bind(&mut self, name: &str, value: Box<dyn Val + 'a>) {
        self.context.add_variable_as_val(name, value);
    }

    /// Gives the expressions that follow the action's next input as `inputs.<name>`, or what
    /// failed in it for those that read it to say, nothing where the input itself says it.
    pub(crate) fn input(&mut self, name: &str, value: Result<&Json, Vec<Fault>>) {
        let bound = value.and_then(|value| {
            Computed::try_from(expression::bind(value).as_ref())
                .and_then(Box::<dyn Val>::try_from)
                .map_err(|error| vec![Fault::new(format!("inputs.{name}"), error.to_string())])
        });
        self.inputs.push(match bound {
            Ok(value) => {
                self.context
                    .add_variable_as_val(format!("inputs.{name}"), value);
                None
            }
            Err(faults) => Some(faults),
        });
    }

    /// What `run` gives and what failed in it, which `faults` then does not say; but the time that
    /// ran out is theirs to say.
    pub(crate) fn apart<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> (T, Vec<Fault>) {
        let (faults, failures) = (mem::take(&mut self.faults), self.failures);
        let result = run(self);
        let own = mem::replace(&mut self.faults, faults);
        self.failures = failures;
        if self.spent {
            self.faults.extend(own);
            return (result, Vec::new());
        }
        (result, own)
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
                let items = self.every(entries, item, at, Evaluation::render)?;
                Some(Computed::List(Arc::new(items)))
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

    /// [`Evaluation::entries`], none where one of them failed.
    pub(crate) fn every<T, U>(
        &mut self,
        entries: &[Entry<T>],
        item: Option<&dyn Val>,
        at: &str,
        take: impl FnMut(&mut Self, &T, Option<&dyn Val>, &str) -> Option<U>,
    ) -> Option<Vec<U>> {
        let before = self.failures;
        let taken = self.entries(entries, item, at, take);
        (self.failures == before).then_some(taken)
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
                if self.is_there(entry, item, &at) {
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
                if self.is_spent(&place) {
                    break;
                }
                let element = Box::<dyn Val>::try_from(element.clone());
                let Some(element) = self.said(element, &place) else {
                    continue;
                };
                if self.is_there(entry, Some(element.as_ref()), &at) {
                    taken.extend(take(self, &entry.body, Some(element.as_ref()), &at));
                }
            }
        }
        taken
    }

    fn is_there<T>(&mut self, entry: &Entry<T>, item: Option<&dyn Val>, at: &str) -> bool {
        entry
            .when
            .as_ref()
            .is_none_or(|when| self.holds(when, item, &format!("{at}.when")))
    }

    /// Whether the expression gives true; one that fails does not.
    pub(crate) fn holds(
        &mut self,
        expression: &Expression,
        item: Option<&dyn Val>,
        at: &str,
    ) -> bool {
        self.truth(expression, item, at).unwrap_or(false)
    }

    pub(crate) fn truth(
        &mut self,
        expression: &Expression,
        item: Option<&dyn Val>,
        at: &str,
    ) -> Option<bool> {
        let value = self.evaluate(expression, item, at)?;
        self.said(page::boolean(&value), at)
    }

    pub(crate) fn evaluate(
        &mut self,
        expression: &Expression,
        item: Option<&dyn Val>,
        at: &str,
    ) -> Option<Computed> {
        for &variable in &expression.variables {
            self.variable(variable);
        }
        if self.is_spent(at) {
            return None;
        }
        let result = self.execute(expression, item);
        // CEL looks at the time between a comprehension's steps alone.
        if self.is_spent(at) {
            return None;
        }
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.over_budget |= matches!(error, ExecutionError::IterationBudgetExceeded { .. });
                self.failed(expression, &error, at);
                None
            }
        }
    }

    fn execute(
        &self,
        expression: &Expression,
        item: Option<&dyn Val>,
    ) -> Result<Computed, ExecutionError> {
        let Some(item) = item.map(Item) else {
            return expression.program.execute(&self.context);
        };
        let mut scope = self.context.new_inner_scope();
        scope.set_variable_resolver(&item);
        expression.program.execute(&scope)
    }

    /// The fault of an expression, or, where it read a variable or an input that did not come out,
    /// that one's: a name was checked as the file was read, so only such a one is not there.
    fn failed(&mut self, expression: &Expression, error: &ExecutionError, at: &str) {
        if matches!(error, ExecutionError::UndeclaredReference(_)) {
            let variables = expression.variables.iter();
            let variables = variables.filter_map(|&index| match self.evaluated[index].as_deref() {
                Some([]) | None => None,
                Some(faults) => Some(faults),
            });
            let inputs = expression.inputs.iter();
            let inputs = inputs.filter_map(|&index| self.inputs[index].as_deref());
            let unread: Vec<&[Fault]> = variables.chain(inputs).collect();
            if !unread.is_empty() {
                let faults = unread.concat();
                self.failures += 1;
                faults.into_iter().for_each(|fault| self.report(fault));
                return;
            }
        }
        self.fail(at, &error.to_string());
    }

    /// Evaluates the variable, and first what it uses, the first time it is asked for. The
    /// reader refuses a circle among them.
    fn variable(&mut self, index: usize) {
        let variables = self.variables;
        // A stack of its own, so that no chain of variables is too long for the thread's.
        let mut pending = vec![index];
        while let Some(&next) = pending.last() {
            if self.evaluated[next].is_none() {
                let before = pending.len();
                let uses = variables[next].used.variables.iter().copied();
                pending.extend(uses.filter(|&used| self.evaluated[used].is_none()));
                if pending.len() > before {
                    continue;
                }
                self.compute(&variables[next], next);
            }
            pending.pop();
        }
    }

    /// Its faults are kept for what reads it: an expression may name a variable where it does
    /// not need it, as after `has(object.status) ?`.
    fn compute(&mut self, variable: &Variable, index: usize) {
        let at = format!("variables.{}", variable.name);
        let (value, own) = self.apart(|evaluation| {
            let value = evaluation.render(&variable.template, None, &at)?;
            let value = evaluation.said(shallow(value, DEPTH), &at)?;
            evaluation.said(Box::<dyn Val>::try_from(value), &at)
        });
        self.evaluated[index] = Some(own);
        if let Some(value) = value {
            self.context
                .add_variable_as_val(format!("vars.{}", variable.name), value);
        }
    }

    /// Whether the time ran out, which is said once, at the first place that finds it so.
    fn is_spent(&mut self, at: &str) -> bool {
        if !self.spent && self.allowance.is_interrupted() {
            self.spent = true;
            self.over_budget = true;
            let time = self.allowance.time.as_millis();
            self.fail(at, &format!("stopped: the {time} ms for this ran out"));
        } else if self.spent {
            self.failures += 1;
        }
        self.spent
    }

    pub(crate) fn said<T, E: ToString>(&mut self, result: Result<T, E>, at: &str) -> Option<T> {
        result
            .map_err(|error| self.fail(at, &error.to_string()))
            .ok()
    }

    fn fail(&mut self, at: &str, message: &str) {
        self.failures += 1;
        self.report(Fault::new(at, brief(message)));
    }

    /// One fault for a place, however many elements of an `each` fail there.
    fn report(&mut self, fault: Fault) {
        if !self.faults.iter().any(|said| said.at == fault.at) {
            self.faults.push(fault);
        }
    }
}

/// `value`, unless it nests more than `depth` levels.
fn shallow(value: Computed, depth: usize) -> Result<Computed, String> {
    fn fits(value: &Computed, depth: usize) -> bool {
        match value {
            Computed::List(items) => depth > 0 && items.iter().all(|item| fits(item, depth - 1)),
            Computed::Map(map) => depth > 0 && map.map.values().all(|item| fits(item, depth - 1)),
            _ => true,
        }
    }
    if fits(&value, depth) {
        Ok(value)
    } else {
        Err(format!("nests more than {depth} levels deep"))
    }
}

/// On one line, and no longer than it can be read.
fn brief(message: &str) -> String {
    let line = one_line(message);
    match line.char_indices().nth(MESSAGE) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_takes_nothing_of_an_allowance() {
        let time = Duration::from_millis(5);
        let allowance = Allowance::new(time);
        std::thread::sleep(time * 4);
        assert!(!allowance.is_interrupted());
        while thread_time() < allowance.until {}
        assert!(allowance.is_interrupted());
    }
}
