import {
  act,
  cleanup,
  fireEvent,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type {
  ActionForm,
  ActionRef,
  ExtensionAction,
  ExtensionKind,
  FormInput,
  Plan,
  RowAction,
} from "@twigo/protocol";
import {
  createFake,
  plan,
  RESOURCES,
  type FakeBackend,
} from "@twigo/protocol/testing";
import type { Lookup, MenuId, Workbench } from "@twigo/workbench";
import { opened, serving } from "../../test/cluster";
import { held, installing, mountKube, spoken, used } from "../../test/fake";
import { settle } from "../../test/workbench";
import { withScreenSize } from "@twigo/ui/testing";
import { actionCommandId } from "./actions";

vi.mock("../edit/YamlEditor", () => ({ default: () => <div /> }));

withScreenSize(1400);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
});

const action = (
  name: string,
  title: string,
  rest: Partial<ExtensionAction> = {},
): ExtensionAction => ({
  name,
  title,
  icon: null,
  pinned: false,
  many: false,
  asks: false,
  writes: { what: "object" },
  ...rest,
});

const SYNC = action("sync", "Sync", {
  icon: "sync",
  pinned: true,
  many: true,
});
const STOP = action("stop", "Stop Sync", {
  icon: "stop",
  writes: { what: "status" },
});
const JOB = {
  what: "create",
  group: "batch",
  version: "v1",
  kind: "Job",
  elsewhere: false,
} as const;
const BACKUP = action("backup", "Back Up", { writes: JOB });

const DEPLOYMENTS: ExtensionKind = {
  ...spoken("apps", "Deployment", "deployments"),
  actions: [SYNC, STOP, BACKUP],
};
const PODS: ExtensionKind = {
  ...spoken("", "Pod", "pods"),
  actions: [action("sync", "Sync")],
};
const WIDGETS = used("widgets", [DEPLOYMENTS, PODS]);
const everyAction = DEPLOYMENTS.actions.map(({ name }) => ({
  extension: "widgets",
  name,
}));

const DEPLOYMENT_GVR = {
  group: "apps",
  version: "v1",
  resource: "deployments",
};
const LIST = "twigo://prod-eu/list/apps/v1/deployments";
const OBJECT =
  "twigo://prod-eu/object/apps/v1/deployments/payments/payments-api";

const commandOf = (name: string, gvr = DEPLOYMENT_GVR) =>
  actionCommandId({ extension: "widgets", name }, gvr);

const rowOf =
  (kind: "Deployment" | "Pod", more: Record<string, unknown> = {}): Lookup =>
  (key) => {
    const values: Record<string, unknown> = {
      "resource.selected": true,
      "resource.group": kind === "Pod" ? "" : "apps",
      "resource.kind": kind,
      ...more,
    };
    return key in values
      ? (values[key] as string | boolean)
      : key.includes("capability.");
  };

const labels = (workbench: Workbench, menu: MenuId, row: Lookup) =>
  workbench
    .actions(menu, row)
    .flat()
    .filter(({ id }) => id.startsWith("k8s.extension."))
    .map(({ label }) => label);

function cluster(header: readonly ActionRef[] = []): FakeBackend {
  const fake = installing([WIDGETS], serving(createFake()));
  fake.reply("extension_preview", null);
  fake.reply("object_open", (open, stream) => {
    queueMicrotask(() => {
      const batch = opened(open);
      const { overview } = batch;
      stream.push(
        overview
          ? {
              ...batch,
              overview: {
                ...overview,
                header: { ...overview.header, actions: [...header] },
              },
            }
          : batch,
      );
    });
    return fake.streams("object_open").length;
  });
  return fake;
}

const REVISION: FormInput = {
  name: "revision",
  title: "Revision",
  required: false,
  field: { kind: "text", value: "HEAD" },
  problem: null,
};
const FORM: ActionForm = {
  question: "Sync: deployment payments-api in payments on prod-eu",
  refused: null,
  inputs: [REVISION],
  faults: [],
  ready: true,
};
const PLANNED: Plan = plan({
  id: 41,
  friction: { kind: "confirm" },
  question: "Sync: deployment payments-api in payments on prod-eu",
  confirm: "Sync",
});

function acting(fake: FakeBackend, form: ActionForm = FORM): FakeBackend {
  fake.reply("extension_action_form", form);
  fake.action(PLANNED);
  fake.reply("command_cancel", null);
  return fake;
}

async function open(fake: FakeBackend, uri: string) {
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(uri);
  });
  await settle(12);
  return workbench;
}

const rows = () => screen.getAllByRole("row").slice(1);

