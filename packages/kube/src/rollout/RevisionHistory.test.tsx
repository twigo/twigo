import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { IpcError, type History, type Revision } from "@twigo/protocol";
import {
  createFake,
  objectBatch,
  OBJECTS,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { withScreenSize } from "@twigo/ui/testing";
import { serving } from "../../test/cluster";
import { mountKube, openList } from "../../test/fake";
import { settle } from "../../test/workbench";
import { DWELL_MS } from "../Details";
import { diffUri } from "../uri";

vi.mock("../edit/YamlEditor", () => ({ default: () => <div /> }));

withScreenSize(1280);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const DEPLOYMENT =
  "twigo://prod-eu/object/apps/v1/deployments/payments/payments-api";
const STATEFULSET =
  "twigo://prod-eu/object/apps/v1/statefulsets/payments/ledger";
const DAEMONSET = "twigo://prod-eu/object/apps/v1/daemonsets/payments/agent";
const POD =
  "twigo://prod-eu/object//v1/pods/payments/payments-api-7f9c8d6b5-h8lbx";

const [NEWEST, MIDDLE, OLDEST] = [
  "payments-api-6b9f7d5c84",
  "payments-api-7c8d9e0f12",
  "payments-api-5d4c7b8f96",
];

function revision(
  name: string,
  number: number,
  rest: Partial<Revision> = {},
): Revision {
  return {
    name,
    uid: name,
    number,
    earlier: [],
    created: "2026-12-07T09:30:00Z",
    images: [`registry.example/payments-api:1.${String(number)}`],
    restart: false,
    cause: null,
    current: false,
    pods: null,
    ...rest,
  };
}

const HISTORY: History = {
  revisions: [
    revision(NEWEST, 5, {
      earlier: [3],
      current: true,
      cause: "bump to 1.5",
      pods: { ready: 3, desired: 3 },
    }),
    revision(MIDDLE, 4, { restart: true, pods: { ready: 0, desired: 0 } }),
    revision(OLDEST, 2),
  ],
  problem: null,
};

const REFUSED = new IpcError("server.forbidden", "replicasets is forbidden");

async function open(
  uri: string,
  history: History | null = HISTORY,
  fake: FakeBackend = createFake(),
) {
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(uri);
  });
  await settle(6);
  const stream = fake.stream("object_open");
  const kind = uri.includes("/deployments/") ? "deployment" : "pod";
  const push = (next: History | null) => {
    act(() => {
      stream.push(
        objectBatch({ overview: OBJECTS[kind].overview, history: next }),
      );
    });
  };
  push(history);
  await settle(3);
  return { workbench, fake, push };
}

const views = () =>
  within(screen.getByRole("tablist", { name: "Views of the object" }))
    .getAllByRole("tab")
    .map((tab) => tab.textContent.replace(/\d+$/, ""));

async function showHistory() {
  fireEvent.click(screen.getByRole("tab", { name: "History" }));
  await settle(4);
}

const rows = () => screen.getAllByRole("row").slice(1);
const cell = (row: HTMLElement, column: string) =>
  row.querySelector(`[data-column="${column}"]`)?.textContent ?? "";
const rowOf = (name: string) => {
  const found = rows().find((each) => cell(each, "revision").includes(name));
  if (!found) throw new Error(`no row ${name}`);
  return found;
};
const byNumber = (number: number) => {
  const found = rows().find(
    (each) => cell(each, "revision").split(/\D/)[0] === String(number),
  );
  if (!found) throw new Error(`no row of revision ${String(number)}`);
  return found;
};
const marked = () =>
  rows()
    .filter(
      (each) =>
        within(each).queryByRole("checkbox", { name: "Unmark row" }) !== null,
    )
    .map((each) => cell(each, "revision").split(/\D/)[0]);

async function menuOf(row: HTMLElement) {
  fireEvent.contextMenu(row);
  await settle(2);
  const items = screen.getAllByRole("menuitem").map((item) => item.textContent);
  fireEvent.keyDown(document.activeElement ?? document.body, {
    key: "Escape",
  });
  await settle(2);
  return items;
}

