import { expect, test } from "vitest";
import { PAGES, parseAddress } from "@twigo/workbench";
import { checkKeptState, checkKeptValues } from "@twigo/workbench/testing";
import core from "../../../crates/twigo-core/tests/kept/state.json";
import webview from "../../workbench/test/kept/state.json";
import "./register";
import { readAddress } from "./uri";

test("every key the workbench and kube declare has a stored value in the fixture that reads to its value and writes back to the same JSON, and the fixture holds no other", async () => {
  expect((await checkKeptState()).unclaimed).toEqual([]);
});

const RUSTS = ["forwards", "forwards/last"];

function webviews(values: Record<string, unknown>): Record<string, unknown> {
  return Object.fromEntries(
    Object.entries(values).filter(([key]) => !RUSTS.includes(key)),
  );
}

test("every key of the webview that Rust's fixture holds reads through its declared key at its declared version", async () => {
  const app = webviews(core.app);
  const spaces = core.spaces.map((space) => webviews(space.state));
  expect(Object.keys(app)).toContain("parts/sizes");
  expect(spaces.flatMap(Object.keys)).toEqual(
    expect.arrayContaining(["namespaces", "recent"]),
  );
  const unclaimed = [
    ...(await checkKeptValues({ app, spaces: {} })).unclaimed,
    ...(
      await Promise.all(
        spaces.map((values) => checkKeptValues({ app: {}, spaces: values })),
      )
    ).flatMap((checked) => checked.unclaimed),
  ];
  expect(unclaimed).toEqual([]);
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

/** An app page's address, which the workbench reads and no kind of the table names. */
function isPage(address: string): boolean {
  const read = parseAddress(address);
  return (
    read !== undefined &&
    read.space === undefined &&
    PAGES.some((page) => page === read.kind)
  );
}

test.each([
  ["packages/workbench/test/kept/state.json", webview],
  ["crates/twigo-core/tests/kept/state.json", core],
])(
  "every address %s holds, in a value or in the name of a key, is an app page's or one the workbench and the table of kinds read",
  (_, fixture) => {
    const addresses = addressesIn(fixture);
    expect(addresses).not.toEqual([]);
    expect(
      addresses.filter((address) => !isPage(address) && !readAddress(address)),
    ).toEqual([]);
  },
);
