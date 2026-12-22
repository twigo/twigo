import { act } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Forward, ForwardState } from "@twigo/protocol";
import { context, createFake, wire } from "@twigo/protocol/testing";
import { kubeWorkbench } from "../../test/fake";
import { forward, forwarding, refused, SERVICES } from "../../test/forward";
import { settle } from "../../test/workbench";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
});

const at = (id: number, name: string, state: ForwardState): Forward =>
  forward({
    id,
    local: 8080 + id,
    target: { space: "prod-eu", gvr: SERVICES, namespace: "payments", name },
    state,
  });

const FAILED: ForwardState = {
  state: "failed",
  error: wire("target.gone", "it is gone"),
};

test("a forward that failed waits only while the side bar, whose place says it, is hidden, with why, and opens the page", async () => {
  const fake = createFake();
  fake.contexts(context("prod-eu"));
  const core = forwarding(fake, [
    at(1, "api", { state: "ready" }),
    at(2, "web", { state: "ready" }),
    at(3, "db", { state: "failed", error: refused("prod-eu", "payments") }),
  ]);
  const { waits, sideBar, editors } = await kubeWorkbench(fake);
  const said = () => waits.list.map(({ text }) => text);
  core.told(at(1, "api", FAILED));
  await settle(2);
  expect(said()).toEqual([]);

  act(() => {
    sideBar.show(false);
  });
  expect(said()).toEqual(["Port forward to api:http failed"]);
  expect(waits.list[0]?.tooltip).toBe(
    "api:http → 8081: it is gone · target.gone",
  );
  core.told(at(2, "web", FAILED));
  await settle(2);
  expect(said()).toEqual(["2 port forwards failed"]);

  const open = vi.spyOn(editors, "open").mockReturnValue(undefined);
  waits.list[0]?.action?.run();
  expect(open).toHaveBeenCalledExactlyOnceWith("twigo://prod-eu/forwards");
  act(() => {
    sideBar.show(true);
  });
  expect(said()).toEqual([]);
});