test("a Deployment's, a StatefulSet's and a DaemonSet's editor has the History view, and no other kind's has", async () => {
  for (const uri of [DEPLOYMENT, STATEFULSET, DAEMONSET]) {
    await open(uri);
    expect(views(), uri).toEqual([
      "Overview",
      "YAML",
      "Events",
      "Tree",
      "History",
    ]);
    cleanup();
  }
  await open(POD);
  expect(views()).toEqual(["Overview", "YAML", "Events", "Tree"]);
});

test("the page asks for the revisions only while History shows", async () => {
  const fake = createFake();
  await open(DEPLOYMENT, null, fake);
  const asked = () => {
    const sent = fake.requests("object_set_parts");
    const opens = fake.requests("object_open");
    return (sent[sent.length - 1] ?? opens[opens.length - 1])?.parts.history;
  };
  expect(asked()).toBe(false);
  await showHistory();
  expect(asked()).toBe(true);
  fireEvent.click(screen.getByRole("tab", { name: "Events" }));
  await settle(3);
  expect(asked()).toBe(false);
});

test("the revisions are listed newest first, the one the workload runs marked Current and a renumbered one saying what it was", async () => {
  await open(DEPLOYMENT);
  await showHistory();
  expect(screen.getByRole("grid", { name: "Revisions" })).toBeDefined();
  expect(rows().map((each) => cell(each, "revision"))).toEqual([
    "5 was 3 Current",
    "4",
    "2",
  ]);
  const newest = byNumber(5);
  const middle = byNumber(4);
  const oldest = byNumber(2);
  expect(cell(newest, "images")).toBe("registry.example/payments-api:1.5");
  expect(cell(newest, "cause")).toBe("bump to 1.5");
  expect(cell(newest, "pods")).toBe("3/3");
  expect(cell(middle, "images")).toBe("Restart");
  expect(cell(middle, "pods")).toBe("0/0");
  expect(cell(oldest, "images")).toBe("registry.example/payments-api:1.2");
  expect(cell(oldest, "pods")).toBe("");
  expect(screen.getAllByText("Current")).toHaveLength(1);
});

test("a history the cluster refuses draws as a refused list does: access denied, sign-in needed, or the error with Retry, which reopens the object", async () => {
  const { fake, push } = await open(DEPLOYMENT, {
    revisions: [],
    problem: REFUSED,
  });
  await showHistory();
  expect(screen.getByText("Access denied")).toBeDefined();
  expect(screen.getByText("You may not list replicasets.")).toBeDefined();
  expect(screen.queryByRole("grid", { name: "Revisions" })).toBeNull();

  push({
    revisions: [],
    problem: new IpcError(
      "server.unauthorized",
      "the cluster does not accept the credentials",
    ),
  });
  await settle(3);
  expect(screen.getByText("Sign-in needed")).toBeDefined();
  expect(screen.queryByText("Access denied")).toBeNull();

  push({
    revisions: [],
    problem: new IpcError("server.timeout", "the cluster did not answer"),
  });
  await settle(3);
  expect(screen.getByText("Could not load the revisions")).toBeDefined();
  expect(screen.getByText(/the cluster did not answer/)).toBeDefined();
  const opened = fake.requests("object_open").length;
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await settle(6);
  expect(fake.requests("object_open")).toHaveLength(opened + 1);
});

test("a workload with no revisions says so", async () => {
  await open(DEPLOYMENT, { revisions: [], problem: null });
  await showHistory();
  expect(screen.getByText("No revisions")).toBeDefined();
});

test("marks are by the revision's name, so a rollback that renumbers keeps them, and two marked revisions offer their comparison, older on the left", async () => {
  const { workbench, push } = await open(DEPLOYMENT);
  await showHistory();
  const bar = () => screen.queryByRole("toolbar", { name: "Marked rows" });
  expect(bar()).toBeNull();
  fireEvent.click(
    within(rowOf("4")).getByRole("checkbox", { name: "Mark row" }),
  );
  await settle(2);
  expect(marked()).toEqual(["4"]);
  expect(bar()?.textContent).toBe("1 markedClear Marks⎋");
  fireEvent.click(
    within(rowOf("2")).getByRole("checkbox", { name: "Mark row" }),
  );
  await settle(2);
  expect(marked()).toEqual(["4", "2"]);
  expect(bar()?.textContent).toMatch(/^2 markedCompareClear Marks⎋$/);

  push({
    revisions: [
      revision(MIDDLE, 6, { earlier: [4], current: true }),
      revision(NEWEST, 5),
      revision(OLDEST, 2),
    ],
    problem: null,
  });
  await settle(3);
  expect(marked()).toEqual(["6", "2"]);

  const opened = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  fireEvent.click(
    within(bar() ?? document.body).getByRole("button", { name: /^Compare/ }),
  );
  await settle(2);
  expect(opened).toHaveBeenLastCalledWith(
    diffUri({
      kind: "revisions",
      editor: DEPLOYMENT,
      from: OLDEST,
      to: MIDDLE,
    }),
  );
});

