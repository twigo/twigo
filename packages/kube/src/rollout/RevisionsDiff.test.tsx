import { act, cleanup, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { History, Revision } from "@twigo/protocol";
import { createFake } from "@twigo/protocol/testing";
import { mountKube } from "../../test/fake";
import { settle } from "../../test/workbench";
import { diffUri } from "../uri";

vi.mock("../edit/DiffView", () => ({
  default: ({
    original,
    modified,
    originalLabel,
    modifiedLabel,
  }: {
    original: string;
    modified: string;
    originalLabel: string;
    modifiedLabel: string;
  }) => (
    <pre
      data-testid="diff"
      data-original-label={originalLabel}
      data-modified-label={modifiedLabel}
    >
      {original}
      {"\n---\n"}
      {modified}
    </pre>
  ),
}));

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const EDITOR = "twigo://prod-eu/object/apps/v1/statefulsets/payments/ledger";
const [OLD, NEW] = ["ledger-5d4c7b8f96", "ledger-6b9f7d5c84"];
const TAB = diffUri({ kind: "revisions", editor: EDITOR, from: OLD, to: NEW });

function revision(name: string, number: number): Revision {
  return {
    name,
    uid: name,
    number,
    earlier: [],
    created: "2026-12-07T10:00:00Z",
    images: [],
    restart: false,
    cause: null,
    current: false,
    pods: null,
  };
}

const HISTORY: History = {
  revisions: [revision(NEW, 5), revision(OLD, 2)],
  problem: null,
};

async function opened(fake: ReturnType<typeof createFake>) {
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(TAB);
  });
  await settle();
  return workbench;
}

test("the tab compares the two templates once, older on the left, and names the revisions by their numbers", async () => {
  const fake = createFake();
  fake.reply("revisions_compare", {
    from: { spec: { image: "ledger:1.0" } },
    to: { spec: { image: "ledger:1.1" } },
  });
  fake.reply("revisions_get", HISTORY);
  await opened(fake);

  const target = {
    gvr: { group: "apps", version: "v1", resource: "statefulsets" },
    namespaced: true,
    namespace: "payments",
    name: "ledger",
  };
  expect(fake.requests("revisions_compare")).toEqual([
    { space: "prod-eu", target, from: OLD, to: NEW },
  ]);
  expect(screen.getByText("ledger: revision 2 and revision 5")).toBeDefined();
  const diff = screen.getByTestId("diff");
  const [left, right] = diff.textContent.split("\n---\n");
  expect(left).toContain("image: ledger:1.0");
  expect(right).toContain("image: ledger:1.1");
  expect(diff.dataset.originalLabel).toBe("ledger revision 2");
  expect(diff.dataset.modifiedLabel).toBe("ledger revision 5");
});

test("a revision the workload no longer lists is named by its object", async () => {
  const fake = createFake();
  fake.reply("revisions_compare", { from: {}, to: {} });
  fake.reply("revisions_get", {
    revisions: [revision(NEW, 5)],
    problem: null,
  });
  await opened(fake);
  expect(screen.getByText(`ledger: ${OLD} and revision 5`)).toBeDefined();
});

test("the diff shows as soon as the comparison answers, and without the history the revisions are named by their objects", async () => {
  const fake = createFake();
  fake.reply("revisions_compare", {
    from: { spec: { image: "ledger:1.0" } },
    to: { spec: { image: "ledger:1.1" } },
  });
  fake.refuse("revisions_get", "connect.lost", "the connection dropped");
  const workbench = await mountKube(fake);
  const report = vi
    .spyOn(workbench, "report")
    .mockImplementation(() => undefined);
  act(() => {
    workbench.editors.open(TAB);
  });
  await settle();

  expect(screen.getByText(`ledger: ${OLD} and ${NEW}`)).toBeDefined();
  const diff = screen.getByTestId("diff");
  expect(diff.textContent).toContain("image: ledger:1.1");
  expect(diff.dataset.originalLabel).toBe(`ledger ${OLD}`);
  expect(screen.queryByText("Nothing to compare")).toBeNull();
  expect(report).toHaveBeenCalledWith(
    expect.objectContaining({ code: "connect.lost" }),
  );
});

test("a refused comparison says why in place of the diff", async () => {
  const fake = createFake();
  fake.refuse(
    "revisions_compare",
    "action.revision-gone",
    "ledger-5d4c7b8f96 is gone",
  );
  fake.reply("revisions_get", HISTORY);
  await opened(fake);
  expect(screen.getByText("Nothing to compare")).toBeDefined();
  expect(screen.getByText(/ledger-5d4c7b8f96 is gone/)).toBeDefined();
  expect(screen.getByText("action.revision-gone")).toBeDefined();
  expect(screen.queryByTestId("diff")).toBeNull();
});
