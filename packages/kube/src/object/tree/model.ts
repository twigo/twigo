import type {
  ObjectRef,
  OwnedObject,
  OwnerRef,
  Resource,
  RowHealth,
  Tree,
} from "@twigo/protocol";
import { inWords } from "../../kinds";
import { refResource } from "../useObject";

/** Past as many childless objects of one kind that one object alone owns, those alike are a stack. */
const STACKS_PAST = 5;

type ObjectKind = Pick<ObjectRef, "group" | "version" | "kind">;

export type Trouble = Extract<RowHealth, "failing" | "pending">;

export type TreeCard = {
  /** The uid, but for an owner, which is known by its reference alone, and a stack. */
  readonly id: string;
  /** How many objects it owns directly, or a stack holds. */
  readonly children: number;
  readonly folded: boolean;
} & (
  | { readonly role: "root"; readonly target: ObjectRef }
  | {
      readonly role: "owner";
      readonly target: ObjectRef;
      readonly controller: boolean;
    }
  | {
      readonly role: "owned";
      readonly target: ObjectRef;
      readonly owned: OwnedObject;
    }
  | {
      readonly role: "stack";
      readonly target: ObjectKind;
      /** What each object in it has, none for those that are well. */
      readonly health: Trouble | null;
    }
);

export interface TreeShape {
  /** The owners, the open object, then what it owns, in the core's order. */
  readonly cards: readonly TreeCard[];
  /** From an owner to what it owns, by way of the stack that it stands in. */
  readonly edges: readonly (readonly [from: string, to: string])[];
}

export function objectKey({ group, kind, namespace, name }: ObjectRef): string {
  return `${group}/${kind}/${namespace ?? ""}/${name}`;
}

const ownerId = ({ target }: OwnerRef) => `owner:${objectKey(target)}`;

export const trouble = (health: RowHealth | null): Trouble | null =>
  health === "failing" || health === "pending" ? health : null;

/** So many objects of a kind, in its own words: `26 secrets`. */
export function counted(
  resources: readonly Resource[],
  of: ObjectKind,
  count: number,
): string {
  const { group, version, kind } = of;
  const resource = refResource(resources, of) ?? {
    kind,
    gvr: { group, version, resource: `${kind.toLowerCase()}s` },
  };
  return `${count.toLocaleString("en")} ${inWords(resource, count)}`;
}

interface Stack {
  readonly id: string;
  readonly health: Trouble | null;
  readonly size: number;
}

/** The stack that each object stands in, by uid. */
function stacksOf(
  owned: readonly OwnedObject[],
  children: ReadonlyMap<string, readonly string[]>,
): ReadonlyMap<string, Stack> {
  const alike = new Map<string, OwnedObject[]>();
  for (const one of owned) {
    const [owner, other] = one.owners;
    if (owner === undefined || other !== undefined || children.has(one.uid))
      continue;
    const key = `${owner}/${one.target.group}/${one.target.kind}`;
    const those = alike.get(key);
    if (those) those.push(one);
    else alike.set(key, [one]);
  }
  const stacks = new Map<string, Stack>();
  for (const [key, all] of alike) {
    if (all.length <= STACKS_PAST) continue;
    for (const health of [null, "pending", "failing"] as const) {
      const those = all.filter((one) => trouble(one.health) === health);
      // The well stay a stack while others of their kind fail or wait.
      if (those.length <= (health ? STACKS_PAST : 1)) continue;
      const id = `stack:${key}/${health ?? ""}`;
      const stack = { id, health, size: those.length };
      for (const { uid } of those) stacks.set(uid, stack);
    }
  }
  return stacks;
}

/**
 * The cards and edges the canvas draws of a tree: what is below a folded card
 * is left out, unless another owner shows it. `self` is the open object,
 * which is never folded, and `chosen` what the person folded or opened.
 */
export function treeShape(
  tree: Tree,
  self: ObjectRef,
  chosen: ReadonlyMap<string, boolean>,
): TreeShape {
  const children = new Map<string, string[]>();
  for (const { uid, owners } of tree.owned)
    for (const owner of owners) {
      const under = children.get(owner);
      if (under) under.push(uid);
      else children.set(owner, [uid]);
    }
  const count = (id: string) => children.get(id)?.length ?? 0;
  const stacks = stacksOf(tree.owned, children);
  const folded = (id: string) => id !== tree.root && chosen.get(id) === true;
  const closed = ({ id }: Stack) => chosen.get(id) !== false;

  const shown = new Set([tree.root]);
  // A set is walked in the order of its entries, those added on the way too.
  for (const id of shown)
    if (!folded(id))
      for (const child of children.get(id) ?? []) shown.add(child);

  const cards: TreeCard[] = tree.owners.map((owner) => ({
    role: "owner",
    id: ownerId(owner),
    target: owner.target,
    controller: owner.controller,
    children: 0,
    folded: false,
  }));
  cards.push({
    role: "root",
    id: tree.root,
    target: self,
    children: count(tree.root),
    folded: false,
  });
  const edges: (readonly [string, string])[] = tree.owners.map((owner) => [
    ownerId(owner),
    tree.root,
  ]);
  const drawn = new Set<Stack>();
  for (const owned of tree.owned) {
    if (!shown.has(owned.uid)) continue;
    const owners = owned.owners.filter((owner) => shown.has(owner));
    const stack = stacks.get(owned.uid);
    if (stack && !drawn.has(stack)) {
      drawn.add(stack);
      const { group, version, kind } = owned.target;
      cards.push({
        role: "stack",
        id: stack.id,
        target: { group, version, kind },
        health: stack.health,
        children: stack.size,
        folded: closed(stack),
      });
      for (const owner of owners) edges.push([owner, stack.id]);
    }
    if (stack && closed(stack)) continue;
    cards.push({
      role: "owned",
      id: owned.uid,
      target: owned.target,
      owned,
      children: count(owned.uid),
      folded: folded(owned.uid),
    });
    for (const owner of stack ? [stack.id] : owners)
      edges.push([owner, owned.uid]);
  }
  return { cards, edges };
}

/** What it owns as a list reads it: by kind, then by namespace and name. */
export function byKind(owned: readonly OwnedObject[]): OwnedObject[] {
  return [...owned].sort(
    ({ target: a }, { target: b }) =>
      a.kind.localeCompare(b.kind) ||
      a.group.localeCompare(b.group) ||
      (a.namespace ?? "").localeCompare(b.namespace ?? "") ||
      a.name.localeCompare(b.name),
  );
}