test("Clear Marks and Escape clear the marks, and a mark of a revision the workload no longer lists is not counted", async () => {
  const { push } = await open(DEPLOYMENT);
  await showHistory();
  const mark = async (name: string) => {
    fireEvent.click(
      within(rowOf(name)).getByRole("checkbox", { name: "Mark row" }),
    );
    await settle(2);
  };
  await mark("4");
  await mark("2");
  push({
    revisions: [revision(NEWEST, 5, { current: true }), revision(OLDEST, 2)],
    problem: null,
  });
  await settle(3);
  expect(marked()).toEqual(["2"]);
  expect(screen.getByRole("toolbar", { name: "Marked rows" }).textContent).toBe(
    "1 markedClear Marks⎋",
  );

  fireEvent.keyDown(screen.getByRole("grid", { name: "Revisions" }), {
    key: "Escape",
    code: "Escape",
  });
  await settle(2);
  expect(marked()).toEqual([]);
  expect(screen.queryByRole("toolbar", { name: "Marked rows" })).toBeNull();
});

test("a revision's menu rolls back to it, compares it with the one before, and opens its object; the current one has no roll back, and the oldest listed has no previous", async () => {
  const { workbench } = await open(DEPLOYMENT);
  await showHistory();
  expect(await menuOf(byNumber(5))).toEqual([
    "Compare with Previous",
    "Open Revision",
  ]);
  expect(await menuOf(byNumber(4))).toEqual([
    "Roll Back to This Revision…",
    "Compare with Previous",
    "Open Revision",
  ]);
  expect(await menuOf(byNumber(2))).toEqual([
    "Roll Back to This Revision…",
    "Open Revision",
  ]);

  const opened = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  const choose = async (row: HTMLElement, name: string) => {
    fireEvent.contextMenu(row);
    await settle(2);
    fireEvent.click(screen.getByRole("menuitem", { name }));
    await settle(2);
  };
  await choose(byNumber(4), "Roll Back to This Revision…");
  expect(opened).toHaveBeenLastCalledWith(
    diffUri({ kind: "rollback", editor: DEPLOYMENT, revision: MIDDLE }),
  );
  await choose(byNumber(4), "Compare with Previous");
  expect(opened).toHaveBeenLastCalledWith(
    diffUri({
      kind: "revisions",
      editor: DEPLOYMENT,
      from: OLDEST,
      to: MIDDLE,
    }),
  );
  await choose(byNumber(4), "Open Revision");
  expect(opened).toHaveBeenLastCalledWith(
    `twigo://prod-eu/object/apps/v1/replicasets/payments/${MIDDLE}`,
  );
});

test("a StatefulSet's revision opens its ControllerRevision", async () => {
  const { workbench } = await open(STATEFULSET, {
    revisions: [revision("ledger-6b9f7d5c84", 3, { current: true })],
    problem: null,
  });
  await showHistory();
  const opened = vi
    .spyOn(workbench.editors, "open")
    .mockImplementation(() => undefined);
  fireEvent.contextMenu(byNumber(3));
  await settle(2);
  fireEvent.click(screen.getByRole("menuitem", { name: "Open Revision" }));
  await settle(2);
  expect(opened).toHaveBeenLastCalledWith(
    "twigo://prod-eu/object/apps/v1/controllerrevisions/payments/ledger-6b9f7d5c84",
  );
});

