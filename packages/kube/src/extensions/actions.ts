import {
  Archive,
  CircleArrowUp,
  CircleCheck,
  CirclePause,
  CirclePlay,
  CirclePlus,
  CircleStop,
  KeyRound,
  Pencil,
  RefreshCw,
  Rewind,
  RotateCcw,
  Zap,
  type LucideIcon,
} from "lucide-react";
import * as v from "valibot";
import type {
  ActionIcon,
  ActionRef,
  ExtensionAction,
  ExtensionKind,
  Gvr,
  Resource,
  ResourceRef,
  RowAction,
} from "@twigo/protocol";
import type { ActionGroups } from "@twigo/ui";
import type { Lookup, Workbench } from "@twigo/workbench";
import { pluralTitle } from "../kinds";
import type { ListServices } from "../services";
import {
  onMarked,
  reference,
  registerVerb,
  subjectOf,
  type Subject,
  type Verb,
} from "../verbs";

/** The words an extension's file writes for an action's icon; one without takes Twigo's own. */
const ICONS: Readonly<Record<ActionIcon, LucideIcon>> = {
  sync: RefreshCw,
  restart: RotateCcw,
  back: Rewind,
  stop: CircleStop,
  pause: CirclePause,
  resume: CirclePlay,
  create: CirclePlus,
  edit: Pencil,
  approve: CircleCheck,
  upgrade: CircleArrowUp,
  archive: Archive,
  key: KeyRound,
};

/** What a row of a table fills in. */
const GIVEN = v.object({ inputs: v.record(v.string(), v.unknown()) });

/** Stable, and apart for two kinds of one extension that name an action alike, since a person may bind a key to it. */
export const actionCommandId = (
  { extension, name }: ActionRef,
  { group, resource }: Pick<Gvr, "group" | "resource">,
) =>
  ["k8s.extension", extension, name, resource, group].filter(Boolean).join(".");

const namedAs = ({ extension, name }: ActionRef) => `${extension}/${name}`;

/** The value of `resource.actions` on an object's page: what its header says holds now. */
export const offeredKey = (offered: readonly ActionRef[] = []) =>
  `;${offered.map(namedAs).join(";")};`;

/** In a `when`'s regex literal, where a `/` ends it. */
const literal = (text: string) => text.replace(/[\\^$.*+?()[\]{}|/]/g, "\\$&");

/** RBAC for the one write an action makes, to the selected row or to every marked one. */
function requiresOf(
  { writes }: ExtensionAction,
  served: (group: string, kind: string) => Resource | undefined,
  on: "row" | "marks",
): NonNullable<Verb["requires"]> {
  const [ask, statusServed, it, its] =
    on === "row"
      ? ["", "resource.statusServed", "it", "its"]
      : ["marked.", "marked.statusServed", "them all", "their"];
  const patch = `${ask}resource.capability.patch`;
  switch (writes.what) {
    case "object":
      return [{ when: patch, reason: `You may not patch ${it}` }];
    case "status":
      return [
        {
          when: `!${statusServed} || ${patch}/status`,
          reason: `You may not patch ${its} status`,
        },
        {
          when: `${statusServed} || ${patch}`,
          reason: `You may not patch ${it}`,
        },
      ];
    case "create": {
      if (writes.elsewhere) return [];
      // A review names a resource by its plural, which only discovery says.
      const made = served(writes.group, writes.kind);
      if (!made) return [];
      const { group, resource } = made.gvr;
      return [
        {
          when: `${ask}capability.create.${[resource, group].filter(Boolean).join(".")}`,
          reason: `You may not create ${pluralTitle(writes.kind, resource)} here`,
        },
      ];
    }
  }
}

/**
 * One command for each action of the extensions in use, in a row's menu and in
 * the details' row of actions, and for one that takes several objects another,
 * in the marked rows' bar (ARCHITECTURE 5.3). A list holds no object to ask, so
 * it offers each, and the form says where one does not hold; an object's page
 * offers what `resource.actions` names.
 */
