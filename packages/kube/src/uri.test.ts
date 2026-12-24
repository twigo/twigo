import { expect, test } from "vitest";
import { HELM_RELEASES, type Opening } from "@twigo/protocol";
import {
  formatAddress,
  PAGES,
  parseAddress,
  SHARE,
  type Address,
  type Rest,
  type Shared,
} from "@twigo/workbench";
import CASES from "../../protocol/src/address-cases.json";
import {
  debugUri,
  diffUri,
  draftUri,
  execUri,
  helmUri,
  parseDiffUri,
  parseDraftUri,
  parseHelmUri,
  listUri,
  objectUri,
  forwardUri,
  KINDS,
  parseDebugUri,
  parseExecUri,
  parseListUri,
  parseObjectUri,
  parseForwardUri,
  parseTerminalUri,
  parseManifestUri,
  parseHomeUri,
  readAddress,
  terminalUri,
  manifestUri,
  homeUri,
  openedUri,
} from "./uri";

const PODS = { group: "", version: "v1", resource: "pods" };
const DEPLOYMENTS = { group: "apps", version: "v1", resource: "deployments" };

test.each([
  [{ space: "prod-eu", gvr: PODS }, "twigo://prod-eu/list/v1/pods"],
  [
    { space: "dev+qa", gvr: DEPLOYMENTS },
    "twigo://dev%2Bqa/list/apps/v1/deployments",
  ],
  [
    {
      space: "prod-eu",
      gvr: PODS,
      namespaces: ["auth", "payments"],
      text: "api",
      labels: "app=web",
    },
    "twigo://prod-eu/list/v1/pods?ns=auth%2Cpayments&q=api&l=app%3Dweb",
  ],
])("%o round-trips through %s", (input, uri) => {
  expect(listUri(input)).toBe(uri);
  expect(parseListUri(uri)).toEqual(input);
});

test("a core-group resource keeps an empty group", () => {
  expect(parseListUri("twigo://prod-eu/list/v1/pods")?.gvr).toEqual(PODS);
});

test.each([
  "twigo://prod-eu/object/v1/pods",
  "twigo://prod-eu/list/pods",
  "twigo://prod-eu/list/a/b/c/d",
])("%s is no list", (uri) => {
  expect(parseListUri(uri)).toBeUndefined();
});

const STAGES = {
  group: "kwok.x-k8s.io",
  version: "v1alpha1",
  resource: "stages",
};

test.each([
  [
    { space: "prod-eu", gvr: PODS, namespace: "payments", name: "api-0" },
    "twigo://prod-eu/object//v1/pods/payments/api-0",
  ],
  [
    { space: "prod-eu", gvr: STAGES, name: "pod-ready" },
    "twigo://prod-eu/object/kwok.x-k8s.io/v1alpha1/stages/pod-ready",
  ],
  [
    { space: "prod-eu", gvr: { ...PODS, resource: "nodes" }, name: "node-1" },
    "twigo://prod-eu/object//v1/nodes/node-1",
  ],
])("the object %o round-trips through %s", (input, uri) => {
  expect(objectUri(input)).toBe(uri);
  expect(parseObjectUri(uri)).toEqual(input);
});

test("a core object in a namespace and a grouped cluster-scoped one differ", () => {
  expect(
    parseObjectUri("twigo://s/object//v1/pods/payments/api-0")?.namespace,
  ).toBe("payments");
  expect(
    parseObjectUri("twigo://s/object/kwok.x-k8s.io/v1alpha1/stages/pod-ready")
      ?.namespace,
  ).toBeUndefined();
});

test.each([
  [{ space: "dev", n: 1 }, "twigo://dev/manifest/1"],
  [{ space: "dev+qa", n: 12 }, "twigo://dev%2Bqa/manifest/12"],
])("%o round-trips through %s", (input, uri) => {
  expect(manifestUri(input)).toBe(uri);
  expect(parseManifestUri(uri)).toEqual(input);
});