test("the workload's own verbs do not act from inside the revisions", async () => {
  const { workbench } = await open(DEPLOYMENT);
  await showHistory();
  const grid = screen.getByRole("grid", { name: "Revisions" });
  const lookup = workbench.keys.lookup(grid);
  expect(lookup("resource.selected")).toBe(false);
  expect(lookup("listMarked")).toBe(false);
  expect(workbench.commands.enabled("k8s.resource.restart", lookup)).toBe(
    false,
  );
});

async function openInspector() {
  const fake = serving(createFake());
  fake.reply("object_open", (_request, stream) => {
    queueMicrotask(() => {
      stream.push(objectBatch({ overview: OBJECTS.deployment.overview }));
    });
    return fake.streams("object_open").length;
  });
  const workbench = await openList(
    fake,
    "twigo://prod-eu/list/apps/v1/deployments",
  );
  fireEvent.click(rows()[0] ?? document.body);
  await act(() => vi.advanceTimersByTimeAsync(DWELL_MS));
  await settle(6);
  const inspector = () =>
    within(screen.getByRole("complementary", { name: "Deployment details" }));
  fireEvent.click(inspector().getByRole("tab", { name: "History" }));
  await settle(3);
  return { fake, workbench, inspector };
}

const inspected = (
  inspector: ReturnType<Awaited<ReturnType<typeof openInspector>>["inspector"]>,
) => inspector.getAllByRole("row").slice(1);

test("the inspector of a Deployment has History, and asks for the revisions while it shows", async () => {
  const { fake, inspector } = await openInspector();
  const sent = fake.requests("object_set_parts");
  expect(sent[sent.length - 1]?.parts.history).toBe(true);
  act(() => {
    fake.stream("object_open").push(objectBatch({ history: HISTORY }));
  });
  await settle(3);
  expect(
    within(inspector().getByRole("tabpanel", { name: "History" })).getAllByRole(
      "row",
    ),
  ).toHaveLength(HISTORY.revisions.length + 1);
  expect(inspector().getByText("Current")).toBeDefined();
});

test("Escape in the inspector's History clears its marks and leaves the inspector open, and a second Escape closes it", async () => {
  const { fake, inspector } = await openInspector();
  act(() => {
    fake.stream("object_open").push(objectBatch({ history: HISTORY }));
  });
  await settle(3);
  const [first] = inspected(inspector());
  if (!first) throw new Error("no revision rows");
  fireEvent.click(within(first).getByRole("checkbox", { name: "Mark row" }));
  await settle(2);
  expect(
    inspector().getByRole("toolbar", { name: "Marked rows" }),
  ).toBeDefined();

  fireEvent.keyDown(inspector().getByRole("grid", { name: "Revisions" }), {
    key: "Escape",
    code: "Escape",
  });
  await settle(2);
  expect(
    inspector().queryByRole("toolbar", { name: "Marked rows" }),
  ).toBeNull();
  expect(
    screen.queryByRole("complementary", { name: "Deployment details" }),
  ).not.toBeNull();

  fireEvent.keyDown(inspector().getByRole("grid", { name: "Revisions" }), {
    key: "Escape",
    code: "Escape",
  });
  await settle(2);
  expect(
    screen.queryByRole("complementary", { name: "Deployment details" }),
  ).toBeNull();
});

test("Escape clears the marks from anywhere in the inspector while History shows them, and closes the inspector once there are none", async () => {
  const { fake, inspector } = await openInspector();
  act(() => {
    fake.stream("object_open").push(objectBatch({ history: HISTORY }));
  });
  await settle(3);
  const [first] = inspected(inspector());
  if (!first) throw new Error("no revision rows");
  fireEvent.click(within(first).getByRole("checkbox", { name: "Mark row" }));
  await settle(2);
  expect(
    inspector().getByRole("toolbar", { name: "Marked rows" }),
  ).toBeDefined();

  const tab = () => inspector().getByRole("tab", { name: "History" });
  fireEvent.keyDown(tab(), { key: "Escape", code: "Escape" });
  await settle(2);
  expect(
    inspector().queryByRole("toolbar", { name: "Marked rows" }),
  ).toBeNull();
  expect(
    screen.queryByRole("complementary", { name: "Deployment details" }),
  ).not.toBeNull();

  fireEvent.click(inspector().getByRole("tab", { name: "Overview" }));
  await settle(2);
  fireEvent.click(inspector().getByRole("tab", { name: "History" }));
  await settle(2);
  fireEvent.keyDown(tab(), { key: "Escape", code: "Escape" });
  await settle(2);
  expect(
    screen.queryByRole("complementary", { name: "Deployment details" }),
  ).toBeNull();
});

