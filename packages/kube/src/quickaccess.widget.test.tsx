import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createFake } from "@twigo/protocol/testing";
import { mountKube } from "../test/fake";
import { settle } from "../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";

withScreenSize();

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const key = (code: string, init: KeyboardEventInit = {}) => {
  fireEvent.keyDown(screen.getByRole("combobox"), {
    key: code === "Space" ? " " : code,
    code,
    ...init,
  });
};

test("a person who may not list namespaces types names and adds each with Space, the typed one under the cursor though All namespaces matches the text too, and Enter applies them with the current ones", async () => {
  const fake = createFake();
  fake.refuse("namespaces_list", "server.forbidden");
  const workbench = await mountKube(fake);
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    namespaces: ["default"],
  }));
  act(() => {
    workbench.quickAccess.show("ns ");
  });
  await settle();
  for (const name of ["space", "payments"]) {
    fireEvent.change(screen.getByRole("combobox"), {
      target: { value: `ns ${name}` },
    });
    await settle();
    key("Space");
  }
  await settle();
  key("Enter");
  await settle();
  expect(workbench.spaces.state("prod-eu").namespaces).toEqual([
    "default",
    "payments",
    "space",
  ]);
  expect(workbench.quickAccess.session).toBeUndefined();
});

test("Enter on the typed name alone takes it as the only namespace", async () => {
  const fake = createFake();
  fake.refuse("namespaces_list", "server.forbidden");
  const workbench = await mountKube(fake);
  act(() => {
    workbench.quickAccess.show("ns ");
  });
  await settle();
  fireEvent.change(screen.getByRole("combobox"), {
    target: { value: "ns team-b" },
  });
  await settle();
  key("Enter");
  await settle();
  expect(workbench.spaces.state("prod-eu").namespaces).toEqual(["team-b"]);
});

test.each([
  [[], "c", "checkout"],
  [["payments"], "s", "search"],
  [["payments"], "n", "notify"],
  [["payments", "search"], "c", "checkout"],
  [["payments", "search"], "ch", "checkout"],
])(
  "with %j current, ns %s then Enter takes %s, a better match than the current namespaces",
  async (current, typed, name) => {
    const fake = createFake();
    fake.reply("namespaces_list", [
      "payments",
      "checkout",
      "search",
      "ledger",
      "notify",
      "auth",
    ]);
    const workbench = await mountKube(fake);
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: current,
    }));
    act(() => {
      workbench.quickAccess.show("ns ");
    });
    await settle();
    fireEvent.change(screen.getByRole("combobox"), {
      target: { value: `ns ${typed}` },
    });
    await settle();
    key("Enter");
    await settle();
    expect(workbench.spaces.state("prod-eu").namespaces).toEqual([name]);
  },
);
