import type { When } from "./when";

/**
 * The form VS Code's parser gives a `when`, which `ContextKeyAndExpr.create`
 * and `ContextKeyOrExpr.create` make as it builds each `&&` and `||`
 * (contextkey.ts at 1.144.0): flat, the terms sorted and unique, an `||`
 * among the terms of an `&&` distributed into an `||` of `&&`s, `x || !x`
 * true and `x && !x` false. `negate` is VS Code's `negate` of such a form.
 * Evaluation, a removal's implication and the hint's truth table all read this
 * one form, so they agree on every expression.
 */

const TRUE: When = { op: "true" };
const FALSE: When = { op: "false" };

/** The work one parse may do, counted in the terms it makes, before its `when` is too large. */
export const MAX_TERMS = 10000;

/** A `when` whose form takes more work to build than {@link MAX_TERMS} terms, though it may end as few. */
export class WhenTooLarge extends Error {
  constructor() {
    super(
      `building the when's form takes more work than ${String(MAX_TERMS)} terms`,
    );
    this.name = "WhenTooLarge";
  }
}

/** What one parse has left to build with: every term that `and`, `or` and `negate` make counts, the ones the form drops too, since distributing an `||` doubles a form with each pair of alternatives. */
export class Budget {
  #left = MAX_TERMS;