test.each([
  "twigo:///manifest/1",
  "untitled://dev/manifest-1",
  "twigo://dev/manifest/0",
  "twigo://dev/manifest/1/2",
  "twigo://dev/manifest/manifest-1",
  "twigo://dev/object/manifest-1",
])("%s is no new manifest", (uri) => {
  expect(parseManifestUri(uri)).toBeUndefined();
});

test("a space's home round-trips through its address, which names the space and nothing else", () => {
  expect(homeUri({ space: "dev+qa" })).toBe("twigo://dev%2Bqa/home");
  expect(parseHomeUri("twigo://dev%2Bqa/home")).toEqual({ space: "dev+qa" });
  for (const refused of [
    "twigo:///home",
    "twigo://dev/home/payments",
    "twigo://dev/object/home",
  ]) {
    expect(parseHomeUri(refused)).toBeUndefined();
  }
});

test.each([
  [
    { space: "prod-eu", namespace: "auth", pod: "api-0", container: "api" },
    "twigo://prod-eu/exec/auth/api-0/api",
  ],
  [
    {
      space: "dev+qa",
      namespace: "auth",
      pod: "api-0",
      container: "istio proxy",
      n: 2,
    },
    "twigo://dev%2Bqa/exec/auth/api-0/istio%20proxy?n=2",
  ],
  [
    {
      space: "prod-eu",
      namespace: "auth",
      pod: "api-0",
      container: "api",
      n: 13,
      attach: true,
    },
    "twigo://prod-eu/exec/auth/api-0/api?n=13&attach=1",
  ],
])("%o round-trips through %s", (input, uri) => {
  expect(execUri(input)).toBe(uri);
  expect(parseExecUri(uri)).toEqual(input);
});

test.each([
  "twigo://prod-eu/exec/auth/api-0",
  "twigo://prod-eu/exec/auth/api-0/api/extra",
  "twigo://prod-eu/exec//api-0/api",
  "twigo://prod-eu/logs/auth/api-0/api",
])("%s is no shell", (uri) => {
  expect(parseExecUri(uri)).toBeUndefined();
});

test("a shell's number is 2 or more, and anything else is the first", () => {
  const base = "twigo://prod-eu/exec/auth/api-0/api";
  expect(parseExecUri(`${base}?n=1`)?.n).toBeUndefined();
  expect(parseExecUri(`${base}?n=0`)?.n).toBeUndefined();
  expect(parseExecUri(`${base}?n=x`)?.n).toBeUndefined();
  expect(parseExecUri(`${base}?n=7`)?.n).toBe(7);
  expect(parseExecUri(`${base}?attach=0`)?.attach).toBeUndefined();
});

test.each([
  [
    { space: "dev+qa", namespace: "auth", pod: "api-0" },
    "twigo://dev%2Bqa/debug/auth/api-0",
  ],
  [
    { space: "prod-eu", namespace: "auth", pod: "api-0", n: 2 },
    "twigo://prod-eu/debug/auth/api-0?n=2",
  ],
])("%o round-trips through %s", (input, uri) => {
  expect(debugUri(input)).toBe(uri);
  expect(parseDebugUri(uri)).toEqual(input);
});

test.each([
  "twigo://prod-eu/debug/auth",
  "twigo://prod-eu/debug/auth/api-0/api",
  "twigo://prod-eu/debug//api-0",
  "twigo://prod-eu/exec/auth/api-0",
])("%s is no debug container", (uri) => {
  expect(parseDebugUri(uri)).toBeUndefined();
});

test.each([
  [{ space: "dev", n: 1 }, "twigo://dev/terminal/1"],
  [{ space: "dev+qa", n: 12 }, "twigo://dev%2Bqa/terminal/12"],
])("%o round-trips through %s", (input, uri) => {
  expect(terminalUri(input)).toBe(uri);
  expect(parseTerminalUri(uri)).toEqual(input);
});

