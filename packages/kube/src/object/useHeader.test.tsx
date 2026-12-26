import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import type { Gvr, Header } from "@twigo/protocol";
import OBJECTS from "../../../protocol/src/testing/fixtures/objects.json";
import { useHeader } from "./useHeader";

afterEach(() => {
  cleanup();
});

const RECORDED = OBJECTS as unknown as Readonly<
  Record<string, { overview: { header: Header } }>
>;

const gvr = (group: string, resource: string): Gvr => ({
  group,
  version: "v1",
  resource,
});

const KINDS: Readonly<Record<string, Gvr>> = {
  configmap: gvr("", "configmaps"),
  cronjob: gvr("batch", "cronjobs"),
  daemonset: gvr("apps", "daemonsets"),
  deployment: gvr("apps", "deployments"),
  ingress: gvr("networking.k8s.io", "ingresses"),
  job: gvr("batch", "jobs"),
  node: gvr("", "nodes"),
  pod: gvr("", "pods"),
  pvc: gvr("", "persistentvolumeclaims"),
  replicaset: gvr("apps", "replicasets"),
  secret: gvr("", "secrets"),
  service: gvr("", "services"),
  statefulset: gvr("apps", "statefulsets"),
};

const lineOf = (of: Gvr, header: Header | undefined) =>
  renderHook(() =>
    useHeader({ gvr: of, header, usage: undefined, row: () => undefined }),
  ).result.current.line;

test.each(Object.entries(KINDS))(
  "the first %s shown has its third line, or none, before its object as after, whatever its row prints",
  (name, of) => {
    const header = RECORDED[name]?.overview.header;
    if (!header) throw new Error(`no recorded ${name}`);
    expect(lineOf(of, undefined)).toBe(lineOf(of, { ...header, sentence: [] }));
  },
);

test("a kind with vitals has the third line", () => {
  const lined = Object.keys(KINDS).filter(
    (name) => (RECORDED[name]?.overview.header.vitals.length ?? 0) > 0,
  );
  expect(lined).toEqual([
    "daemonset",
    "deployment",
    "node",
    "pod",
    "statefulset",
  ]);
  for (const name of lined) {
    const of = KINDS[name];
    expect(of && lineOf(of, undefined), name).toBe(true);
  }
});
