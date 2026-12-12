import { expect, test } from "vitest";
import type { ReplicaSetPods } from "@twigo/protocol";
import {
  desiredText,
  podsOf,
  readyText,
  revisionText,
  wantedPods,
} from "./replicas";

const pods = (
  ready: number,
  unready: number,
  missing: number,
  revision: number | null = 4,
  crashing = 0,
): ReplicaSetPods => ({
  revision,
  replicaSet: {
    group: "apps",
    version: "v1",
    kind: "ReplicaSet",
    namespace: "payments",
    name: "checkout-api-r4",
  },
  ready,
  unready,
  missing,
  crashing,
  tone: "warning",
});

test("a ReplicaSet wants the pods it has ready, those it has not and those it has yet to make", () => {
  expect(podsOf(pods(1, 2, 3))).toBe(6);
});

test("a line says how many of the pods wanted are ready, and how many are not made yet only where there are such pods", () => {
  expect(readyText(pods(3, 0, 0))).toBe("3 of 3 ready");
  expect(readyText(pods(0, 2, 0))).toBe("0 of 2 ready");
  expect(readyText(pods(0, 0, 2))).toBe("0 of 2 ready, 2 not made yet");
  expect(readyText(pods(1, 1, 2))).toBe("1 of 4 ready, 2 not made yet");
});

test("a line says how many of its pods that are not ready fail, only where some do", () => {
  expect(readyText(pods(0, 2, 0, 4, 2))).toBe("0 of 2 ready · 2 crashing");
  expect(readyText(pods(1, 3, 2, 4, 1))).toBe(
    "1 of 6 ready, 2 not made yet · 1 crashing",
  );
});

test("a revision is said by its number, and a ReplicaSet without one says nothing", () => {
  expect(revisionText(pods(1, 0, 0, 4))).toBe("revision 4");
  expect(revisionText(pods(1, 0, 0, null))).toBe("");
});

test("a Deployment says how many pods it wants only where its ReplicaSets' pods add up to another number, or it wants none", () => {
  expect(wantedPods([pods(3, 0, 0), pods(0, 2, 0)])).toBe(5);
  expect(
    desiredText({ desired: 5, groups: [pods(3, 0, 0), pods(0, 2, 0)] }),
  ).toBeUndefined();
  expect(desiredText({ desired: 5, groups: [pods(3, 0, 0)] })).toBe(
    "5 desired",
  );
  expect(desiredText({ desired: 0, groups: [] })).toBe("0 desired");
});
