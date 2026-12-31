//! CEL: the one environment, an expression compiled with what it reads, and JSON as CEL's values.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, LazyLock};

use cel::common::ast::{CallExpr, EntryExpr, Expr, IdedExpr, LiteralValue, operators};
use cel::common::types::{
    CelBool, CelDouble, CelInt, CelList, CelMap, CelMapKey, CelNull, CelString, CelUInt,
};
use cel::common::value::{CowVal, Val};
use cel::{Env, Program, RuntimeOptions, Value as Computed, extensions};
use serde_json::Value as Json;

use crate::action::Action;
use crate::fault::one_line;

/// The comprehension steps one evaluation may take.
const STEPS: u64 = 100_000;

type Library = fn(&mut Env) -> Result<(), cel::DeclarationError>;

pub(crate) static ENV: LazyLock<Arc<Env>> = LazyLock::new(|| {
    let mut env = Env::stdlib();
    let libraries: [Library; 6] = [
        extensions::strings,
        extensions::lists,
        extensions::encoders,
        extensions::math,
        extensions::sets,
        extensions::two_var_comprehensions,
    ];
    for library in libraries {
        env.add_extension(library)
            .expect("CEL's own libraries declare no function twice");
    }
    env.set_options(RuntimeOptions::default().with_max_iterations(STEPS));
    Arc::new(env)
});

/// The calls the interpreter answers itself, which the environment declares no function for.
const OPERATORS: [&str; 21] = [
    operators::CONDITIONAL,
    operators::LOGICAL_AND,
    operators::LOGICAL_OR,
    operators::LOGICAL_NOT,
    operators::NOT_STRICTLY_FALSE,
    operators::ADD,
    operators::SUBSTRACT,
    operators::MULTIPLY,
    operators::DIVIDE,
    operators::MODULO,
    operators::NEGATE,
    operators::EQUALS,
    operators::NOT_EQUALS,
    operators::LESS,
    operators::LESS_EQUALS,
    operators::GREATER,
    operators::GREATER_EQUALS,
    operators::IN,
    operators::INDEX,
    operators::OPT_INDEX,
    operators::OPT_SELECT,
];

/// What an expression may read where it stands, and what the expressions compiled so far read.
pub(crate) struct Names<'a> {
    pub scope: Scope<'a>,
    /// It stands beside an `each`.
    pub item: bool,
    /// The kind's variables, reads and actions.
    pub variables: &'a [String],
    pub reads: &'a [String],
    pub actions: &'a [Action],
    pub used: Used,
}

#[derive(Clone, Copy)]
pub(crate) enum Scope<'a> {
    /// `health`, which sees only `cells`.
    Health,
    /// The page, and an action's `when`, which the page asks.
    Page,
    /// The rest of an action.
    Action {
        /// The action's inputs, of which it sees the first `before`.
        inputs: &'a [String],
        before: usize,
        created: bool,
    },
}

/// What expressions read, each variable and read by its place in the kind's list.
#[derive(Debug, Clone, Default)]
pub(crate) struct Used {
    pub variables: BTreeSet<usize>,
    pub reads: BTreeSet<usize>,
    pub now: bool,
    pub user: bool,
}

impl Used {
    pub(crate) fn add(&mut self, other: &Used) {
        self.variables.extend(&other.variables);
        self.reads.extend(&other.reads);
        self.now |= other.now;
        self.user |= other.user;
    }
}

#[derive(Debug)]
pub(crate) struct Expression {
    pub program: Program,
    /// The variables it names, by their place in the kind's list.
    pub variables: Vec<usize>,
    /// The inputs it names, by their place in the action's list.
    pub inputs: Vec<usize>,
}

impl Expression {
    pub(crate) fn compile(source: &str, names: &mut Names<'_>) -> Result<Self, String> {
        let program = ENV.compile(source).map_err(|errors| {
            errors
                .errors
                .first()
                .map_or_else(|| "does not parse".to_owned(), |error| one_line(&error.msg))
        })?;
        let mut walk = Walk {
            names,
            bound: Vec::new(),
            variables: BTreeSet::new(),
            inputs: BTreeSet::new(),
        };
        walk.expression(program.expression())?;
        let Walk {
            variables, inputs, ..
        } = walk;
        names.used.variables.extend(&variables);
        Ok(Expression {
            program,
            variables: variables.into_iter().collect(),
            inputs: inputs.into_iter().collect(),
        })
    }
}

