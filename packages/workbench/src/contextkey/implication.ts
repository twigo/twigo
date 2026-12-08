import type { When } from "./when";

type Formula =
  | { readonly kind: "const"; readonly value: boolean }
  | { readonly kind: "atom"; readonly id: string }
  | { readonly kind: "not"; readonly term: Formula }
  | { readonly kind: "and" | "or"; readonly terms: readonly Formula[] };

const TRUE: Formula = { kind: "const", value: true };
const FALSE: Formula = { kind: "const", value: false };

/** More atoms than this are not weighed: the answer is that nothing is covered. */
const MAX_ATOMS = 12;

/**
 * Whether `when` holds only where at least one of `others` holds (none is
 * always true), as far as it can be shown from the structure of the
 * expressions: every comparison counts as a fact of its own, with no relation
 * to the others, so `a == 1` does not rule out `a == 2`. Where it cannot be
 * shown the answer is false.
 */
export function covers(
  when: When | undefined,
  others: readonly (When | undefined)[],
): boolean {
  const covered: Formula = { kind: "or", terms: others.map(formulaOf) };
  const counterexample: Formula = {
    kind: "and",
    terms: [formulaOf(when), { kind: "not", term: covered }],
  };
  const atoms = new Set<string>();
  collect(counterexample, atoms);
  return atoms.size <= MAX_ATOMS && !satisfiable(counterexample, [...atoms]);
}

function formulaOf(when: When | undefined): Formula {
  if (when === undefined) return TRUE;
  switch (when.op) {
    case "true":
      return TRUE;
    case "false":
      return FALSE;
    case "not":
      return { kind: "not", term: formulaOf(when.term) };
    case "&&":
      return { kind: "and", terms: when.terms.map(formulaOf) };
    case "||":
      return { kind: "or", terms: when.terms.map(formulaOf) };
    case "!=":
      return {
        kind: "not",
        term: formulaOf({ op: "==", key: when.key, value: when.value }),
      };
    case "has":
    case "==":
    case "<":
    case "<=":
    case ">":
    case ">=":
    case "=~":
    case "in":
      return {
        kind: "atom",
        id: JSON.stringify(when, (_, value: unknown) =>
          value instanceof RegExp ? String(value) : value,
        ),
      };
  }
}

function collect(formula: Formula, atoms: Set<string>): void {
  switch (formula.kind) {
    case "const":
      return;
    case "atom":
      atoms.add(formula.id);
      return;
    case "not":
      collect(formula.term, atoms);
      return;
    case "and":
    case "or":
      for (const term of formula.terms) collect(term, atoms);
  }
}

function satisfiable(formula: Formula, atoms: readonly string[]): boolean {
  for (let mask = 0; mask < 1 << atoms.length; mask++) {
    const truths = new Set(atoms.filter((_, at) => (mask & (1 << at)) !== 0));
    if (holds(formula, truths)) return true;
  }
  return false;
}

function holds(formula: Formula, truths: ReadonlySet<string>): boolean {
  switch (formula.kind) {
    case "const":
      return formula.value;
    case "atom":
      return truths.has(formula.id);
    case "not":
      return !holds(formula.term, truths);
    case "and":
      return formula.terms.every((term) => holds(term, truths));
    case "or":
      return formula.terms.some((term) => holds(term, truths));
  }
}