test.each([
  "twigo:///terminal/1",
  "terminal://dev/1",
  "twigo://dev/terminal/0",
  "twigo://dev/terminal/01",
  "twigo://dev/terminal/1/2",
  "twigo://dev/terminal/one",
  "twigo://dev/exec/1",
])("%s is no terminal", (uri) => {
  expect(parseTerminalUri(uri)).toBeUndefined();
});

test.each([
  [{ space: "prod-eu", id: 7 }, "twigo://prod-eu/forward/7"],
  [{ space: "dev+qa", id: 12 }, "twigo://dev%2Bqa/forward/12"],
])("%o round-trips through %s", (input, uri) => {
  expect(forwardUri(input)).toBe(uri);
  expect(parseForwardUri(uri)).toEqual(input);
});

test.each([
  "twigo://prod-eu/forward/",
  "twigo://prod-eu/forward/web",
  "twigo://prod-eu/forward/07",
  "twigo://prod-eu/forward/7/8",
  "pf://prod-eu/7",
  "twigo://prod-eu/object/7",
])("%s is not a port-forward's address", (uri) => {
  expect(parseForwardUri(uri)).toBeUndefined();
});

const DRAFT = "0123456789abcdef0123456789abcdef";

test("a draft's address holds its space percent-encoded", () => {
  const input = { space: "dev+qa", id: DRAFT };
  expect(draftUri(input)).toBe(`twigo://dev%2Bqa/draft/${DRAFT}`);
  expect(parseDraftUri(draftUri(input))).toEqual(input);
});

test.each([
  `twigo:///draft/${DRAFT}`,
  "twigo://prod-eu/draft/",
  `twigo://prod-eu/manifest/${DRAFT}`,
])("%s is no draft's address", (uri) => {
  expect(parseDraftUri(uri)).toBeUndefined();
});

test("a Helm list and a release are their own URIs, which read back as written", () => {
  const list = { space: "prod-eu", gvr: HELM_RELEASES, namespaces: ["a", "b"] };
  expect(listUri(list)).toBe("twigo://prod-eu/helm-list?ns=a%2Cb");
  expect(parseListUri(listUri(list))).toEqual(list);
  expect(listUri({ space: "dev+qa", gvr: HELM_RELEASES })).toBe(
    "twigo://dev%2Bqa/helm-list",
  );
  const release = { space: "prod-eu", namespace: "payments", name: "api" };
  expect(helmUri(release)).toBe("twigo://prod-eu/helm/payments/api");
  expect(helmUri({ ...release, revision: 4 })).toBe(
    "twigo://prod-eu/helm/payments/api?revision=4",
  );
  expect(parseHelmUri(helmUri({ ...release, revision: 4 }))).toEqual({
    ...release,
    revision: 4,
  });
  expect(parseHelmUri("twigo://prod-eu/helm/payments/api?revision=0")).toEqual(
    release,
  );
  expect(parseHelmUri("twigo://prod-eu/helm/payments")).toBeUndefined();
  const diff = {
    kind: "release" as const,
    release,
    from: 3,
    to: 4,
    part: "defaults" as const,
  };
  expect(parseDiffUri(diffUri(diff))).toEqual(diff);
  expect(
    parseDiffUri("twigo://prod-eu/diff/release?namespace=a&name=b&from=1&to=2"),
  ).toBe(undefined);
});

test("the kinds are the table's rows, none named as the workbench's own, and only what the cluster holds can be shared", () => {
  expect(KINDS.map(({ name }) => name).sort()).toEqual([
    "debug",
    "diff",
    "draft",
    "exec",
    "forward",
    "forwards",
    "helm",
    "helm-list",
    "home",
    "list",
    "logs",
    "manifest",
    "object",
    "terminal",
  ]);
  for (const { name } of KINDS) {
    expect([SHARE, ...PAGES]).not.toContain(name);
  }
  expect(
    KINDS.filter(({ shareable }) => shareable)
      .map(({ name }) => name)
      .sort(),
  ).toEqual(["helm", "helm-list", "list", "logs", "object"]);
});

