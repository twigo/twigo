import { Hexagon, type LucideIcon } from "lucide-react";
import type {
  ObjectRef,
  OwnedObject,
  OwnerRef,
  Resource,
  RowHealth,
  Tree,
} from "@twigo/protocol";
import { inWords, kindIcon } from "../../kinds";
import { refResource } from "../useObject";

/** Past as many childless objects of one kind that one object alone owns, those alike are a stack. */
const STACKS_PAST = 5;

type ObjectKind = Pick<ObjectRef, "group" | "version" | "kind">;

export type Trouble = Extract<RowHealth, "failing" | "pending">;

export const TROUBLE_ICON: Readonly<Record<Trouble, string>> = {
  failing: "text-error",
  pending: "text-warn-foreground",
};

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

function objectKey({ group, kind, namespace, name }: ObjectRef): string {
  return `${group}/${kind}/${namespace ?? ""}/${name}`;
}

const ownerId = ({ target }: OwnerRef) => `owner:${objectKey(target)}`;

const trouble = (health: RowHealth | null): Trouble | null =>
  health === "failing" || health === "pending" ? health : null;

/** What makes a card stand out, as its object's row in a list does. */
export function troubleOf(card: TreeCard): Trouble | null {
  if (card.role === "stack") return card.health;
  return card.role === "owned" ? trouble(card.owned.health) : null;
}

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

/** What the canvas and the branches draw a card with. */
export function faceOf(
  card: TreeCard,
  resources: readonly Resource[],
  /** The open object has no namespace, which those it owns then say. */
  showsNamespace: boolean,
): { name: string; icon: LucideIcon; namespace: string | undefined } {
  const resource = refResource(resources, card.target);
  return {
    name:
      card.role === "stack"
        ? counted(resources, card.target, card.children)
        : card.target.name,
    icon: resource ? kindIcon(resource.gvr) : Hexagon,
    namespace:
      showsNamespace && card.role === "owned"
        ? (card.target.namespace ?? undefined)
        : undefined,
  };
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

/** A card as a row of the branches. */
export interface Branch {
  readonly card: TreeCard;
  readonly depth: number;
  /** The id of the card it stands under. */
  readonly parent: string | undefined;
}

/**
 * The tree as rows, each object under one owner: of several, the first that
 * the core has before it, so that a loop of owners has a start.
 */
export function branchesOf(
  tree: Tree,
  self: ObjectRef,
  chosen: ReadonlyMap<string, boolean>,
): readonly Branch[] {
  const before = new Set([tree.root]);
  const owned = tree.owned.map((one) => {
    const owners = one.owners.filter((owner) => before.has(owner)).slice(0, 1);
    before.add(one.uid);
    return { ...one, owners };
  });
  const { cards, edges } = treeShape({ ...tree, owned }, self, chosen);
  // The open object stands under the last of its owners.
  const parents = new Map(edges.map(([owner, id]) => [id, owner]));
  const under = new Map<string | undefined, TreeCard[]>();
  for (const card of cards) {
    const parent = parents.get(card.id);
    const those = under.get(parent);
    if (those) those.push(card);
    else under.set(parent, [card]);
  }
  const rows: Branch[] = [];
  const add = (parent: string | undefined, depth: number) => {
    for (const card of under.get(parent) ?? []) {
      rows.push({ card, depth, parent });
      add(card.id, depth + 1);
    }
  };
  add(undefined, 0);
  return rows;
}
