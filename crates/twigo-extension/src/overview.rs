//! A kind's `overview`, compiled, and what it says of one object.

use std::sync::Arc;

use cel::common::value::Val;

use crate::action::Field as Input;
use crate::eval::Evaluation;
use crate::expression::Expression;
use crate::page;
use crate::template::{Entry, Template};

#[derive(Debug)]
pub(crate) struct Overview {
    pub sentence: Option<Template>,
    pub vitals: Vec<Entry<Vital>>,
    pub findings: Vec<Entry<Finding>>,
    pub sections: Vec<Entry<Section>>,
}

#[derive(Debug)]
pub(crate) struct Vital {
    pub label: Template,
    pub value: Template,
    pub note: Option<Template>,
}

#[derive(Debug)]
pub(crate) struct Finding {
    pub tone: Template,
    pub title: Template,
    pub detail: Option<Template>,
    pub message: Option<Template>,
    pub explains: Vec<Template>,
}

#[derive(Debug)]
pub(crate) struct Section {
    pub title: Template,
    pub summary: Option<Template>,
    pub tone: Option<Template>,
    pub body: Body,
}

#[derive(Debug)]
pub(crate) enum Body {
    Fields(Vec<Entry<Field>>),
    Table { columns: Vec<Template>, rows: Rows },
}

#[derive(Debug)]
pub(crate) struct Field {
    pub label: Template,
    pub value: Template,
}

#[derive(Debug)]
pub(crate) enum Rows {
    Written(Vec<Entry<Row>>),
    Computed(Box<Expression>),
}

#[derive(Debug)]
pub(crate) struct Row {
    pub cells: Vec<Template>,
    pub actions: Vec<Entry<RowAction>>,
}

/// An action of the kind as a row offers it.
#[derive(Debug)]
pub(crate) struct RowAction {
    pub action: String,
    pub title: Template,
    pub inputs: Vec<Preset>,
}

/// What a row fills in of an action's input.
#[derive(Debug)]
pub(crate) struct Preset {
    pub name: String,
    pub field: Arc<Input>,
    pub value: Template,
}

/// What is known of the object beside its values.
#[derive(Clone, Copy)]
pub(crate) struct On<'a> {
    /// Its namespace, which a link without one takes.
    pub namespace: Option<&'a str>,
    /// The names of the actions that hold on it now.
    pub actions: &'a [String],
}

impl Overview {
    /// What it says, `faults` left to the caller.
    pub(crate) fn page(&self, evaluation: &mut Evaluation<'_>, on: On<'_>) -> page::Page {
        let sentence = optional(
            evaluation,
            self.sentence.as_ref(),
            None,
            "overview.sentence",
        );
        let vitals = evaluation.entries(
            &self.vitals,
            None,
            "overview.vitals",
            |evaluation, vital, item, at| vital.read(evaluation, item, at, on),
        );
        let findings = evaluation.entries(
            &self.findings,
            None,
            "overview.findings",
            |evaluation, finding, item, at| finding.read(evaluation, item, at),
        );
        let sections = evaluation.entries(
            &self.sections,
            None,
            "overview.sections",
            |evaluation, section, item, at| section.read(evaluation, item, at, on),
        );
        page::Page {
            sentence,
            vitals,
            findings,
            sections,
            actions: Vec::new(),
            faults: Vec::new(),
        }
    }
}

/// A part that may be left out, as it is where it has nothing to say or fails.
pub(crate) fn optional(
    evaluation: &mut Evaluation<'_>,
    template: Option<&Template>,
    item: Option<&dyn Val>,
    at: &str,
) -> Option<String> {
    evaluation
        .read(template?, item, at, page::text)
        .filter(|text| !text.is_empty())
}

impl Vital {
    fn read(
        &self,
        evaluation: &mut Evaluation<'_>,
        item: Option<&dyn Val>,
        at: &str,
        on: On<'_>,
    ) -> Option<page::Vital> {
        let label = evaluation.read(&self.label, item, &format!("{at}.label"), page::text);
        let value = evaluation.read(&self.value, item, &format!("{at}.value"), |value| {
            page::value(value, on.namespace)
        });
        let note = optional(evaluation, self.note.as_ref(), item, &format!("{at}.note"));
        Some(page::Vital {
            label: label?,
            value: value?,
            note,
        })
    }
}

impl Finding {
    fn read(
        &self,
        evaluation: &mut Evaluation<'_>,
        item: Option<&dyn Val>,
        at: &str,
    ) -> Option<page::Finding> {
        let tone = evaluation.read(&self.tone, item, &format!("{at}.tone"), page::severity);
        let title = evaluation.read(&self.title, item, &format!("{at}.title"), page::text);
        let detail = optional(
            evaluation,
            self.detail.as_ref(),
            item,
            &format!("{at}.detail"),
        );
        let message = optional(
            evaluation,
            self.message.as_ref(),
            item,
            &format!("{at}.message"),
        );
        let explains = self
            .explains
            .iter()
            .enumerate()
            .filter_map(|(index, condition)| {
                let at = format!("{at}.explains[{index}]");
                evaluation.read(condition, item, &at, page::text)
            })
            .collect();
        Some(page::Finding {
            tone: tone?,
            title: title?,
            detail,
            message,
            explains,
        })
    }
}

