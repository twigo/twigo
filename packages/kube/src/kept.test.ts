import { expect, test } from "vitest";
import { checkKeptState } from "@twigo/workbench/testing";
import "./register";

test("every key the workbench and kube declare has a stored value in the fixture that reads to its value and writes back to the same JSON, and the fixture holds no other", async () => {
  expect((await checkKeptState()).unclaimed).toEqual([]);
});
