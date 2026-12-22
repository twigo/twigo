import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  attention,
  createFake,
  podRow,
  POD_COLUMNS,
} from "@twigo/protocol/testing";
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

test("with the field empty quick access shows what needs attention, the recent editors and the lists, and how to search, and typing a name shows its pods", async () => {
  const fake = createFake();
  fake.reply("attention_query", () =>
    attention({
      total: 1,
      causes: [
        {
          uid: "uid-checkout-api",
          workload: {
            group: "apps",
            version: "v1",
            kind: "Deployment",
            namespace: "payments",
            name: "checkout-api",
          },
          finding: {
            tone: "danger",
            title: "checkout-api can't start on revision 4",
            detail: [],
            message: null,
            logs: null,
          },
          failing: 2,
          pods: [],
        },
      ],
    }),
  );
  fake.reply("list_query", ({ query }) => ({
    total: query.text === null ? 12 : 1,
    columns: [...POD_COLUMNS],
    rows: query.text === null ? [] : [podRow("checkout-api-4-1")],
    counts: null,
    status: { state: "ready" },
    parts: { count: 1, unready: [], omitted: 0 },
  }));
  const workbench = await mountKube(fake);
  workbench.spaces.update("prod-eu", (state) => ({
    ...state,
    recent: [
      { uri: "twigo://prod-eu/forwards", title: "Port forwards" },
      { uri: "twigo://prod-eu/list/v1/pods", title: "Pods" },
    ],
  }));
  act(() => {
    workbench.quickAccess.show("");
  });
  await settle();
  const headings = screen
    .getAllByRole("group")
    .map((group) => group.getAttribute("aria-labelledby"))
    .map((id) => document.getElementById(id ?? "")?.textContent);
  expect(headings).toEqual(["Needs attention", "Recent", "Lists"]);
  const icons = within(screen.getByRole("group", { name: "Recent" }))
    .getAllByRole("option")
    .map((option) => option.querySelector("svg")?.getAttribute("class"));
  expect(icons).toEqual([
    expect.stringContaining("lucide-arrow-left-right"),
    expect.stringContaining("lucide-box"),
  ]);
  expect(
    screen.getByText("checkout-api can't start on revision 4"),
  ).toBeTruthy();
  expect(
    screen.getByText("Type to find a pod by name; /regex/ and !name work too."),
  ).toBeTruthy();

  fireEvent.change(screen.getByRole("combobox"), {
    target: { value: "checkout" },
  });
  await settle();
  expect(
    screen.getByRole("option", { name: /^checkout-api-4-1/ }),
  ).toBeTruthy();
  expect(
    screen.queryByText(
      "Type to find a pod by name; /regex/ and !name work too.",
    ),
  ).toBeNull();
  expect(screen.queryByRole("option", { name: /can't start/ })).toBeNull();
});