impl Section {
    fn read(
        &self,
        evaluation: &mut Evaluation<'_>,
        item: Option<&dyn Val>,
        at: &str,
        on: On<'_>,
    ) -> Option<page::Section> {
        let title = evaluation.read(&self.title, item, &format!("{at}.title"), page::text)?;
        let summary = optional(
            evaluation,
            self.summary.as_ref(),
            item,
            &format!("{at}.summary"),
        );
        let tone = self.tone.as_ref().and_then(|tone| {
            evaluation
                .read(tone, item, &format!("{at}.tone"), |value| {
                    // Nothing, as of the other optional parts, is no tone.
                    if page::text(value)?.is_empty() {
                        Ok(None)
                    } else {
                        page::severity(value).map(Some)
                    }
                })
                .flatten()
        });
        let body = match &self.body {
            Body::Fields(fields) => {
                let fields = evaluation.entries(
                    fields,
                    item,
                    &format!("{at}.fields"),
                    |evaluation, field, item, at| field.read(evaluation, item, at, on),
                );
                if fields.is_empty() {
                    return None;
                }
                page::Body::Fields(fields)
            }
            Body::Table { columns, rows } => page::Body::Table(table(
                evaluation,
                columns,
                rows,
                item,
                &format!("{at}.table"),
                on,
            )?),
        };
        Some(page::Section {
            title,
            summary,
            tone,
            body,
        })
    }
}

impl Field {
    fn read(
        &self,
        evaluation: &mut Evaluation<'_>,
        item: Option<&dyn Val>,
        at: &str,
        on: On<'_>,
    ) -> Option<page::Field> {
        let label = evaluation.read(&self.label, item, &format!("{at}.label"), page::text);
        let value = evaluation.read(&self.value, item, &format!("{at}.value"), |value| {
            page::value(value, on.namespace)
        });
        Some(page::Field {
            label: label?,
            value: value?,
        })
    }
}

/// None without its columns, or where the expression that gives its rows fails: an empty table
/// would say there is nothing.
fn table(
    evaluation: &mut Evaluation<'_>,
    columns: &[Template],
    rows: &Rows,
    item: Option<&dyn Val>,
    at: &str,
    on: On<'_>,
) -> Option<page::Table> {
    let columns: Vec<_> = columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            let at = format!("{at}.columns[{index}]");
            evaluation.read(column, item, &at, page::text)
        })
        .collect();
    let columns: Vec<String> = columns.into_iter().collect::<Option<_>>()?;
    let at = format!("{at}.rows");
    let rows = match rows {
        Rows::Written(entries) => {
            evaluation.entries(entries, item, &at, |evaluation, row, item, at| {
                row.read(evaluation, item, at, on)
            })
        }
        Rows::Computed(expression) => {
            let value = evaluation.evaluate(expression, item, &at)?;
            let rows = evaluation.said(page::list(&value), &at)?;
            rows.iter()
                .filter_map(|row| evaluation.said(computed(row, columns.len(), on.namespace), &at))
                .collect()
        }
    };
    Some(page::Table { columns, rows })
}

/// A row that an expression gave, which is a list of one value per column.
fn computed(
    row: &cel::Value,
    columns: usize,
    namespace: Option<&str>,
) -> Result<page::Row, String> {
    let cells = page::list(row)?;
    if cells.len() != columns {
        return Err(format!(
            "a row has {} values for {columns} columns",
            cells.len()
        ));
    }
    cells
        .iter()
        .map(|cell| page::value(cell, namespace))
        .collect::<Result<_, _>>()
        .map(|cells| page::Row {
            cells,
            actions: Vec::new(),
        })
}

impl Row {
    fn read(
        &self,
        evaluation: &mut Evaluation<'_>,
        item: Option<&dyn Val>,
        at: &str,
        on: On<'_>,
    ) -> Option<page::Row> {
        let cells: Vec<_> = self
            .cells
            .iter()
            .enumerate()
            .map(|(index, cell)| {
                let at = format!("{at}.cells[{index}]");
                evaluation.read(cell, item, &at, |value| page::value(value, on.namespace))
            })
            .collect();
        let cells = cells.into_iter().collect::<Option<_>>()?;
        let actions = if on.actions.is_empty() {
            Vec::new()
        } else {
            evaluation.entries(
                &self.actions,
                item,
                &format!("{at}.actions"),
                |evaluation, offered, item, at| {
                    let holds = on.actions.contains(&offered.action);
                    holds.then(|| offered.read(evaluation, item, at)).flatten()
                },
            )
        };
        Some(page::Row { cells, actions })
    }
}

impl RowAction {
    fn read(
        &self,
        evaluation: &mut Evaluation<'_>,
        item: Option<&dyn Val>,
        at: &str,
    ) -> Option<page::RowAction> {
        let title = evaluation.read(&self.title, item, &format!("{at}.title"), page::text);
        let inputs: Vec<_> = self
            .inputs
            .iter()
            .map(|preset| {
                let at = format!("{at}.inputs.{}", preset.name);
                let value = evaluation
                    .read(&preset.value, item, &at, |value| preset.field.decode(value))?;
                Some((preset.name.clone(), value))
            })
            .collect();
        Some(page::RowAction {
            action: self.action.clone(),
            title: title?,
            inputs: inputs.into_iter().collect::<Option<_>>()?,
        })
    }
}
