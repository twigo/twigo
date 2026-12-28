import { expect, test } from "vitest";
import type { ObjectRef, OwnedObject, Tree } from "@twigo/protocol";
import { byKind, kindWord, treeShape } from "./model";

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

test("the open object is never folded, however many it owns", () => {
  const owned = Array.from({ length: 101 }, (_, at) => node(`p${at}`, ["w"]));
  const shape = shaped(tree(owned));
  expect(shape.cards).toHaveLength(102);
  expect(shape.of("w")).toMatchObject({ folded: false, children: 101 });
});

test("rows go by kind, then namespace and name", () => {
  const owned = [
    node("b", ["w"], "Secret"),
    node("c", ["w"], "Pod"),
    node("a", ["w"], "Secret"),
  ];
  expect(byKind(owned).map(({ uid }) => uid)).toEqual(["c", "a", "b"]);
});

test("a kind's word is its name, else what kubectl calls it, else its capitals", () => {
  expect(kindWord("Service", "svc")).toBe("service");
  expect(kindWord("ConfigMap", "cm")).toBe("configmap");
  expect(kindWord("Deployment", "deploy")).toBe("deploy");
  expect(kindWord("EndpointSlice", undefined)).toBe("es");
  expect(kindWord("Certificaterequest", undefined)).toBe("certificaterequest");
});
