import * as v from "valibot";
import type { Cell, ResourceRef } from "@twigo/protocol";
import type {
  CommandDescriptor,
  Lookup,
  MenuId,
  Outcome,
  Workbench,
} from "@twigo/workbench";
import type { ListStatuses } from "./list/listStatus";
import { OBJECT_SUBJECT } from "./object/pageStates";
import {
  cellsOf,
  listIn,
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
  const uri = listIn(lookup);
  const selected = uri === undefined ? undefined : selection.get(uri);
  const space = uri === undefined ? undefined : parseListUri(uri)?.space;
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

/**
 * Asks `what` of the marked rows of the list a command was run from, as the
 * objects it acts on, and takes the marks off those that nothing is left to do
 * for once it ends.
 */
export async function onMarked(
  selection: Selection,
  statuses: ListStatuses,
  lookup: Lookup,
  what: (space: string, targets: ResourceRef[]) => Promise<Outcome>,
): Promise<void> {
  const uri = listIn(lookup);
  const list = uri === undefined ? undefined : parseListUri(uri);
  if (uri === undefined || !list) return;
  // The list's, which a selected workload's keys do not say.
  const namespaced = statuses.get(uri)?.query?.namespaced === true;
  const marked = [...selection.marks(uri)].map((id) => {
    const { namespace, name } = objectOfRow(id, namespaced);
    const target: ResourceRef = {
      gvr: list.gvr,
      namespaced,
      namespace: namespace ?? null,
      name,
    };
    return { id, target };
  });
  const targets = marked.map(({ target }) => target);
  const outcome = await what(list.space, targets);
  const done =
    outcome.state === "done"
      ? targets
      : outcome.state === "stopped" || outcome.state === "failed"
        ? outcome.done
        : [];
  const keys = new Set(done.map(keyOf));
  const ended = marked.filter(({ target }) => keys.has(keyOf(target)));
  selection.mark(
    uri,
    ended.map(({ id }) => id),
    false,
  );
}

/** Tells apart the objects of one resource. */
const keyOf = ({ namespace, name }: ResourceRef): string =>
  `${namespace ?? ""}/${name}`;

/** A command on a list's selected row or on its marked rows, and the menus that place it. */
export interface Verb {
  readonly id: string;
  readonly title: string;
  readonly icon?: CommandDescriptor["icon"];
  /** Where it applies: the details keep its place there while a requirement fails. */
  readonly when?: string;
  readonly requires?: CommandDescriptor["requires"];
  readonly danger?: true;
  readonly sends?: CommandDescriptor["sends"];
  /** Each menu, its group, and where it is pinned there. */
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
  const needs = marked ? "listMarked" : "resource.selected";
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