/** The actions that are off on the object's page, each with its reason. */
async function off(fake: FakeBackend) {
  const workbench = await open(fake, OBJECT);
  await settle(12);
  const lookup = workbench.keys.lookup(
    screen.getByRole("toolbar", { name: /actions$/ }),
  );
  return Object.fromEntries(
    workbench
      .actions("resource/details", lookup)
      .flat()
      .filter(({ id, disabled }) => id.startsWith("k8s.extension.") && disabled)
      .map(({ label, reason }) => [label, reason]),
  );
}

test("each action is a command of its own kind, under an id that tells two kinds apart", async () => {
  const workbench = await mountKube(cluster());
  expect(commandOf("sync")).toBe("k8s.extension.widgets.sync.deployments.apps");
  const pods = commandOf("sync", {
    group: "",
    version: "v1",
    resource: "pods",
  });
  expect(pods).toBe("k8s.extension.widgets.sync.pods");
  expect(workbench.commands.get(commandOf("sync"))?.title).toBe("Sync…");
  expect(workbench.commands.get(pods)?.title).toBe("Sync…");
  expect(workbench.commands.get(commandOf("stop"))?.sends).toBe("write");

  const row = rowOf("Deployment");
  expect(labels(workbench, "resource/context", row)).toEqual([
    "Sync…",
    "Stop Sync…",
    "Back Up…",
  ]);
  expect(labels(workbench, "resource/context", rowOf("Pod"))).toEqual([
    "Sync…",
  ]);
  expect(
    workbench
      .actions("resource/details", row)
      .flat()
      .filter(({ pinned }) => pinned)
      .map(({ label }) => label),
  ).toContain("Sync…");
});

test("one that takes several objects has a command of its own for the marked rows, which goes by their kind", async () => {
  const workbench = await mountKube(cluster());
  const marked = (name: string) =>
    workbench.commands.get(`${commandOf(name)}.marked`)?.title;
  expect([marked("sync"), marked("stop")]).toEqual(["Sync…", undefined]);
  const offered = (group: string, kind: string) =>
    labels(
      workbench,
      "resource/marked",
      rowOf("Deployment", {
        listMarked: true,
        "marked.group": group,
        "marked.kind": kind,
      }),
    );
  expect(offered("apps", "Deployment")).toEqual(["Sync…"]);
  expect(offered("apps", "ReplicaSet")).toEqual([]);
  expect(offered("example.com", "Deployment")).toEqual([]);
});

test.each<[string, ExtensionAction["writes"]]>([
  ["resource.capability.patch", { what: "object" }],
  ["resource.capability.patch/status", { what: "status" }],
  ["capability.create.jobs.batch", JOB],
])(
  "over marked rows an action asks %s of them, not of the selected one",
  async (key, writes) => {
    const many = action("many", "Many", { many: true, writes });
    const kinds = [{ ...DEPLOYMENTS, actions: [many] }];
    const workbench = await mountKube(
      installing([used("widgets", kinds)], serving(createFake())),
    );
    const offered = (refused: string) =>
      labels(
        workbench,
        "resource/marked",
        rowOf("Pod", {
          listMarked: true,
          "marked.group": "apps",
          "marked.kind": "Deployment",
          "marked.statusServed": true,
          [refused]: false,
        }),
      );
    expect(offered(key)).toEqual(["Many…"]);
    expect(offered(`marked.${key}`)).toEqual([]);
  },
);

test("the commands come and go with the set in use, and one whose action stays the same is left alone", async () => {
  const fake = cluster();
  const workbench = await mountKube(fake);
  const sync = workbench.commands.get(commandOf("sync"));
  expect(sync).toBeDefined();
  const push = async (actions: readonly ExtensionAction[]) => {
    act(() => {
      fake
        .stream("extensions_watch")
        .push(
          held([used("widgets", [{ ...DEPLOYMENTS, actions: [...actions] }])]),
        );
    });
    await settle();
  };

  await push([SYNC, { ...STOP, title: "Halt" }]);
  expect(workbench.commands.get(commandOf("sync"))).toBe(sync);
  expect(workbench.commands.get(commandOf("stop"))?.title).toBe("Halt…");
  expect(workbench.commands.get(commandOf("backup"))).toBeUndefined();
  expect(labels(workbench, "resource/context", rowOf("Deployment"))).toEqual([
    "Sync…",
    "Halt…",
  ]);
  expect(labels(workbench, "resource/context", rowOf("Pod"))).toEqual([]);

  act(() => {
    fake.stream("extensions_watch").push(held([]));
  });
  await settle();
  expect(workbench.commands.get(commandOf("sync"))).toBeUndefined();
  expect(labels(workbench, "resource/context", rowOf("Deployment"))).toEqual(
    [],
  );
});

