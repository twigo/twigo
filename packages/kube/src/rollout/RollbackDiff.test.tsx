import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  IpcError,
  type ContextAccess,
  type RollbackPreviewed,
} from "@twigo/protocol";
import {
  ACCESS,
  context,
  createFake,
  plan,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { POLICY_LOCK } from "../../test/edits";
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

const DEPLOYMENTS = { group: "apps", version: "v1", resource: "deployments" };
const EDITOR = "twigo://prod-eu/object/apps/v1/deployments/payments/ticker";
const REVISION = "ticker-5d4c7b8f96";
const TAB = diffUri({ kind: "rollback", editor: EDITOR, revision: REVISION });
const OTHER = diffUri({
  kind: "rollback",
  editor: EDITOR,
  revision: "ticker-7c8",
});

const LIVE = { kind: "Deployment", spec: { image: "ticker:1.2" } };
const RESULT = { kind: "Deployment", spec: { image: "ticker:1.1" } };

function ready(
  rest: Partial<Extract<RollbackPreviewed, { state: "ready" }>> = {},
): RollbackPreviewed {
  return {
    state: "ready",
    id: 4,
    number: 3,
    live: LIVE,
    result: RESULT,
    warnings: [],
    ...rest,
  };
}

function writable(
  answer: RollbackPreviewed,
  access: ContextAccess = ACCESS.development,
) {
  const fake = createFake();
  fake.contexts(context("prod-eu", { access }));
  fake.reply("rollback_preview", answer);
  return fake;
}

async function opened(fake: FakeBackend) {
  const workbench = await mountKube(fake);
  act(() => {
    workbench.editors.open(TAB);
  });
  await settle();
  return workbench;
}

const roll = () => screen.queryByRole("button", { name: "Roll Back" });
const press = () => {
  fireEvent.click(screen.getByRole("button", { name: "Roll Back" }));
};

test("the tab asks for the dry run as it opens, and shows the live workload against the result with its warnings", async () => {
  const fake = writable(ready({ warnings: ["unknown field spec.hostPID"] }));
  await opened(fake);
  expect(fake.requests("rollback_preview")).toEqual([
    {
      space: "prod-eu",
      target: {
        gvr: DEPLOYMENTS,
        namespaced: true,
        namespace: "payments",
        name: "ticker",
      },
      revision: REVISION,
    },
  ]);
  expect(screen.getByText("rolling back to revision 3")).toBeDefined();
  const diff = screen.getByTestId("diff");
  expect(diff.textContent).toContain("image: ticker:1.2");
  expect(diff.textContent).toContain("image: ticker:1.1");
  expect(diff.dataset.originalLabel).toBe("Live");
  expect(diff.dataset.modifiedLabel).toBe("Rolled back to revision 3");
  expect(screen.getByText("The server warns")).toBeDefined();
  expect(screen.getByText("unknown field spec.hostPID")).toBeDefined();
  expect(roll()).not.toBeNull();
});

test("Roll Back plans from the preview the tab showed, and the tab goes once the plan is done", async () => {
  const fake = writable(ready());
  fake.action(plan({ friction: { kind: "atOnce" } }));
  const workbench = await opened(fake);
  expect(workbench.editors.title(TAB)).toBeDefined();
  const asked = fake.requests("rollback_preview").length;

  press();
  await settle();

  expect(fake.requests("command_plan")).toEqual([
    { action: "rollback", space: "prod-eu", preview: 4 },
  ]);
  expect(fake.requests("command_execute")).toHaveLength(1);
  expect(fake.requests("rollback_preview")).toHaveLength(asked);
  expect(workbench.editors.title(TAB)).toBeUndefined();
});

test("Roll Back runs from the palette on the active rollback tab, and is not offered while no ready rollback is the active editor", async () => {
  const fake = writable(ready());
  fake.action(plan({ friction: { kind: "atOnce" } }));
  const workbench = await opened(fake);
  const palette = async () =>
    (
      await workbench.quickAccess.resolve(">")?.provider.items("", {
        lookup: workbench.keys.lookup(document.body),
      })
    )?.map(({ id }) => id);

  expect(await palette()).toContain("k8s.rollout.confirm");
  await workbench.commands.execute(
    "k8s.rollout.confirm",
    workbench.keys.lookup(document.body),
  );
  await settle();
  expect(fake.requests("command_plan")).toEqual([
    { action: "rollback", space: "prod-eu", preview: 4 },
  ]);
  expect(await palette()).not.toContain("k8s.rollout.confirm");
});

test("where the plan asks, the tab waits for the answer and plans once, and a confirmation dismissed leaves the tab asking a fresh dry run", async () => {
  const fake = writable(ready(), ACCESS.staging);
  fake.action(plan({ friction: { kind: "confirm" } }));
  const workbench = await opened(fake);

  press();
  await settle();
  expect(workbench.operations.asking).toBeDefined();
  const behind = screen.getByRole("button", {
    name: "Roll Back",
    hidden: true,
  });
  expect(behind.hasAttribute("disabled")).toBe(true);
  await workbench.commands.execute(
    "k8s.rollout.confirm",
    workbench.keys.lookup(null),
    { uri: TAB },
  );
  await settle();
  expect(fake.requests("command_plan")).toHaveLength(1);
  expect(workbench.editors.title(TAB)).toBeDefined();
  expect(fake.requests("rollback_preview")).toHaveLength(1);

  fake.reply("rollback_preview", ready({ id: 9, number: 3 }));
  act(() => {
    workbench.operations.asking?.cancel();
  });
  await settle();
  expect(workbench.editors.title(TAB)).toBeDefined();
  expect(fake.requests("rollback_preview")).toHaveLength(2);
  expect(screen.getByTestId("diff")).toBeDefined();
  press();
  await settle();
  expect(fake.requests("command_plan")[1]).toEqual({
    action: "rollback",
    space: "prod-eu",
    preview: 9,
  });
});

test("a plan that fails because the preview was taken keeps the tab and shows what a rollback would do now, or why it cannot", async () => {
  const fake = writable(ready());
  fake.refuse("command_plan", "bus.not-waiting", "no preview 4 waits to apply");
  const workbench = await opened(fake);
  fake.reply("rollback_preview", ready({ id: 8, number: 3 }));

  press();
  await settle();
  expect(fake.requests("command_plan")).toHaveLength(1);
  expect(fake.requests("rollback_preview")).toHaveLength(2);
  expect(workbench.editors.title(TAB)).toBeDefined();
  expect(screen.getByTestId("diff")).toBeDefined();
  expect(roll()).not.toBeNull();

  fake.reply("rollback_preview", () => {
    throw new IpcError("action.revision-gone", "the revision is gone");
  });
  press();
  await settle();
  expect(fake.requests("rollback_preview")).toHaveLength(3);
  expect(screen.getByText("action.revision-gone")).toBeDefined();
  expect(roll()).toBeNull();
  expect(workbench.editors.title(TAB)).toBeDefined();
});

test("a tab closed while its plan waits for the answer stays closed when the person dismisses it", async () => {
  const fake = writable(ready(), ACCESS.staging);
  fake.action(plan({ friction: { kind: "confirm" } }));
  const workbench = await opened(fake);

  press();
  await settle();
  act(() => {
    workbench.editors.close(TAB);
  });
  act(() => {
    workbench.operations.asking?.cancel();
  });
  await settle();
  expect(workbench.editors.title(TAB)).toBeUndefined();
  expect(fake.requests("rollback_preview")).toHaveLength(1);
});

test("a plan the gate refuses leaves the tab as it was, with Roll Back to try again", async () => {
  const fake = writable(ready());
  fake.refuse("command_plan", "policy.blocked", "prod-eu is read-only", {
    blocked: {
      context: "prod-eu",
      mode: "read-only",
      source: { kind: "environment", environment: "production" },
      class: "write",
      reason: "mode",
      verb: "patch",
      target: "deployments/ticker in payments",
    },
  });
  const workbench = await opened(fake);

  press();
  await settle();

  expect(fake.requests("command_plan")).toHaveLength(1);
  expect(workbench.editors.title(TAB)).toBeDefined();
  expect(screen.getByTestId("diff")).toBeDefined();
  expect(
    screen.getByRole("button", { name: "Roll Back" }).hasAttribute("disabled"),
  ).toBe(false);
});

test("a dry run that answers after its tab closed is dropped, so the tab asks anew when it opens again", async () => {
  const fake = createFake();
  fake.contexts(context("prod-eu", { access: ACCESS.development }));
  const held = fake.hold("rollback_preview");
  const workbench = await opened(fake);
  act(() => {
    workbench.editors.close(TAB);
  });
  await settle();
  held.release(ready({ number: 2 }));
  await settle();

  act(() => {
    workbench.editors.open(TAB);
  });
  await settle();
  expect(fake.requests("rollback_preview")).toHaveLength(2);
  held.release(ready({ number: 3 }));
  await settle();
  expect(screen.getByText("rolling back to revision 3")).toBeDefined();
});

test("tabs of one workload replace each other's preview: the older shows it and offers Preview Again, which replaces the newer", async () => {
  const fake = createFake();
  fake.contexts(context("prod-eu", { access: ACCESS.development }));
  fake.reply("rollback_preview", (request) =>
    request.revision === REVISION
      ? ready({ id: 4, number: 3 })
      : ready({ id: 5, number: 2 }),
  );
  const workbench = await opened(fake);
  expect(roll()).not.toBeNull();

  act(() => {
    workbench.editors.open(OTHER);
  });
  await settle();
  expect(screen.getByText("rolling back to revision 2")).toBeDefined();
  act(() => {
    workbench.editors.open(TAB);
  });
  await settle();
  expect(
    screen.getByText("A newer preview took this one's place"),
  ).toBeDefined();
  expect(screen.queryByTestId("diff")).toBeNull();
  expect(roll()).toBeNull();
  expect(fake.requests("rollback_preview")).toHaveLength(2);

  fireEvent.click(screen.getByRole("button", { name: "Preview Again" }));
  await settle();
  expect(fake.requests("rollback_preview")).toHaveLength(3);
  expect(screen.getByText("rolling back to revision 3")).toBeDefined();
  expect(roll()).not.toBeNull();
  act(() => {
    workbench.editors.open(OTHER);
  });
  await settle();
  expect(
    screen.getByText("A newer preview took this one's place"),
  ).toBeDefined();
  expect(roll()).toBeNull();
});

test("a dry run that answers ready after a newer one of the workload was asked is shown as replaced", async () => {
  const fake = createFake();
  fake.contexts(context("prod-eu", { access: ACCESS.development }));
  const held = fake.hold("rollback_preview");
  const workbench = await opened(fake);
  act(() => {
    workbench.editors.open(OTHER);
  });
  await settle();

  held.release(ready({ id: 4, number: 3 }));
  held.release(ready({ id: 5, number: 2 }));
  await settle();
  expect(screen.getByText("rolling back to revision 2")).toBeDefined();
  expect(roll()).not.toBeNull();
  act(() => {
    workbench.editors.open(TAB);
  });
  await settle();
  expect(
    screen.getByText("A newer preview took this one's place"),
  ).toBeDefined();
  expect(roll()).toBeNull();
});

test.each([
  ["bus.preview-replaced", "another preview took its place"],
  ["credentials.replaced", "the context changed"],
] as const)(
  "a dry run the core answers with %s offers Preview Again",
  async (code, message) => {
    const fake = createFake();
    fake.contexts(context("prod-eu", { access: ACCESS.development }));
    fake.refuse("rollback_preview", code, message);
    await opened(fake);
    expect(screen.getByText(code)).toBeDefined();
    fake.reply("rollback_preview", ready());
    fireEvent.click(screen.getByRole("button", { name: "Preview Again" }));
    await settle();
    expect(screen.getByTestId("diff")).toBeDefined();
  },
);

test("a workload that already runs the revision's template says so and offers no Roll Back", async () => {
  await opened(writable({ state: "unchanged", number: 3 }));
  expect(screen.getByText("Nothing to roll back")).toBeDefined();
  expect(
    screen.getByText(/already runs the template of revision 3/),
  ).toBeDefined();
  expect(roll()).toBeNull();
  expect(screen.queryByTestId("diff")).toBeNull();
});

test("a refusal takes the diff's place with its message and code, and one that says the cluster moved on offers Preview Again, which asks anew", async () => {
  const fake = createFake();
  fake.contexts(context("prod-eu", { access: ACCESS.development }));
  fake.refuse(
    "rollback_preview",
    "server.forbidden",
    "deployments is forbidden",
  );
  await opened(fake);
  expect(screen.getByText("Cannot roll back")).toBeDefined();
  expect(screen.getByText(/deployments is forbidden/)).toBeDefined();
  expect(screen.getByText("server.forbidden")).toBeDefined();
  expect(screen.queryByRole("button", { name: "Preview Again" })).toBeNull();
  expect(roll()).toBeNull();
  cleanup();

  const moved = createFake();
  moved.contexts(context("prod-eu", { access: ACCESS.development }));
  moved.refuse(
    "rollback_preview",
    "action.revision-gone",
    "the revision is gone",
  );
  await opened(moved);
  expect(screen.getByText("action.revision-gone")).toBeDefined();
  moved.reply("rollback_preview", ready());
  fireEvent.click(screen.getByRole("button", { name: "Preview Again" }));
  await settle();
  expect(moved.requests("rollback_preview")).toHaveLength(2);
  expect(screen.getByTestId("diff")).toBeDefined();
  expect(roll()).not.toBeNull();
});

test("a paused Deployment's refusal offers Preview Again, which shows the diff once the pause is lifted", async () => {
  const fake = createFake();
  fake.contexts(context("prod-eu", { access: ACCESS.development }));
  fake.refuse("rollback_preview", "action.paused", "the Deployment is paused");
  await opened(fake);
  expect(screen.getByText("action.paused")).toBeDefined();
  expect(roll()).toBeNull();

  fake.reply("rollback_preview", ready());
  fireEvent.click(screen.getByRole("button", { name: "Preview Again" }));
  await settle();
  expect(fake.requests("rollback_preview")).toHaveLength(2);
  expect(screen.getByTestId("diff")).toBeDefined();
  expect(roll()).not.toBeNull();
});

test("in a read-only context the diff works and Roll Back is refused until the unlock, and where a policy file holds the lock it is not offered", async () => {
  await opened(writable(ready(), ACCESS.production));
  expect(screen.getByTestId("diff")).toBeDefined();
  expect(
    screen.getByText(/Roll Back is refused until the context is unlocked/),
  ).toBeDefined();
  expect(roll()).not.toBeNull();
  cleanup();

  await opened(writable(ready(), POLICY_LOCK));
  expect(screen.getByTestId("diff")).toBeDefined();
  expect(screen.getByText(/Roll Back is not offered/)).toBeDefined();
  expect(roll()).toBeNull();
});
