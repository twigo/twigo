import { expect, test } from "vitest";
import { checkKeptState } from "@twigo/workbench/testing";
import core from "../../../crates/twigo-core/tests/kept/state.json";
import webview from "../../workbench/test/kept/state.json";
import "./register";
import { readAddress } from "./uri";

test("every key the workbench and kube declare has a stored value in the fixture that reads to its value and writes back to the same JSON, and the fixture holds no other", async () => {
  expect((await checkKeptState()).unclaimed).toEqual([]);
});

const ADDRESS = /^(?:edits\/)?([a-z][a-z0-9+.-]*:\/\/.*)$/s;

function addressesIn(value: unknown): string[] {
  if (typeof value === "string") {
    const address = ADDRESS.exec(value)?.[1];
    return address === undefined ? [] : [address];
  }
  if (typeof value !== "object" || value === null) return [];
  return Object.entries(value).flatMap(([key, inner]) => [
    ...addressesIn(key),
    ...addressesIn(inner),
  ]);
}

test.each([
  ["packages/workbench/test/kept/state.json", webview],
  ["crates/twigo-core/tests/kept/state.json", core],
])(
  "every address %s holds, in a value or in the name of a key, is one the workbench and the table of kinds read",
  (_, fixture) => {
    const addresses = addressesIn(fixture);
    expect(addresses).not.toEqual([]);
    expect(addresses.filter((address) => !readAddress(address))).toEqual([]);
  },
);
