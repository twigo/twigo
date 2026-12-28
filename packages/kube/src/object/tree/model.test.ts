import { expect, test } from "vitest";
import type { ObjectRef, OwnedObject, Tree } from "@twigo/protocol";
import { byKind, treeShape } from "./model";

const ref = (kind: string, name: string): ObjectRef => ({
  group: "example.com",
  version: "v1",
  kind,
  namespace: "a",
  name,
});

const node = (
  name: string,
  owners: string[],
  kind = "Widget",
): OwnedObject => ({
  uid: name,
  target: ref(kind, name),
  owners,
  health: null,
  status: null,
  created: null,
});

const tree = (owned: OwnedObject[], rest: Partial<Tree> = {}): Tree => ({
  root: "w",
  owners: [],
  owned,
  unavailable: [],
  health_unread: [],
  unsaid: false,
  listed: true,
  ...rest,
});

const shaped = (of: Tree, chosen: [string, boolean][] = []) => {
  const { cards, edges } = treeShape(of, ref("Widget", "w"), new Map(chosen));
  return {
    cards: cards.map(({ id }) => id),
    edges: edges.map(([from, to]) => `${from}>${to}`),
    of: (id: string) => cards.find((card) => card.id === id),
  };
};

test("an object with two owners is one card with an edge from each, and owners that loop are placed once", () => {
  const owners = [{ target: ref("Fleet", "f"), controller: true }];
  const shape = shaped(
    tree([node("a", ["w"]), node("b", ["w", "a", "c"]), node("c", ["b"])], {
      owners,
    }),
  );
  const fleet = "owner:example.com/Fleet/a/f";
  expect(shape.cards).toEqual([fleet, "w", "a", "b", "c"]);
  expect(shape.edges).toEqual([
    `${fleet}>w`,
    "w>a",
    "w>b",
    "a>b",
    "c>b",
    "b>c",
  ]);
});

test("a folded card leaves out what is below it, but what another owner shows", () => {
  const owned = [
    node("a", ["w"]),
    node("b", ["w"]),
    node("under", ["a"]),
    node("shared", ["a", "b"]),
    node("deeper", ["under"]),
  ];
  const shape = shaped(tree(owned), [["a", true]]);
  expect(shape.cards).toEqual(["w", "a", "b", "shared"]);
  expect(shape.edges).toEqual(["w>a", "w>b", "a>shared", "b>shared"]);
  expect(shape.of("a")).toMatchObject({ folded: true, children: 2 });
});

const several = (count: number, of: Partial<OwnedObject> = {}, of_ = "Pod") =>
  Array.from({ length: count }, (_, at) => ({
    ...node(`${of_}${of.health ?? ""}${at}`, ["w"], of_),
    ...of,
  }));

test("past five childless objects of one kind that one object alone owns are a stack, in the place of the first, which the person opens", () => {
  const owned = [
    ...several(5, {}, "ConfigMap"),
    node("shared", ["w", "web"], "Secret"),
    ...several(6, {}, "Secret"),
    node("web", ["w"], "Secret"),
    node("last", ["w"]),
  ];
  const before = ["w", "ConfigMap0", "ConfigMap1", "ConfigMap2", "ConfigMap3"];
  const stack = "stack:w/example.com/Secret/";
  const folded = shaped(tree(owned));
  expect(folded.cards).toEqual([
    ...[...before, "ConfigMap4", "shared", stack, "web", "last"],
  ]);
  expect(folded.of(stack)).toEqual({
    role: "stack",
    id: stack,
    target: { group: "example.com", version: "v1", kind: "Secret" },
    health: null,
    children: 6,
    folded: true,
  });
  expect(folded.edges).toContain(`w>${stack}`);

  const opened = shaped(tree(owned), [[stack, false]]);
  expect(opened.cards).toHaveLength(folded.cards.length + 6);
  expect(opened.of(stack)).toMatchObject({ folded: false });
  expect(opened.edges).toContain(`${stack}>Secret0`);
  expect(opened.edges).not.toContain("w>Secret0");

  expect(shaped(tree(owned), [["w", true]]).cards).toEqual(folded.cards);
});

test("an object that fails or waits stands beside the stack of those that are well, and past five of them in a stack of their own", () => {
  const cards = (failing: number, pending: number, well: number) =>
    shaped(
      tree([
        ...several(failing, { health: "failing" }),
        ...several(pending, { health: "pending" }),
        ...several(well, { health: "healthy" }),
      ]),
    ).cards.slice(1);
  const stack = "stack:w/example.com/Pod/";
  expect(cards(1, 1, 3)).toHaveLength(5);
  expect(cards(1, 1, 4)).toEqual(["Podfailing0", "Podpending0", stack]);
  expect(cards(6, 0, 1)).toEqual([`${stack}failing`, "Podhealthy0"]);
  expect(cards(0, 7, 2)).toEqual([`${stack}pending`, stack]);
});

test("rows go by kind, then namespace and name", () => {
  const owned = [
    node("b", ["w"], "Secret"),
    node("c", ["w"], "Pod"),
    node("a", ["w"], "Secret"),
  ];
  expect(byKind(owned).map(({ uid }) => uid)).toEqual(["c", "a", "b"]);
});
