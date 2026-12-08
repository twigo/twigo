import { compare } from "./form";
import type { When } from "./when";

/**
 * Whether it is provable that `a` implies `b`, where either may be no `when`:
 * VS Code's `whenIsEntirelyIncluded` (keybindingResolver.ts) over its
 * `implies` (contextkey.ts, both at 1.144.0), which its keybinding resolver
 * removes defaults by. Structural, with no limit on the expressions' size,
 * over the form the parser gives them: what that form does not show is not
 * proved.
 */
export function whenIsEntirelyIncluded(
  a: When | undefined,
  b: When | undefined,
): boolean {
  if (!b || b.op === "true") return true;
  if (!a || a.op === "true") return false;
  return implies(a, b);
}

function implies(p: When, q: When): boolean {
  if (p.op === "false" || q.op === "true") return true;
  if (p.op === "||") {
    return q.op === "||" && allIncluded(p.terms, q.terms);
  }
  if (q.op === "||") return q.terms.some((term) => implies(p, term));
  if (p.op === "&&") {
    if (q.op === "&&") return allIncluded(q.terms, p.terms);
    return p.terms.some((term) => implies(term, q));
  }
  return compare(p, q) === 0;
}

/** Whether every term of `p` is among those of `q`, both sorted. */
function allIncluded(p: readonly When[], q: readonly When[]): boolean {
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