test("an object's page, docked or full, offers only what its header names", async () => {
  const offered = [{ extension: "widgets", name: "stop" }];
  const theirs = /^(Sync|Stop Sync|Back Up)…$/;
  const toolbar = () => screen.getByRole("toolbar", { name: /actions$/ });

  await open(cluster(offered), LIST);
  fireEvent.click(rows()[0] ?? document.body);
  await settle(12);
  expect(within(toolbar()).queryByRole("button", { name: theirs })).toBeNull();
  fireEvent.keyDown(within(toolbar()).getByRole("button", { name: "More" }), {
    key: "Enter",
  });
  await settle();
  expect(
    screen
      .getAllByRole("menuitem", { name: theirs })
      .map((item) => item.textContent),
  ).toEqual(["Stop Sync…"]);
  cleanup();

  await open(cluster(offered), OBJECT);
  expect(
    within(toolbar())
      .getAllByRole("button", { name: theirs })
      .map((button) => button.textContent),
  ).toEqual(["Stop Sync…"]);
});

test.each([
  [
    "patch of the status",
    { verb: "patch", subresource: "status" },
    { "Stop Sync…": "You may not patch its status" },
  ],
  [
    "patch of the object",
    { verb: "patch", subresource: undefined },
    { "Sync…": "You may not patch it" },
  ],
  [
    "create of what it makes",
    { verb: "create", subresource: undefined },
    { "Back Up…": "You may not create Jobs here" },
  ],
])("a refused %s says so on the action it stops", async (_, refused, said) => {
  const fake = cluster(everyAction);
  fake.reply("access_review", ({ checks }) =>
    checks.map(
      (check) =>
        check.verb !== refused.verb ||
        (check.subresource ?? undefined) !== refused.subresource,
    ),
  );
  expect(await off(fake)).toEqual(said);
});

test("what goes to another namespace is not held back by what the object's allows", async () => {
  const elsewhere = { ...BACKUP, writes: { ...JOB, elsewhere: true } };
  const actions = [SYNC, STOP, elsewhere];
  const fake = installing(
    [used("widgets", [{ ...DEPLOYMENTS, actions }])],
    cluster(everyAction),
  );
  fake.reply("access_review", ({ checks }) =>
    checks.map(({ verb }) => verb !== "create"),
  );
  expect(await off(fake)).toEqual({});
});

test("from the menu to the end by the keyboard alone, and the focus goes back where it was", async () => {
  const fake = acting(cluster([{ extension: "widgets", name: "stop" }]));
  await open(fake, LIST);
  fireEvent.click(rows()[0] ?? document.body);
  await settle(12);
  const toolbar = screen.getByRole("toolbar", { name: /actions$/ });
  const trigger = within(toolbar).getByRole("button", { name: "More" });
  act(() => {
    trigger.focus();
  });
  fireEvent.keyDown(trigger, { key: "Enter" });
  await settle();
  const item = screen.getByRole("menuitem", { name: "Stop Sync…" });
  act(() => {
    item.focus();
  });
  fireEvent.keyDown(item, { key: "Enter" });
  await settle(4);

  const dialog = screen.getByRole("dialog");
  expect(dialog.contains(document.activeElement)).toBe(true);
  expect(fake.requests("extension_action_form")).toEqual([
    {
      space: "prod-eu",
      targets: [
        {
          gvr: DEPLOYMENT_GVR,
          namespaced: true,
          namespace: expect.any(String) as string,
          name: expect.any(String) as string,
        },
      ],
      extension: "widgets",
      name: "stop",
      inputs: {},
    },
  ]);
  const field = within(dialog).getByLabelText("Revision");
  act(() => {
    field.focus();
  });
  fireEvent.submit(field);
  await settle(4);
  expect(fake.requests("command_execute")).toEqual([{ plan: 41, typed: null }]);
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(trigger);
});

