import { expect, test } from "vitest";
import type { ViewState } from "./generated";
import { isRefused, refusal, showsRows } from "./viewState";

test("a refusal says what Rust's ViewState::refusal says, and a state that is none says nothing", () => {
  expect(
    refusal({ state: "forbidden", verb: "list", resource: "pods" }),
  ).toEqual({
    code: "server.forbidden",
    kind: "forbidden",
    message: "You may not list pods.",
  });
  expect(refusal({ state: "unauthorized" })).toEqual({
    code: "server.unauthorized",
    kind: "unauthorized",
    message: "The cluster does not accept the credentials.",
  });
  const error = {
    code: "server.invalid",
    kind: "invalidInput",
    message: "no",
  } as const;
  expect(refusal({ state: "error", error })).toBe(error);
  expect(refusal({ state: "connecting" })).toBeUndefined();
  expect(refusal({ state: "ready" })).toBeUndefined();
});

test("rows show in three states and a refusal stays down in three others", () => {
  const states: ViewState[] = [
    { state: "queued" },
    { state: "connecting" },
    { state: "syncing", loaded: 0 },
    { state: "ready" },
    { state: "relisting" },
    { state: "stale" },
    { state: "forbidden", verb: "list", resource: "pods" },
    { state: "unauthorized" },
    {
      state: "error",
      error: { code: "server.invalid", kind: "invalidInput", message: "no" },
    },
  ];
  expect(states.filter(showsRows).map(({ state }) => state)).toEqual([
    "ready",
    "relisting",
    "stale",
  ]);
  expect(states.filter(isRefused).map(({ state }) => state)).toEqual([
    "forbidden",
    "unauthorized",
    "error",
  ]);
});