test("Escape clears the marks from anywhere in the page while History shows them, and not while another view is shown", async () => {
  const { workbench } = await open(DEPLOYMENT);
  await showHistory();
  fireEvent.click(
    within(rowOf("4")).getByRole("checkbox", { name: "Mark row" }),
  );
  await settle(2);
  const press = (element: HTMLElement) => {
    fireEvent.keyDown(element, { key: "Escape", code: "Escape" });
  };

  fireEvent.click(screen.getByRole("tab", { name: "Events" }));
  await settle(3);
  const lookup = workbench.keys.lookup(
    screen.getByRole("tab", { name: "Events" }),
  );
  expect(lookup("rollout.marked")).toBe(false);

  fireEvent.click(screen.getByRole("tab", { name: "History" }));
  await settle(3);
  expect(marked()).toEqual(["4"]);
  press(screen.getByRole("tab", { name: "History" }));
  await settle(2);
  expect(marked()).toEqual([]);
});

test("the inspector keeps its marks over a Retry, which reopens the object", async () => {
  const { fake, inspector } = await openInspector();
  const push = async (history: History) => {
    act(() => {
      fake.stream("object_open").push(objectBatch({ history }));
    });
    await settle(3);
  };
  const marked = () =>
    inspected(inspector()).filter(
      (row) =>
        within(row).queryByRole("checkbox", { name: "Unmark row" }) !== null,
    ).length;
  await push(HISTORY);
  const [first] = inspected(inspector());
  if (!first) throw new Error("no revision rows");
  fireEvent.click(within(first).getByRole("checkbox", { name: "Mark row" }));
  await settle(2);
  expect(marked()).toBe(1);

  await push({
    revisions: [],
    problem: new IpcError("server.timeout", "the cluster did not answer"),
  });
  const opened = fake.requests("object_open").length;
  fireEvent.click(inspector().getByRole("button", { name: "Retry" }));
  await settle(6);
  expect(fake.requests("object_open")).toHaveLength(opened + 1);
  await push(HISTORY);
  expect(marked()).toBe(1);
});

const listed = () =>
  screen
    .getAllByRole("row")
    .slice(1)
    .filter((row) => row.closest("aside") === null);

async function select(index: number) {
  fireEvent.click(listed()[index] ?? document.body);
  await act(() => vi.advanceTimersByTimeAsync(DWELL_MS));
  await settle(6);
}

test("the inspector's marks are its own: an editor of the same workload closing leaves them, and they go with the object it shows and with the inspector", async () => {
  const { fake, workbench, inspector } = await openInspector();
  const push = async () => {
    act(() => {
      fake.stream("object_open").push(objectBatch({ history: HISTORY }));
    });
    await settle(3);
  };
  const marked = () =>
    inspected(inspector()).filter(
      (row) =>
        within(row).queryByRole("checkbox", { name: "Unmark row" }) !== null,
    ).length;
  await push();
  const markFirst = async () => {
    const [first] = inspected(inspector());
    if (!first) throw new Error("no revision rows");
    fireEvent.click(within(first).getByRole("checkbox", { name: "Mark row" }));
    await settle(2);
  };
  await markFirst();
  expect(marked()).toBe(1);

  const row = listed()[0];
  const object = `twigo://prod-eu/object/apps/v1/deployments/${row ? cell(row, "Namespace") : ""}/${row ? cell(row, "Name") : ""}`;
  act(() => {
    workbench.editors.open(object);
  });
  await settle(4);
  act(() => {
    workbench.editors.close(object);
  });
  await settle(4);
  expect(marked()).toBe(1);

  await select(1);
  await push();
  expect(marked()).toBe(0);
  await select(0);
  await push();
  expect(marked()).toBe(0);

  await markFirst();
  expect(marked()).toBe(1);
  fireEvent.click(inspector().getByRole("button", { name: "Close details" }));
  await settle(3);
  await select(0);
  await push();
  expect(marked()).toBe(0);
});
