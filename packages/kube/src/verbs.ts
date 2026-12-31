import * as v from "valibot";
import type { Cell, ResourceRef } from "@twigo/protocol";
import type {
  CommandDescriptor,
  Lookup,
  MenuId,
  Workbench,
} from "@twigo/workbench";
import type { ListStatuses } from "./list/listStatus";
import { OBJECT_SUBJECT } from "./object/pageStates";
import {
  cellsOf,
  LIST_URI,
  objectOf,
  objectOfRow,
  type Selection,
} from "./selection";
import { parseListUri } from "./uri";

/**
 * The replicas a row says its object wants: a ReplicaSet's Desired, or what
 * follows the slash of a Deployment's or StatefulSet's Ready.
 */
export function replicasOf(
  cell: (column: string) => Cell | undefined,
): number | undefined {
  const desired = cell("Desired");
  if (typeof desired === "number") return desired;
  if (typeof desired === "string" && /^\d+$/.test(desired))
    return Number(desired);
  const ready = cell("Ready");
  const wanted =
    typeof ready === "string" ? Number(ready.split("/")[1]) : Number.NaN;
  return Number.isInteger(wanted) ? wanted : undefined;
}

/**
 * The object a command acts on, as an object's page names it: the commands of
 * `resource/details` take it from their argument where there is one, and from
 * the list's selected row where there is not.
 */
const SUBJECT = v.object({
  space: v.string(),
  gvr: v.object({
    group: v.string(),
    version: v.string(),
    resource: v.string(),
  }),
  kind: v.string(),
  namespaced: v.boolean(),
  namespace: v.optional(v.string()),
  name: v.string(),
  /** What a row says it wants, which Scale offers as its start. */
  replicas: v.optional(v.number()),
});

export type Subject = v.InferOutput<typeof SUBJECT>;

/** The object a command is asked about: its argument's, else the object editor's it is run from, else the selected row's. */
export function subjectOf(
  selection: Selection,
  lookup: Lookup,
  args: unknown,
): Subject | undefined {
  const given = v.safeParse(SUBJECT, args);
  if (given.success) return given.output;
  const editor = lookup(OBJECT_SUBJECT);
  if (typeof editor === "string") return v.parse(SUBJECT, JSON.parse(editor));
  const uri = lookup(LIST_URI);
  const selected = typeof uri === "string" ? selection.get(uri) : undefined;
  const space = typeof uri === "string" ? parseListUri(uri)?.space : undefined;
  if (!selected || space === undefined) return undefined;
  const { gvr, kind, namespaced } = selected;
  const { namespace, name } = objectOf(selected);
  const replicas = replicasOf(cellsOf(selected));
  return {
    space,
    gvr,
    kind,
    namespaced,
    ...(namespace !== undefined && { namespace }),
    name,
    ...(replicas !== undefined && { replicas }),
  };
}

export const reference = (subject: Subject): ResourceRef => ({
  gvr: subject.gvr,
  namespaced: subject.namespaced,
  namespace: subject.namespace ?? null,
  name: subject.name,
});

/** The marked rows of the list a command was run from, as the objects it acts on. */
export function markedIn(
  selection: Selection,
  statuses: ListStatuses,
  lookup: Lookup,
) {
  const uri = lookup(LIST_URI);
  const list = typeof uri === "string" ? parseListUri(uri) : undefined;
  if (typeof uri !== "string" || !list) return undefined;
  // The list's, which a selected workload's keys do not say.
  const namespaced = statuses.get(uri)?.query?.namespaced === true;
  const marked = [...selection.marks(uri)];
  const targets = marked.map((id): ResourceRef => {
    const { namespace, name } = objectOfRow(id, namespaced);
    return {
      gvr: list.gvr,
      namespaced,
      namespace: namespace ?? null,
      name,
    };
  });
  return {
    space: list.space,
    targets,
    /** Takes the marks off, once what was asked of them is done. */
    unmark: () => {
      selection.mark(uri, marked, false);
    },
  };
}

/** A command on a list's selected or marked rows, and the menus that place it. */
export interface Verb {
  readonly id: string;
  readonly title: string;
  readonly icon?: CommandDescriptor["icon"];
  /** Where it applies: the details keep its place there while a requirement fails. */
  readonly when?: string;
  readonly requires?: CommandDescriptor["requires"];
  readonly danger?: true;
  readonly sends?: CommandDescriptor["sends"];
  /** Each menu, its group, and in `resource/details` where it is pinned. */
  readonly menus: readonly (readonly [MenuId, string, string?])[];
  /** Where it stands among its group. */
  readonly order: number;
  readonly run: (lookup: Lookup, args: unknown) => void | Promise<void>;
}

/** Registers the command and its menu items, and gives what takes them back. */
export function registerVerb(
  { commands, menus }: Pick<Workbench, "commands" | "menus">,
  {
    id,
    title,
    icon,
    when,
    requires = [],
    danger,
    sends,
    menus: placed,
    order,
    run,
  }: Verb,
): () => void {
  // The row's details and the marked rows' bar sit beside the grid, so a
  // command needs a selected row or marks, not the grid's focus.
  const marked = placed.some(([menu]) => menu === "resource/marked");
  const rows = placed.some(([menu]) => menu !== "resource/marked");
  const needs = !marked
    ? "resource.selected"
    : rows
      ? "(resource.selected || listMarked)"
      : "listMarked";
  const taken = [
    commands.register({
      id,
      title,
      category: "Resource",
      ...(icon && { icon }),
      enablement: when ? `${needs} && ${when}` : needs,
      ...(requires.length > 0 && { requires }),
      ...(danger && { danger }),
      ...(sends && { sends }),
      run: (args, lookup) => run(lookup, args),
    }),
  ];
  // The details keep a verb in its place while it cannot run, saying why;
  // the other menus leave it out.
  const runs = [when, ...requires.map((needed) => needed.when)]
    .filter((part) => part !== undefined)
    // A requirement may hold an `||`, which `&&` would bind tighter.
    .map((part) => `(${part})`)
    .join(" && ");
  for (const [menu, group, pin] of placed) {
    const shown = menu === "resource/details" ? when : runs;
    taken.push(
      menus.append(menu, {
        command: id,
        group,
        order,
        ...(shown && { when: shown }),
        ...(pin && { pin }),
      }),
    );
  }
  return () => {
    for (const take of taken) take();
  };
}
