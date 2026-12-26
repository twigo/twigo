import { expect, test } from "vitest";
import {
  HELM_RELEASES,
  type Gvr,
  type Parts,
  type PartState,
  type ViewState,
} from "@twigo/protocol";
import { wire } from "@twigo/protocol/testing";
import { DEPLOYMENTS, PODS } from "./kinds";
import { Connections, lostIn, type Lost } from "./connection";

const CUSTOM = { group: "example.com", version: "v1", resource: "widgets" };
const WHOLE: Parts = { count: 1, omitted: 0, unready: [] };

const refused = wire("connect.refused", "Connection refused (os error 61)");
const unavailable = wire("server.unavailable", "the server is not ready");

const lost = (status: ViewState, gvr = PODS) =>
  lostIn({ status, parts: WHOLE }, gvr);

test.each<[string, ViewState]>([
  ["is up to date", { state: "ready" }],
  ["connects for the first time", { state: "connecting" }],
  ["loads", { state: "syncing", loaded: 500 }],
  ["lists again", { state: "relisting" }],
  ["waits for a stream slot", { state: "queued" }],
  [
    "the person may not read",
    { state: "forbidden", verb: "list", resource: "pods" },
  ],
  [
    "the server answers with an error of its own",
    { state: "error", error: wire("server.invalid", "unknown field") },
  ],
])("a list that %s has not lost its cluster", (_, status) => {
  expect(lost(status)).toBeUndefined();
});

test("a list whose stream broke off has lost its cluster, which is tried again, with why once a try has failed", () => {
  expect(lost({ state: "stale" })).toEqual({ retried: true });
  expect(lost({ state: "stale", cause: refused })).toEqual({
    retried: true,
    error: refused,
  });
  expect(lost({ state: "connecting", cause: refused })).toEqual({
    retried: true,
    error: refused,
  });
});

test("a list that cannot reach its cluster at all, or whose credentials it does not take, has lost it for good", () => {
  expect(lost({ state: "error", error: refused })).toEqual({
    retried: false,
    error: refused,
  });
  expect(lost({ state: "unauthorized" })).toMatchObject({
    retried: false,
    error: { code: "server.unauthorized" },
  });
});

test.each<[string, Gvr, boolean]>([
  ["pods", PODS, true],
  ["deployments", DEPLOYMENTS, true],
  ["roles", { ...DEPLOYMENTS, group: "rbac.authorization.k8s.io" }, true],
  ["Helm releases", HELM_RELEASES, true],
  ["usage of pods", { ...PODS, group: "metrics.k8s.io" }, false],
  ["another API's kind", CUSTOM, false],
])(
  "what the server answers for %s says so of the cluster only where the API server itself serves the kind",
  (_, gvr, servers) => {
    const stale: ViewState = { state: "stale", cause: unavailable };
    expect(lost(stale, gvr)).toEqual(
      servers ? { retried: true, error: unavailable } : undefined,
    );
    expect(lost({ state: "unauthorized" }, gvr)?.retried).toBe(
      servers ? false : undefined,
    );
    expect(lost({ state: "stale", cause: refused }, gvr)).toEqual({
      retried: true,
      error: refused,
    });
  },
);

test("the parts of a list tell what is lost, one that says why before one that does not, and not the list's own state, which calls a part that waits for a slot stale", () => {
  const part = (name: string, state: ViewState): PartState => ({
    part: { kind: "namespace", name },
    state,
    shown: true,
  });
  const of = (...unready: PartState[]) =>
    lostIn(
      { status: { state: "stale" }, parts: { count: 3, omitted: 0, unready } },
      PODS,
    );
  expect(of(part("auth", { state: "queued" }))).toBeUndefined();
  expect(
    of(
      part("auth", { state: "queued" }),
      part("ledger", { state: "stale" }),
      part("payments", { state: "stale", cause: refused }),
    ),
  ).toEqual({ retried: true, error: refused });
});

test("the views of a cluster are one voice: one that says why comes first, and the card hears only of what changes", () => {
  const connections = new Connections();
  let heard = 0;
  connections.changes.subscribe(() => {
    heard += 1;
  });
  connections.say("list", "prod-eu", { retried: true }, false);
  connections.say("list", "prod-eu", { retried: true }, false);
  expect(heard).toBe(1);
  connections.say("home", "prod-eu", { retried: true, error: refused }, false);
  expect(connections.lost("prod-eu")).toEqual({
    retried: true,
    error: refused,
  });
  expect(connections.lost("staging")).toBeUndefined();

  connections.say("home", "prod-eu", undefined, false);
  expect(connections.lost("prod-eu")).toEqual({ retried: true });
  connections.say("list", "prod-eu", undefined, false);
  expect(connections.lost("prod-eu")).toBeUndefined();
  expect(heard).toBe(4);
});

test("a view stops as it loses its cluster, and not as it closes or while it shows another", () => {
  const connections = new Connections();
  const lost: Lost = { retried: true };
  connections.say("list", "prod-eu", undefined, true);
  connections.say("list", "prod-eu", undefined, false);
  connections.say("list", "prod-eu", lost, false);
  connections.say("home", "prod-eu", undefined, true);
  connections.say("home", "staging", lost, false);
  expect(connections.stopped("prod-eu")).toBeUndefined();
  expect(connections.stopped("staging")).toBeUndefined();
  connections.say("home", "staging", lost, true);
  connections.say("home", "staging", lost, false);
  expect(connections.stopped("staging")).toBeDefined();
});