  spend(terms: number): void {
    this.#left -= terms;
    if (this.#left < 0) throw new WhenTooLarge();
  }
}

/**
 * The negation of each `&&` and `||` that `negate` made, and of the one it
 * made it of, as VS Code's `negated` field holds them: the negation of a
 * negation is the expression itself, where negating its distributed form
 * again would not give it back.
 */
const negations = new WeakMap<When, When>();

/** `a && b` of terms in this form. `contradictions` is VS Code's `extraRedundantCheck`: whether `a && !a` is false. */
export function and(
  items: readonly When[],
  contradictions: boolean,
  budget: Budget,
): When {
  let terms: When[] = [];
  for (const item of items) {
    if (item.op === "true") continue;
    if (item.op === "false") return FALSE;
    if (item.op === "&&") terms.push(...item.terms);
    else terms.push(item);
  }
  budget.spend(terms.length);
  if (terms.length === 0) return TRUE;
  if (terms.length === 1) return terms[0] ?? TRUE;
  terms = unique(terms.sort(compare));
  while (terms.length > 1) {
    const [second, last] = terms.slice(-2);
    if (last?.op !== "||" || second === undefined) break;
    terms.splice(-2);
    const distributed = or(
      last.terms.map((alternative) =>
        and([alternative, second], contradictions, budget),
      ),
      terms.length === 0,
      budget,
    );
    terms.push(distributed);
    terms.sort(compare);
  }
  if (terms.length === 1) return terms[0] ?? TRUE;
  if (contradictions && hasNegated(terms, budget)) return FALSE;
  return { op: "&&", terms };
}

/** `a || b` of terms in this form. `tautologies` is VS Code's `extraRedundantCheck`: whether `a || !a` is true. `negated` is the expression that the result negates. */
export function or(
  items: readonly When[],
  tautologies: boolean,
  budget: Budget,
  negated?: When,
): When {
  let terms: When[] = [];
  for (const item of items) {
    if (item.op === "false") continue;
    if (item.op === "true") return TRUE;
    if (item.op === "||") terms.push(...item.terms);
    else terms.push(item);
  }
  budget.spend(terms.length);
  if (terms.length === 0) return FALSE;
  terms = unique(terms.sort(compare));
  if (terms.length === 1) return terms[0] ?? FALSE;
  if (tautologies && hasNegated(terms, budget)) return TRUE;
  const made: When = { op: "||", terms };
  if (negated) negations.set(made, negated);
  return made;
}

/**
 * `!` of an expression in this form, as VS Code's `negate` makes it: `&&` and
 * `||` swap over negated terms, and a comparison becomes its opposite, which
 * is no logical not where the key holds no number, `!(a < 5)` being `a >= 5`,
 * which an unset `a` does not satisfy either.
 */
export function negate(when: When, budget: Budget): When {
  if (when.op !== "&&" && when.op !== "||") budget.spend(1);
  switch (when.op) {
    case "true":
      return FALSE;
    case "false":
      return TRUE;
    case "has":
    case "in":
    case "=~":
      return { op: "not", term: when };
    case "not":
      return when.term;
    case "==":
      return { op: "!=", key: when.key, value: when.value };
    case "!=":
      return { op: "==", key: when.key, value: when.value };
    case "<":
      return { op: ">=", key: when.key, value: when.value };
    case "<=":
      return { op: ">", key: when.key, value: when.value };
    case ">":
      return { op: "<=", key: when.key, value: when.value };
    case ">=":
      return { op: "<", key: when.key, value: when.value };
    case "&&":
      return remembered(when, () =>
        or(
          when.terms.map((term) => negate(term, budget)),
          true,
          budget,
          when,
        ),
      );
    case "||":
      return remembered(when, () => {
        // `!(a || b)` is `!a && !b`, and there are no parentheses to keep an
        // `||` inside an `&&`, so each pair of negated terms is distributed.
        const combined = when.terms
          .map((term) => negate(term, budget))
          .reduce((left, right) =>
            or(
              alternatives(left).flatMap((l) =>
                alternatives(right).map((r) => and([l, r], false, budget)),
              ),
              false,
              budget,
            ),
          );
        return or([combined], true, budget, when);
      });
  }
}

function remembered(when: When, make: () => When): When {
  let negated = negations.get(when);
  if (!negated) {
    negated = make();
    negations.set(when, negated);
  }
  return negated;
}

function alternatives(when: When): readonly When[] {
  return when.op === "||" ? when.terms : [when];
}

/** Whether a term is the negation of a later one, as `a && !a` and `a || !a` are. */
function hasNegated(terms: readonly When[], budget: Budget): boolean {
  const negations = terms.map((term) => negate(term, budget));
  return negations.some((negation, at) =>
    terms.slice(at + 1).some((later) => compare(negation, later) === 0),
  );
}

function unique(sorted: readonly When[]): When[] {
  const kept: When[] = [];
  for (const term of sorted) {
    const previous = kept[kept.length - 1];
    if (previous === undefined || compare(previous, term) !== 0) {
      kept.push(term);
    }
  }
  return kept;
}

/** The order of the terms of an `&&` or an `||`: VS Code's `ContextKeyExprType`, which a `not` takes from its term. */
function rank(when: When): number {
  switch (when.op) {
    case "false":
      return 0;
    case "true":
      return 1;
    case "has":
      return 2;
    case "not":
      return { has: 3, "=~": 8, in: 11 }[when.term.op];
    case "==":
      return 4;
    case "!=":
      return 5;
    case "&&":
      return 6;
    case "=~":
      return 7;
    case "||":
      return 9;
    case "in":
      return 10;
    case ">":
      return 12;
    case ">=":
      return 13;
    case "<":
      return 14;
    case "<=":
      return 15;
  }
}

/** VS Code's `cmp`, with the flags of a regex told apart, which its `cmp` and `equals` leave out. */
export function compare(a: When, b: When): number {
  if (rank(a) !== rank(b)) return rank(a) - rank(b);
  if ("terms" in a && "terms" in b) {
    if (a.terms.length !== b.terms.length) {
      return a.terms.length - b.terms.length;
    }
    for (const [at, term] of a.terms.entries()) {
      const other = b.terms[at];
      const order = other && compare(term, other);
      if (order) return order;
    }
    return 0;
  }
  const [aKey, aValue] = operands(a);
  const [bKey, bValue] = operands(b);
  if (aKey !== bKey) return aKey < bKey ? -1 : 1;
  if (aValue !== bValue) return aValue < bValue ? -1 : 1;
  return 0;
}

function operands(when: When): readonly [string, string | number] {
  switch (when.op) {
    case "true":
    case "false":
    case "&&":
    case "||":
      return ["", ""];
    case "has":
      return [when.key, ""];
    case "not":
      return operands(when.term);
    case "==":
    case "!=":
    case "<":
    case "<=":
    case ">":
    case ">=":
      return [when.key, when.value];
    case "=~":
      return [when.key, `/${when.regex.source}/${when.regex.flags}`];
    case "in":
      return [when.key, when.list];
  }
}