test("a shared link is read through its kind's row, and only where the kind can be shared", () => {
  const cluster = "cluster=https%3A%2F%2Fapi.example.com";
  expect(
    readAddress(`twigo:///share/object//v1/pods/payments/api-0?${cluster}`),
  ).toMatchObject({
    address: { kind: "object", shared: { cluster: "https://api.example.com" } },
    fields: {
      gvr: PODS,
      namespace: "payments",
      name: "api-0",
    },
  });
  for (const local of [
    "home",
    "terminal/1",
    "forward/7",
    "forwards",
    "exec/auth/api-0/api",
    "debug/auth/api-0",
    "manifest/1",
    `draft/${DRAFT}`,
    "diff/apply?editor=twigo%3A%2F%2Fdev%2Fmanifest%2F1",
  ]) {
    expect(
      readAddress(
        `twigo:///share/${local}${local.includes("?") ? "&" : "?"}${cluster}`,
      ),
    ).toBeUndefined();
  }
  expect(readAddress("twigo://dev/terminal/1")).toMatchObject({
    fields: { n: 1 },
  });
  expect(parseObjectUri(`twigo:///share/object//v1/pods/a/b?${cluster}`)).toBe(
    undefined,
  );
});

interface Case {
  readonly name: string;
  readonly address: string;
  readonly space: string | null;
  readonly kind: string;
  readonly fields: object | null;
  readonly shared?: Shared;
}

const { cases, refused } = CASES as {
  readonly cases: readonly Case[];
  readonly refused: readonly {
    readonly name: string;
    readonly address: string;
  }[];
};

const [tabled, pages] = [
  cases.filter(({ fields }) => fields !== null),
  cases.filter(({ fields }) => fields === null),
];

test.each(tabled)("the shared cases: $name reads to its fields", (each) => {
  const read = readAddress(each.address);
  expect(read?.address.space ?? null).toBe(each.space);
  expect(read?.address.kind).toBe(each.kind);
  expect(read?.address.shared).toEqual(each.shared);
  expect(read?.fields).toEqual(each.fields);
});

function addressOf(each: Case, rest: Rest): Address {
  if (each.space !== null) return { space: each.space, kind: each.kind, rest };
  if (!each.shared) throw new Error(`${each.name} has no space and no cluster`);
  return { kind: each.kind, rest, shared: each.shared };
}

test.each(tabled)("the shared cases: $name writes from its fields", (each) => {
  const row = KINDS.find(({ name }) => name === each.kind);
  if (!row) throw new Error(`no row for ${each.kind}`);
  const rest = row.format(each.fields as never);
  expect(formatAddress(addressOf(each, rest))).toBe(each.address);
});

const OPENED = ["object", "list", "logs", "helm", "helm-list", "draft"];

const opened = tabled.filter(
  ({ kind, shared, space }) =>
    space !== null && shared === undefined && OPENED.includes(kind),
);

test.each(opened)(
  "the shared cases: $name is written as what an agent opens",
  (each) => {
    const opening = { kind: each.kind, ...each.fields } as Opening;
    expect(openedUri(each.space ?? "", opening)).toBe(each.address);
  },
);

test("every kind an agent opens has a case", () => {
  expect([...new Set(opened.map(({ kind }) => kind))].sort()).toEqual(
    [...OPENED].sort(),
  );
});

test.each(pages)("the shared cases: $name is the workbench's own", (each) => {
  const address = parseAddress(each.address);
  expect(address?.space).toBeUndefined();
  expect(address?.kind).toBe(each.kind);
  expect(KINDS.map(({ name }) => name)).not.toContain(each.kind);
  expect(address && formatAddress(address)).toBe(each.address);
});

test.each(refused)("the shared cases: $name does not read", ({ address }) => {
  expect(readAddress(address)).toBeUndefined();
});

test("every kind of the table has a case, and every case that is no page has a row", () => {
  expect([...new Set(tabled.map(({ kind }) => kind))].sort()).toEqual(
    KINDS.map(({ name }) => name).sort(),
  );
  expect(pages.map(({ kind }) => kind).sort()).toEqual([...PAGES].sort());
});
