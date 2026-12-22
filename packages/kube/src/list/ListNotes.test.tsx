import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Parts, PartState, ViewState } from "@twigo/protocol";
import {
  createFake,
  listBatch,
  RESOURCES,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { inWorkbench } from "@twigo/workbench/testing";
import { answering, listed, serving } from "../../test/cluster";
import { openList } from "../../test/fake";
import { settle } from "../../test/workbench";
import { ListNotes } from "./ListNotes";

withScreenSize(1280);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const PODS = "twigo://prod-eu/list/v1/pods";
const CONFIG_MAPS = "twigo://prod-eu/list/v1/configmaps";

/** What the strip says of the list before its filter. */
const notes = () => {
  const row = screen.getByRole("button", {
    name: /to the side bar$/,
  }).parentElement;
  const first = row?.firstElementChild;
  return first?.nextElementSibling?.hasAttribute("inert") ? first : undefined;
};

const tooltipOf = (text: string) => {
  const note = [...(notes()?.children ?? [])].find(
    ({ textContent }) => textContent === text,
  );
  if (!(note instanceof HTMLElement)) throw new Error(`no note ${text}`);
  act(() => {
    note.focus();
  });
  return screen.getByRole("tooltip").textContent;
};

/** What the strip tells a screen reader. */
const heard = () =>
  within(
    screen.getByRole("button", { name: /to the side bar$/ }).parentElement ??
      document.body,
  ).getByRole("status").textContent;

const withParts = (parts: Parts, status?: ViewState) =>
  answering(serving(createFake()), (query) => ({
    ...listed(query),
    ...(status && { status }),
    parts,
  }));

test("a kind with no health says how many rows its filter leaves, in the kind's words, and one with it has its count there", async () => {
  const fake = serving(createFake());
  const workbench = await openList(fake, CONFIG_MAPS);
  expect(notes()?.textContent).toBe("10 config maps");
  act(() => {
    fake.stream("list_subscribe").push(listBatch({ total: 1 }));
  });
  await settle();
  expect(notes()?.textContent).toBe("1 config map");

  act(() => {
    workbench.editors.open(PODS);
  });
  await settle();
  expect(screen.getByRole("button", { name: /^All/ }).textContent).toBe(
    "All5,000",
  );
  expect(notes()).toBeUndefined();
});

test("one row is counted by the kind discovery serves, whichever version it serves", async () => {
  const fake = answering(serving(createFake()), (query) => ({
    ...listed(query),
    total: 1,
  }));
  fake.reply("resources_watch", (id, stream) => {
    stream.push({
      state: "ready",
      cluster: `https://${id}.example:6443`,
      resources: RESOURCES.map((resource) =>
        resource.gvr.resource === "configmaps"
          ? {
              ...resource,
              kind: "SettingsMap",
              gvr: { ...resource.gvr, version: "v2" },
            }
          : resource,
      ),
    });
    return null;
  });
  await openList(fake, CONFIG_MAPS);
  expect(notes()?.textContent).toBe("1 settings map");
});

test("with no room for words the rows are their number and the notes the dot of the first, named by them all, which trouble becomes last", async () => {
  const says = {
    notes: [
      { text: "Forbidden · 1 of 3 namespaces", tone: "error" as const },
      { text: "Pods not read", tooltip: "Pods were not read: why" },
    ],
    rows: { total: "79", things: "deployments" },
  };
  const { rerender } = render(<ListNotes {...says} fold={1} />, {
    wrapper: inWorkbench(await testWorkbench()),
  });
  expect(screen.getByText("Forbidden · 1 of 3 namespaces")).toBeTruthy();
  expect(screen.getByText("deployments").className).toBe("sr-only");

  rerender(<ListNotes {...says} fold={2} />);
  expect(screen.queryByText("Forbidden · 1 of 3 namespaces")).toBeNull();
  const dot = screen.getByRole("img", {
    name: "Forbidden · 1 of 3 namespaces, Pods not read",
  });
  fireEvent.focus(dot.parentElement ?? dot);
  expect(screen.getByRole("tooltip").textContent).toBe(
    "Forbidden · 1 of 3 namespaces\nPods not read\nPods were not read: why",
  );
});

test("a list that leaves namespaces out says of how many it is, and why on hover", async () => {
  await openList(withParts({ count: 1, omitted: 11, unready: [] }));
  expect(notes()?.querySelector("[data-tone]")).toBeNull();
  expect(tooltipOf("1 of 12 namespaces")).toContain(
    "Pods in the 1 namespace these credentials may list; 11 others are left out",
  );
  expect(heard()).toBe("");
});

const FORBIDDEN: ViewState = {
  state: "forbidden",
  verb: "watch",
  resource: "pods",
};
const part = (name: string, state: ViewState): PartState => ({
  part: { kind: "namespace", name },
  state,
  shown: false,
});
const OWN = `${PODS}?ns=auth,default,payments`;

test("a list that has the rows of one namespace says that the others are refused, and which on hover", async () => {
  await openList(
    withParts({
      count: 3,
      omitted: 0,
      unready: [part("auth", FORBIDDEN), part("payments", FORBIDDEN)],
    }),
    OWN,
  );
  expect(tooltipOf("Forbidden · 2 of 3 namespaces")).toContain(
    "auth, payments: You may not watch pods. · server.forbidden",
  );
  expect(heard()).toBe("Forbidden · 2 of 3 namespaces");
  expect(screen.queryByText("Access denied")).toBeNull();
  expect(screen.getAllByRole("row").length).toBeGreaterThan(1);
});

test("a list whose only namespace that may be read still connects is no denial yet", async () => {
  await openList(
    withParts(
      {
        count: 3,
        omitted: 0,
        unready: [
          part("auth", FORBIDDEN),
          part("default", { state: "connecting" }),
          part("payments", FORBIDDEN),
        ],
      },
      { state: "connecting" },
    ),
    OWN,
  );
  expect(notes()?.textContent).toBe("Forbidden · 2 of 3 namespaces");
  expect(screen.queryByText("Access denied")).toBeNull();
  expect(screen.queryByRole("grid")).not.toBeNull();
});

test("a list that every namespace refuses is replaced by the denial, and its note says which they are", async () => {
  await openList(
    withParts(
      {
        count: 2,
        omitted: 0,
        unready: [part("auth", FORBIDDEN), part("payments", FORBIDDEN)],
      },
      FORBIDDEN,
    ),
    `${PODS}?ns=auth,payments`,
  );
  expect(screen.getByText("Access denied")).toBeTruthy();
  expect(tooltipOf("Forbidden · 2 of 2 namespaces")).toContain(
    "auth, payments: You may not watch pods. · server.forbidden",
  );
});

const connecting = (fake: FakeBackend, status: ViewState) => {
  act(() => {
    fake.stream("list_subscribe").push(listBatch({ status }));
  });
  return settle();
};

test("a list that cannot connect says why over its skeleton, once it knows, and nothing before its filter", async () => {
  const fake = createFake();
  await openList(fake);
  const line = () => screen.getByRole("grid").querySelector("[role=status]");
  await connecting(fake, { state: "connecting" });
  expect(line()).toBeNull();
  expect(notes()).toBeUndefined();

  await connecting(fake, {
    state: "connecting",
    cause: {
      code: "connect.refused",
      kind: "unavailable",
      message: "The cluster refused the connection",
    },
  });
  expect(line()?.textContent).toBe("Connecting · connection refused");
  expect(notes()).toBeUndefined();
});