/// Holds each name an expression reads to what its place sees.
struct Walk<'a, 'n, 'e> {
    names: &'a mut Names<'n>,
    /// What the comprehensions around the node bind.
    bound: Vec<&'e str>,
    variables: BTreeSet<usize>,
    inputs: BTreeSet<usize>,
}

impl<'e> Walk<'_, '_, 'e> {
    fn expression(&mut self, node: &'e IdedExpr) -> Result<(), String> {
        match &node.expr {
            Expr::Unspecified | Expr::Literal(_) => Ok(()),
            Expr::Ident(name) => self.name(name),
            Expr::Select(select) => {
                match self.free(&select.operand) {
                    Some("vars") if self.sees_object() && !select.test => {
                        return self.variable(&select.field);
                    }
                    Some("lists") if self.sees_object() => return self.read(&select.field),
                    Some("inputs") if !select.test => return self.input(&select.field),
                    _ => {}
                }
                if !select.test
                    && qualified(node).is_some_and(|name| ENV.types().find_type(&name).is_some())
                {
                    return Ok(());
                }
                self.expression(&select.operand)
            }
            Expr::Call(call) => self.call(call),
            Expr::List(list) => self.all(&list.elements),
            Expr::Map(map) => map.entries.iter().try_for_each(|entry| match &entry.expr {
                EntryExpr::MapEntry(entry) => {
                    self.expression(&entry.key)?;
                    self.expression(&entry.value)
                }
                EntryExpr::StructField(field) => self.expression(&field.value),
            }),
            Expr::Struct(written) => Err(format!("there is no type `{}`", written.type_name)),
            Expr::Comprehension(comprehension) => {
                self.expression(&comprehension.iter_range)?;
                self.expression(&comprehension.accu_init)?;
                let outer = self.bound.len();
                self.bound.push(&comprehension.accu_var);
                self.expression(&comprehension.result)?;
                self.bound.push(&comprehension.iter_var);
                self.bound.extend(comprehension.iter_var2.as_deref());
                self.expression(&comprehension.loop_cond)?;
                self.expression(&comprehension.loop_step)?;
                self.bound.truncate(outer);
                Ok(())
            }
        }
    }

    fn call(&mut self, call: &'e CallExpr) -> Result<(), String> {
        let name = call.func_name.as_str();
        // `lists['name']` and `lists.?name`.
        if let [operand, key] = call.args.as_slice()
            && let Expr::Literal(LiteralValue::String(key)) = &key.expr
            && self.sees_object()
            && self.free(operand) == Some("lists")
            && [
                operators::OPT_SELECT,
                operators::INDEX,
                operators::OPT_INDEX,
            ]
            .contains(&name)
        {
            return self.read(key.inner());
        }
        match &call.target {
            Some(target) => {
                // `math.abs(x)`: the target is the function's namespace, not a name.
                if qualified(target)
                    .is_some_and(|namespace| ENV.function(&format!("{namespace}.{name}")).is_some())
                {
                    return self.all(&call.args);
                }
                function(name)?;
                self.expression(target)?;
            }
            None if OPERATORS.contains(&name) => {}
            None => function(name)?,
        }
        self.all(&call.args)
    }

    fn all(&mut self, nodes: &'e [IdedExpr]) -> Result<(), String> {
        nodes.iter().try_for_each(|node| self.expression(node))
    }