test("a table's row with actions has a menu of them, which opens the dialog with what the row fills in", async () => {
  const fake = acting(cluster([{ extension: "widgets", name: "sync" }]));
  const actions: RowAction[] = [
    {
      title: "Sync to This",
      inputs: { revision: "abc123" },
      extension: "widgets",
      name: "sync",
    },
  ];
  const text = (value: string) => ({ type: "text" as const, text: value });
  const before = fake.requests("object_open").length;
  fake.reply("object_open", (request, stream) => {
    queueMicrotask(() => {
      const batch = opened(request);
      const { overview } = batch;
      stream.push(
        overview
          ? {
              ...batch,
              overview: {
                ...overview,
                header: {
                  ...overview.header,
                  actions: [{ extension: "widgets", name: "sync" }],
                },
                sections: [
                  {
                    id: "widgets.history",
                    title: "History",
                    summary: [],
                    tone: null,
                    fold: "open" as const,
                    blocks: [
                      {
                        type: "table" as const,
                        columns: ["Revision"],
                        rows: [
                          { cells: [text("abc123")], actions },
                          { cells: [text("def456")] },
                        ],
                      },
                    ],
                  },
                ],
              },
            }
          : batch,
      );
    });
    return fake.streams("object_open").length;
  });
  expect(before).toBe(0);
  await open(fake, OBJECT);

  const table = screen.getByRole("table", { name: "History" });
  const [first, second] = within(table).getAllByRole("row").slice(1);
  if (!first || !second) throw new Error("two rows");
  expect(within(second).queryByRole("button")).toBeNull();
  fireEvent.keyDown(
    within(first).getByRole("button", { name: "Row actions" }),
    {
      key: "Enter",
    },
  );
  await settle();
  fireEvent.click(screen.getByRole("menuitem", { name: "Sync to This…" }));
  await settle(4);
  expect(fake.requests("extension_action_form")[0]).toMatchObject({
    name: "sync",
    inputs: { revision: "abc123" },
    targets: [{ name: "payments-api" }],
  });
  expect(screen.getByRole("dialog")).toBeTruthy();
});

const bar = () => screen.queryByRole("toolbar", { name: "Marked rows" });
const tick = (at: number) => {
  const row = rows()[at] ?? document.body;
  fireEvent.click(within(row).getByRole("checkbox"));
};

test.each([
  ["who may patch the status alone has", ["status"], "status", ["Stop Sync…"]],
  [
    "where the kind serves no status of its own, who may patch the object has",
    [],
    null,
    ["Sync…", "Stop Sync…"],
  ],
])(
  "%s over marked rows what writes the status",
  async (_, subresources, granted, names) => {
    const actions = [SYNC, { ...STOP, many: true }];
    const fake = installing(
      [used("widgets", [{ ...DEPLOYMENTS, actions }])],
      serving(createFake()),
    );
    fake.reply("resources_watch", (id, stream) => {
      stream.push({
        state: "ready",
        cluster: `https://${id}.example:6443`,
        resources: RESOURCES.map((each) =>
          each.gvr.resource === "deployments"
            ? { ...each, subresources }
            : each,
        ),
      });
      return null;
    });
    fake.reply("access_review", ({ checks }) =>
      checks.map(
        ({ verb, subresource }) => verb !== "patch" || subresource === granted,
      ),
    );
    await open(fake, LIST);
    tick(0);
    await settle(4);
    const offered = within(bar() ?? document.body);
    expect(
      offered
        .queryAllByRole("button", { name: /Sync…$/ })
        .map(({ textContent }) => textContent),
    ).toEqual(names);
  },
);

test("over marked rows Delete, Clear Marks and what an extension pins are pinned", async () => {
  const actions = [action("check", "Check", { many: true }), SYNC];
  const workbench = await mountKube(
    installing(
      [used("widgets", [{ ...DEPLOYMENTS, actions }])],
      serving(createFake()),
    ),
  );
  const lookup = rowOf("Deployment", {
    listMarked: true,
    "marked.group": "apps",
    "marked.kind": "Deployment",
  });
  expect(
    workbench
      .actions("resource/marked", lookup)
      .flat()
      .filter(({ pinned }) => pinned)
      .map(({ label }) => label),
  ).toEqual(["Sync…", "Delete", "Clear Marks"]);
});

test("the marked rows' bar acts on all of them where each allows it, and takes the marks off once it is done", async () => {
  const fake = acting(cluster(), { ...FORM, inputs: [] });
  let refused: string | undefined;
  fake.reply("access_review", ({ namespace, checks }) =>
    checks.map(
      ({ verb, name }) =>
        verb !== "patch" || (namespace !== null && name !== refused),
    ),
  );
  await open(fake, LIST);
  tick(0);
  tick(1);
  await settle(4);
  const sync = () =>
    within(bar() ?? document.body).queryByRole("button", { name: "Sync…" });
  const answer = async (button: string) => {
    fireEvent.click(sync() ?? document.body);
    await settle(4);
    const dialog = within(screen.getByRole("dialog"));
    fireEvent.click(dialog.getByRole("button", { name: button }));
    await settle(4);
  };
  await answer("Cancel");
  const [first, second] =
    fake.requests("extension_action_form")[0]?.targets ?? [];
  expect(second?.name).toEqual(expect.any(String));

  refused = second?.name;
  tick(1);
  tick(1);
  await settle(4);
  expect(bar()).not.toBeNull();
  expect(sync()).toBeNull();
  refused = undefined;
  tick(1);
  tick(1);
  await settle(4);

  await answer("Sync");
  expect(fake.requests("extension_action_form")[1]?.targets).toEqual([
    first,
    second,
  ]);
  expect(bar()).toBeNull();
});
