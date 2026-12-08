import type { When } from "./when";

/**
 * VS Code's normalized `when` and the implication it proves between two of
 * them, which its keybinding resolver removes defaults by (`ContextKeyExpr`
 * and `implies` in contextkey.ts, `whenIsEntirelyIncluded` in
 * keybindingResolver.ts, both at 1.144.0). The parser has pushed each `!` into
 * what it negates, so `a >= 5` and `!(a < 5)` are one expression, an `&&` over
 * an `||` is distributed into an `||` of `&&`s, and the terms of both are
 * sorted and made unique. What a normalized form does not show is not proved.
 */
type Expr =
  | { readonly type: "true" | "false" }
  | { readonly type: "defined" | "not"; readonly key: string }
  | {
      readonly type: "equals" | "notEquals";
      readonly key: string;
      readonly value: string;
    }
  | {
      readonly type: "greater" | "greaterEquals" | "smaller" | "smallerEquals";
      readonly key: string;
      readonly value: number;
    }
  | {
      readonly type: "regex" | "notRegex";
      readonly key: string;
      readonly regex: RegExp;
    }
  | {
      readonly type: "in" | "notIn";
      readonly key: string;
      readonly list: string;
    }
  | { readonly type: "and" | "or"; readonly terms: readonly Expr[] };

const TRUE: Expr = { type: "true" };
const FALSE: Expr = { type: "false" };

/** The order of the terms of an `&&` or an `||`: VS Code's `ContextKeyExprType`. */
const RANK: Readonly<Record<Expr["type"], number>> = {
  false: 0,
  true: 1,
  defined: 2,
  not: 3,
  equals: 4,
  notEquals: 5,
  and: 6,
  regex: 7,
  notRegex: 8,
  or: 9,
  in: 10,
  notIn: 11,
  greater: 12,
  greaterEquals: 13,
  smaller: 14,
  smallerEquals: 15,
};

/**
 * Whether it is provable that `a` implies `b`, where either may be no `when`:
 * VS Code's `whenIsEntirelyIncluded`. Structural, with no limit on the
 * expressions' size.
 */
export function whenIsEntirelyIncluded(
  a: When | undefined,
  b: When | undefined,
): boolean {
  const included = b && normalize(b);
  if (!included || included.type === "true") return true;
  const implying = a && normalize(a);
  if (!implying || implying.type === "true") return false;
  return implies(implying, included);
}

function normalize(when: When): Expr {
  switch (when.op) {
    case "true":
      return TRUE;
    case "false":
      return FALSE;
    case "has":
      return { type: "defined", key: when.key };
    case "not":
      return negate(normalize(when.term));
    case "==":
      return { type: "equals", key: when.key, value: when.value };
    case "!=":
      return { type: "notEquals", key: when.key, value: when.value };
    case "<":
      return { type: "smaller", key: when.key, value: when.value };
    case "<=":
      return { type: "smallerEquals", key: when.key, value: when.value };
    case ">":
      return { type: "greater", key: when.key, value: when.value };
    case ">=":
      return { type: "greaterEquals", key: when.key, value: when.value };
    case "=~":
      return { type: "regex", key: when.key, regex: when.regex };
    case "in":
      return { type: "in", key: when.key, list: when.list };
    case "&&":
      return and(when.terms.map(normalize), true);
    case "||":
      return or(when.terms.map(normalize), true);
  }
}

function negate(expr: Expr): Expr {
  switch (expr.type) {
    case "true":
      return FALSE;
    case "false":
      return TRUE;
    case "defined":
      return { type: "not", key: expr.key };
    case "not":
      return { type: "defined", key: expr.key };
    case "equals":
      return { type: "notEquals", key: expr.key, value: expr.value };
    case "notEquals":
      return { type: "equals", key: expr.key, value: expr.value };
    case "greater":
      return { type: "smallerEquals", key: expr.key, value: expr.value };
    case "greaterEquals":
      return { type: "smaller", key: expr.key, value: expr.value };
    case "smaller":
      return { type: "greaterEquals", key: expr.key, value: expr.value };
    case "smallerEquals":
      return { type: "greater", key: expr.key, value: expr.value };
    case "regex":
      return { type: "notRegex", key: expr.key, regex: expr.regex };
    case "notRegex":
      return { type: "regex", key: expr.key, regex: expr.regex };
    case "in":
      return { type: "notIn", key: expr.key, list: expr.list };
    case "notIn":
      return { type: "in", key: expr.key, list: expr.list };
    case "and":
      return or(expr.terms.map(negate), true);
    case "or": {
      // `!(a || b)` is `!a && !b`, and there are no parentheses to keep an
      // `||` inside an `&&`, so each pair of negated terms is distributed.
      const combined = expr.terms.map(negate).reduce((left, right) =>
        or(
          alternatives(left).flatMap((l) =>
            alternatives(right).map((r) => and([l, r], false)),
          ),
          false,
        ),
      );
      return or([combined], true);
    }
  }
}