export function registerExtensionActions(
  workbench: Workbench,
  { extensions, discovery, selection, statuses }: ListServices,
): void {
  const registered = new Map<string, { as: string; remove: () => void }>();
  const served = (group: string, kind: string) => {
    for (const { id } of workbench.spaces.list) {
      const loaded = discovery.last(id);
      if (loaded?.state !== "ready") continue;
      const found = loaded.value.find(
        (resource) => resource.gvr.group === group && resource.kind === kind,
      );
      if (found) return found;
    }
    return undefined;
  };
  const verbsOf = (
    extension: string,
    kind: ExtensionKind,
    action: ExtensionAction,
    order: number,
  ): Verb[] => {
    const { name, title, asks, many } = action;
    const icon = action.icon === null ? Zap : ICONS[action.icon];
    const offered = `;${namedAs({ extension, name })};`;
    const id = actionCommandId({ extension, name }, kind);
    const menu = `6_${extension}`;
    const pinned = action.pinned ? "true" : undefined;
    const ask = (
      space: string,
      targets: ResourceRef[],
      inputs?: Record<string, unknown>,
    ) =>
      workbench.operations.act(
        { space, targets, extension, name },
        { title, asks, icon },
        inputs,
      );
    const common = { title: `${title}…`, icon, sends: "write", order } as const;
    const row: Verb = {
      ...common,
      id,
      when: `resource.group == '${kind.group}' && resource.kind == '${kind.kind}' && (!resource.actions || resource.actions =~ /${literal(offered)}/)`,
      requires: requiresOf(action, served, "row"),
      menus: [
        ["resource/context", menu],
        ["resource/details", menu, pinned],
      ],
      run: async (lookup, args) => {
        const subject = subjectOf(selection, lookup, args);
        if (!subject) return;
        const given = v.safeParse(GIVEN, args);
        await ask(
          subject.space,
          [reference(subject)],
          given.success ? given.output.inputs : undefined,
        );
      },
    };
    if (!many) return [row];
    const marks: Verb = {
      ...common,
      id: `${id}.marked`,
      when: `marked.group == '${kind.group}' && marked.kind == '${kind.kind}'`,
      requires: requiresOf(action, served, "marks"),
      menus: [["resource/marked", menu, pinned]],
      run: (lookup) => onMarked(selection, statuses, lookup, ask),
    };
    return [row, marks];
  };
  // Only what changed is taken back, so a menu that is open keeps its items.
  const update = () => {
    const wanted = new Map<string, { as: string; verb: Verb }>();
    for (const { name, file } of extensions.current?.installed ?? []) {
      if (file.state !== "used") continue;
      for (const kind of file.kinds) {
        kind.actions.forEach((action, order) => {
          const { group, kind: called } = kind;
          for (const verb of verbsOf(name, kind, action, order)) {
            const as = [group, called, action, order, verb.requires];
            wanted.set(verb.id, { as: JSON.stringify(as), verb });
          }
        });
      }
    }
    for (const [id, { as, remove }] of registered) {
      if (wanted.get(id)?.as === as) continue;
      remove();
      registered.delete(id);
    }
    for (const [id, { as, verb }] of wanted) {
      if (!registered.has(id)) {
        registered.set(id, { as, remove: registerVerb(workbench, verb) });
      }
    }
  };
  extensions.changes.subscribe(update);
  discovery.changes.subscribe(update);
  update();
}

/** A table row's `…` menu: the commands of its actions, each with what the row fills in. */
export function rowActions(
  workbench: Workbench,
  lookup: Lookup,
  gvr: Gvr,
  offered: readonly RowAction[],
  subject?: Subject,
): ActionGroups {
  return [
    offered.flatMap(({ title, inputs, ...ref }, at) => {
      const action = workbench.action(actionCommandId(ref, gvr), lookup, {
        ...subject,
        inputs,
      });
      return action
        ? [{ ...action, id: `${String(at)} ${action.id}`, label: `${title}…` }]
        : [];
    }),
  ];
}
