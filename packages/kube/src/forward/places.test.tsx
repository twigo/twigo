import { cleanup } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Forward, ForwardState } from "@twigo/protocol";
import { context, createFake } from "@twigo/protocol/testing";
import { kubeWorkbench } from "../../test/fake";
import { forward, forwarding, refused, SERVICES } from "../../test/forward";
import { renderPlaces } from "../../test/places";
import { settle } from "../../test/workbench";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const at = (id: number, state: ForwardState): Forward =>
  forward({
    id,
    local: 8080 + id,
    target: {
      space: "prod-eu",
      gvr: SERVICES,
      namespace: "payments",
      name: "api",
    },
    state,
  });

async function mounted(forwards: Forward[]) {
  const fake = createFake();
  fake.contexts(context("prod-eu"));
  const core = forwarding(fake, forwards);
  const workbench = await kubeWorkbench(fake);
  const { result } = renderPlaces(workbench, "kube.forwards");
  const place = () => result.current.groups[0]?.places[0];
  return { core, place };
}

test("the Port forwards row opens the page and says how many run, and nothing where none does", async () => {
  const { core, place } = await mounted([at(1, { state: "stopped" })]);
  expect(place()).toMatchObject({
    uri: "twigo://prod-eu/forwards",
    label: "Port forwards",
  });
  expect(place()?.numbers).toBeUndefined();

  core.told(at(1, { state: "ready" }));
  core.told(at(2, { state: "starting" }));
  await settle(2);
  expect(place()?.numbers).toEqual({
    marked: { tone: "ok", count: 2, word: "running" },
  });
});

test("forwards that failed are counted in red in place of the running ones", async () => {
  const { core, place } = await mounted([at(1, { state: "ready" })]);
  core.told(
    at(2, {
      state: "failed",
      error: {
        code: "forward.no-ready-pod",
        kind: "unavailable",
        message: "no pod is ready",
      },
    }),
  );
  core.told(at(3, { state: "failed", error: refused("prod-eu", "payments") }));
  await settle(2);
  const failing = { marked: { tone: "error", count: 1, word: "failing" } };
  expect(place()?.numbers).toEqual(failing);
  core.told(at(1, { state: "stopped" }));
  await settle(2);
  expect(place()?.numbers).toEqual(failing);
});

test("forwards that wait for a pod again are counted in amber, before those that run", async () => {
  const { core, place } = await mounted([
    at(1, { state: "ready" }),
    at(2, { state: "ready" }),
  ]);
  core.told(
    at(2, {
      state: "reconnecting",
      reason: {
        code: "forward.no-ready-pod",
        kind: "unavailable",
        message: "no pod is ready",
      },
    }),
  );
  await settle(2);
  expect(place()?.numbers).toEqual({
    marked: { tone: "warn", count: 1, word: "reconnecting" },
  });
  core.told(at(2, { state: "ready" }));
  await settle(2);
  expect(place()?.numbers).toEqual({
    marked: { tone: "ok", count: 2, word: "running" },
  });
});

test("a forward that the cluster's mode blocks neither runs nor fails", async () => {
  const { core, place } = await mounted([
    at(1, { state: "ready" }),
    at(2, { state: "failed", error: refused("prod-eu", "payments") }),
  ]);
  expect(place()?.numbers).toEqual({
    marked: { tone: "ok", count: 1, word: "running" },
  });
  core.told(at(1, { state: "stopped" }));
  await settle(2);
  expect(place()?.numbers).toBeUndefined();
});
