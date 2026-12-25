import type { Column, Gvr } from "@twigo/protocol";
import { CHEVRON_WIDTH } from "@twigo/ui";
import { columnRule, READY_COLUMN, STATUS_COLUMN } from "../columns";
import { PODS } from "../kinds";
import type { ShownColumn } from "./cells";

/**
 * The column a list draws how its rows' pods stand in, in place of the Ready
 * of a kind that wants a number of pods, and of the Status and the Ready of
 * pods grouped by workload. It has a width and a place in the column chooser
 * of its own, and sorts by Ready.
 */
export const PODS_COLUMN = "Pods";

/** An icon before a name and the gap after it. */
export const KIND_LEAD = 20;
/** A measure's figure and the track before it. */
const MEASURED_WIDTH = 104;
/** As wide as the shares of twelve pods and a ratio of up to `1000/1000`. */
const SHARES = { title: PODS_COLUMN, width: 240 } as const;
/** As wide as a ratio of up to `1000/1000` alone. */
const RATIO_WIDTH = 88;

export const isPods = ({ group, resource }: Gvr): boolean =>
  group === PODS.group && resource === PODS.resource;

/**
 * A column as the list draws it: a name with room for what stands before it,
 * a measure with room for its track, and how the rows' pods stand as Pods,
 * which in pods grouped by workload is a pod's Status on the pod's own row.
 */
export function drawn(
  gvr: Gvr,
  columns: readonly Column[],
  column: Column,
  index: number,
  tree: boolean,
): Pick<ShownColumn, "name" | "rule" | "pods" | "times"> {
  const at = (name: string) => columns.findIndex((each) => each.name === name);
  const { name } = column;
  const rule = columnRule(gvr, column);
  if (rule.times !== undefined) return { name, rule, times: at(rule.times) };
  if (rule.metric) return { name, rule: { ...rule, width: MEASURED_WIDTH } };
  if (rule.primary && (tree || wanted(gvr))) {
    const lead = KIND_LEAD + (tree ? CHEVRON_WIDTH : 0);
    return { name, rule: { ...rule, width: rule.width + lead } };
  }
  if (tree && name === STATUS_COLUMN)
    return {
      name: PODS_COLUMN,
      rule: { ...rule, ...SHARES },
      pods: { ready: at(READY_COLUMN), narrow: rule.width },
    };
  if (!rule.pods) return { name, rule };
  const { over } = rule.pods;
  return {
    name: PODS_COLUMN,
    rule: {
      ...rule,
      ...SHARES,
      cell: "ratio",
      align: "start",
      figures: true,
      followsRow: true,
    },
    pods: {
      ready: index,
      ...(over !== undefined && { wanted: at(over) }),
      narrow: RATIO_WIDTH,
    },
  };
}

/** The server's columns that Pods stands for in a list of the kind. */
export function drawnAsPods(gvr: Gvr, byWorkload: boolean): readonly string[] {
  if (isPods(gvr)) return byWorkload ? [STATUS_COLUMN, READY_COLUMN] : [];
  return wanted(gvr) ? [READY_COLUMN] : [];
}

/** Whether a change of the server's column changes the Pods cell of a row, or of a `workload`'s. */
export function changesPods(
  gvr: Gvr,
  column: string,
  workload: boolean,
): boolean {
  if (column === READY_COLUMN) return true;
  return isPods(gvr)
    ? column === STATUS_COLUMN && !workload
    : column === wanted(gvr)?.over;
}

function wanted(gvr: Gvr) {
  return columnRule(gvr, { name: READY_COLUMN, kind: "string", priority: 0 })
    .pods;
}