function alternatives(expr: Expr): readonly Expr[] {
  return expr.type === "or" ? expr.terms : [expr];
}

/** `a && b` of normalized terms: flat, sorted, unique, with an `||` among them distributed. */
function and(items: readonly Expr[], contradictions: boolean): Expr {
  let terms: Expr[] = [];
  for (const item of items) {
    if (item.type === "true") continue;
    if (item.type === "false") return FALSE;
    if (item.type === "and") terms.push(...item.terms);
    else terms.push(item);
  }
  if (terms.length === 0) return TRUE;
  if (terms.length === 1) return terms[0] ?? TRUE;
  terms = unique(terms.sort(compare));
  while (terms.length > 1) {
    const [second, last] = terms.slice(-2);
    if (last?.type !== "or" || second === undefined) break;
    terms.splice(-2);
    const distributed = or(
      last.terms.map((alternative) =>
        and([alternative, second], contradictions),
      ),
      terms.length === 0,
    );
    terms.push(distributed);
    terms.sort(compare);
  }
  if (terms.length === 1) return terms[0] ?? TRUE;
  if (contradictions && hasNegated(terms)) return FALSE;
  return { type: "and", terms };
}

/** `a || b` of normalized terms: flat, sorted and unique. */
function or(items: readonly Expr[], tautologies: boolean): Expr {
  let terms: Expr[] = [];
  for (const item of items) {
    if (item.type === "false") continue;
    if (item.type === "true") return TRUE;
    if (item.type === "or") terms.push(...item.terms);
    else terms.push(item);
  }
  if (terms.length === 0) return FALSE;
  terms = unique(terms.sort(compare));
  if (terms.length === 1) return terms[0] ?? FALSE;
  if (tautologies && hasNegated(terms)) return TRUE;
  return { type: "or", terms };
}

/** Whether a term is the negation of a later one, as `a && !a` and `a || !a` are. */
function hasNegated(terms: readonly Expr[]): boolean {
  return terms.some((term, at) =>
    terms.slice(at + 1).some((later) => compare(negate(term), later) === 0),
  );
}

function unique(sorted: readonly Expr[]): Expr[] {
  const kept: Expr[] = [];
  for (const term of sorted) {
    const previous = kept[kept.length - 1];
    if (previous === undefined || compare(previous, term) !== 0) {
      kept.push(term);
    }
  }
  return kept;
}

function implies(p: Expr, q: Expr): boolean {
  if (p.type === "false" || q.type === "true") return true;
  if (p.type === "or") {
    return q.type === "or" && allIncluded(p.terms, q.terms);
  }
  if (q.type === "or") return q.terms.some((term) => implies(p, term));
  if (p.type === "and") {
    if (q.type === "and") return allIncluded(q.terms, p.terms);
    return p.terms.some((term) => implies(term, q));
  }
  return compare(p, q) === 0;
}

/** Whether every term of `p` is among those of `q`, both sorted. */
function allIncluded(p: readonly Expr[], q: readonly Expr[]): boolean {
  let pAt = 0;
  let qAt = 0;
  for (let a = p[pAt], b = q[qAt]; a && b; a = p[pAt], b = q[qAt]) {
    const order = compare(a, b);
    if (order < 0) return false;
    if (order === 0) pAt++;
    qAt++;
  }
  return pAt === p.length;
}

/** VS Code's `cmp`, with the flags of a regex told apart, which its `cmp` and `equals` leave out. */
function compare(a: Expr, b: Expr): number {
  if (a.type !== b.type) return RANK[a.type] - RANK[b.type];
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

function operands(expr: Expr): readonly [string, string | number] {
  switch (expr.type) {
    case "true":
    case "false":
    case "and":
    case "or":
      return ["", ""];
    case "defined":
    case "not":
      return [expr.key, ""];
    case "equals":
    case "notEquals":
    case "greater":
    case "greaterEquals":
    case "smaller":
    case "smallerEquals":
      return [expr.key, expr.value];
    case "regex":
    case "notRegex":
      return [expr.key, `/${expr.regex.source}/${expr.regex.flags}`];
    case "in":
    case "notIn":
      return [expr.key, expr.list];
  }
}
