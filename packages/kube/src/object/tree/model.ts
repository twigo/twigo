import type { ObjectRef, OwnedObject, OwnerRef, Tree } from "@twigo/protocol";

/** A card with more direct children than this starts folded. */
const FOLDS_PAST = 100;

export type TreeCard = {
  /** The uid, but for an owner, which is known by its reference alone. */
  readonly id: string;
  readonly target: ObjectRef;
  /** How many objects it owns directly. */
  readonly children: number;
  readonly folded: boolean;
} & (
  | { readonly role: "root" }
  | { readonly role: "owner"; readonly controller: boolean }
  | { readonly role: "owned"; readonly owned: OwnedObject }
);

export interface TreeShape {
  /** The owners, the open object, then what it owns, in the core's order. */
  readonly cards: readonly TreeCard[];
  /** From an owner to what it owns. */
  readonly edges: readonly (readonly [from: string, to: string])[];
}

/** The most of a kind's name a card's column shows of it. */
const WORD = 9;

/** A kind in one word: its own name, else what kubectl calls it, else its capitals. */
export function kindWord(kind: string, short: string | undefined): string {
  const word = kind.toLowerCase();
  if (word.length <= WORD) return word;
  const capitals = kind.replace(/[^A-Z]/g, "").toLowerCase();
  return short ?? (capitals.length > 1 ? capitals : word);
}

export function objectKey({ group, kind, namespace, name }: ObjectRef): string {
  return `${group}/${kind}/${namespace ?? ""}/${name}`;
}

const ownerId = ({ target }: OwnerRef) => `owner:${objectKey(target)}`;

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
  const folded = (id: string) =>
    id !== tree.root && (chosen.get(id) ?? count(id) > FOLDS_PAST);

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
  for (const owned of tree.owned) {
    if (!shown.has(owned.uid)) continue;
    cards.push({
      role: "owned",
      id: owned.uid,
      target: owned.target,
      owned,
      children: count(owned.uid),
      folded: folded(owned.uid),
    });
    for (const owner of owned.owners)
      if (shown.has(owner)) edges.push([owner, owned.uid]);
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