    /// The name `node` is, where it is an identifier that no comprehension binds.
    fn free(&self, node: &'e IdedExpr) -> Option<&'e str> {
        match &node.expr {
            Expr::Ident(name) if !self.bound.contains(&name.as_str()) => Some(name),
            _ => None,
        }
    }

    fn name(&mut self, name: &'e str) -> Result<(), String> {
        // `@` cannot be written: it starts what a macro binds.
        if name.starts_with('@') || self.bound.contains(&name) {
            return Ok(());
        }
        let in_action = matches!(self.names.scope, Scope::Action { .. });
        match name {
            "cells" if !self.sees_object() => Ok(()),
            "object" if self.sees_object() => Ok(()),
            "lists" if self.sees_object() => {
                self.names.used.reads.extend(0..self.names.reads.len());
                Ok(())
            }
            "now" if self.sees_object() => {
                self.names.used.now = true;
                Ok(())
            }
            "user" if in_action => {
                self.names.used.user = true;
                Ok(())
            }
            "created" if matches!(self.names.scope, Scope::Action { created: true, .. }) => Ok(()),
            "item" if self.names.item => Ok(()),
            "vars" if self.sees_object() => {
                Err("a variable is read by its name, as `vars.<name>`".to_owned())
            }
            "inputs" if in_action => {
                Err("an input is read by its name, as `inputs.<name>`".to_owned())
            }
            "cells" | "object" | "lists" | "now" | "item" | "vars" | "inputs" | "user"
            | "created" => Err(format!("`{name}` is not seen here")),
            _ if ENV.types().find_type(name).is_some() => Ok(()),
            _ => Err(format!("there is no `{name}`")),
        }
    }

    fn sees_object(&self) -> bool {
        !matches!(self.names.scope, Scope::Health)
    }

    fn variable(&mut self, name: &str) -> Result<(), String> {
        let index = self
            .names
            .variables
            .iter()
            .position(|variable| variable == name)
            .ok_or_else(|| format!("there is no variable `{name}`"))?;
        self.variables.insert(index);
        Ok(())
    }

    fn read(&mut self, name: &str) -> Result<(), String> {
        let index = self
            .names
            .reads
            .iter()
            .position(|read| read == name)
            .ok_or_else(|| format!("`reads` has no `{name}`"))?;
        self.names.used.reads.insert(index);
        Ok(())
    }

    fn input(&mut self, name: &str) -> Result<(), String> {
        let Scope::Action { inputs, before, .. } = self.names.scope else {
            return Err("`inputs` is not seen here".to_owned());
        };
        let index = inputs
            .iter()
            .position(|input| input == name)
            .ok_or_else(|| format!("there is no input `{name}`"))?;
        if index >= before {
            return Err(format!("the input `{name}` comes later"));
        }
        self.inputs.insert(index);
        Ok(())
    }
}

fn function(name: &str) -> Result<(), String> {
    ENV.function(name)
        .map(|_| ())
        .ok_or_else(|| format!("there is no function `{name}`"))
}

/// The dotted name `node` spells, if it is one: `a.b.c`.
fn qualified(node: &IdedExpr) -> Option<String> {
    match &node.expr {
        Expr::Ident(name) => Some(name.clone()),
        Expr::Select(select) if !select.test => {
            Some(format!("{}.{}", qualified(&select.operand)?, select.field))
        }
        _ => None,
    }
}

/// What CEL's own function of one value makes of it, as `string()` and `timestamp()` do.
pub(crate) fn call(function: &str, argument: Box<dyn Val>) -> Result<Computed, String> {
    let run = ENV
        .find_overload(function, &[CowVal::Borrowed(argument.as_ref())])
        .ok_or_else(|| format!("`{function}()` takes no such value"))?;
    let result = run(vec![CowVal::Owned(argument)]).map_err(|error| error.to_string())?;
    Computed::try_from(result.as_ref()).map_err(|error| error.to_string())
}

/// `json` as a CEL value that borrows its texts. A whole number is an `int`, as the Kubernetes
/// API server reads it, and a `uint` only past what an `int` holds.
pub(crate) fn bind(json: &Json) -> Box<dyn Val + '_> {
    match json {
        Json::Null => Box::new(CelNull),
        Json::Bool(flag) => Box::new(CelBool::from(*flag)),
        Json::Number(number) => {
            if let Some(int) = number.as_i64() {
                Box::new(CelInt::from(int))
            } else if let Some(uint) = number.as_u64() {
                Box::new(CelUInt::from(uint))
            } else {
                Box::new(CelDouble::from(number.as_f64().unwrap_or(f64::NAN)))
            }
        }
        Json::String(text) => Box::new(CelString::from(text.as_str())),
        Json::Array(items) => Box::new(CelList::from(items.iter().map(bind).collect::<Vec<_>>())),
        Json::Object(fields) => Box::new(CelMap::from(
            fields
                .iter()
                .map(|(key, value)| (CelMapKey::from(key.as_str()), bind(value)))
                .collect::<HashMap<_, _>>(),
        )),
    }
}
