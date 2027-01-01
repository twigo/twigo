import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { Trash2 } from "lucide-react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  IpcError,
  type Blocked,
  type CommandName,
  type ContextAccess,
  type Environment,
  type OperationEvent,
  type Plan,
  type PlanContext,
  type PlanRequest,
} from "@twigo/protocol";
import {
  ACCESS,
  REPORT,
  context,
  unlocked,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { notify, Toaster } from "@twigo/ui";
import { testWorkbench, threeSpaces } from "../fake";
import type { Workbench } from "../services";
import { Field } from "../../test/field";
import { inWorkbench, nameOf, toastWords } from "../testing";
import { WorkbenchView } from "../WorkbenchView";
import { COUNTING_DOWN, UNDOABLE, type Outcome } from "./service";

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const LOOK = { icon: Trash2 };

const TARGETS = [
  {
    gvr: { group: "", version: "v1", resource: "pods" },
    namespaced: true,
    namespace: "default",
    name: "web-1",
  },
];

const REQUEST: PlanRequest = {
  action: "delete",
  space: "dev",
  targets: TARGETS,
};

function plan(friction: Plan["friction"]): Plan {
  return {
    id: 7,
    context: { name: "dev", environment: "development", mode: "read-write" },
    friction,
    question: "Delete pod web-1 in default from dev?",
    confirm: "Delete pod",
    destructive: true,
    consequences: ["Its replica set web-5d4f replaces it."],
    affected: [],
    commandLine: "kubectl --context dev delete pods web-1 -n default",
    doing: "Deleting pod web-1",
  };
}

function bus(planned: Plan | IpcError, events: OperationEvent[]): FakeBackend {
  const fake = threeSpaces();
  if (planned instanceof IpcError) {
    fake.reply("command_plan", () => {
      throw planned;
    });
  } else {
    fake.action(planned, events);
  }
  return fake;
}

async function started(
  planned: Plan | IpcError,
  events: OperationEvent[],
  toaster = false,
  request: PlanRequest = REQUEST,
) {
  const fake = bus(planned, events);
  const workbench = await testWorkbench(fake);
  if (toaster) {
    render(<Toaster />, { wrapper: inWorkbench(workbench) });
  }
  const report = vi.spyOn(workbench, "report");
  const outcome = workbench.operations.run(request, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(0));
  return { workbench, fake, report, outcome };
}

const BUS: readonly CommandName[] = [
  "command_plan",
  "command_cancel",
  "command_execute",
];

const sent = (fake: FakeBackend) =>
  fake.calls.filter(({ command }) => BUS.includes(command));

const commands = (fake: FakeBackend) =>
  sent(fake).map(({ command }) => command);

test("a cancel in the countdown sends nothing, and the countdown's end runs the plan", async () => {
  const cancelled = await started(plan({ kind: "countdown", seconds: 5 }), []);
  const { keys, operations } = cancelled.workbench;
  expect(keys.lookup(null)(COUNTING_DOWN)).toBe(true);
  await act(() => vi.advanceTimersByTimeAsync(4900));
  act(() => {
    operations.cancelCountdown();
  });
  await expect(cancelled.outcome).resolves.toEqual({ state: "cancelled" });
  await act(() => vi.advanceTimersByTimeAsync(5000));
  expect(commands(cancelled.fake)).toEqual(["command_plan", "command_cancel"]);
  expect(keys.lookup(null)(COUNTING_DOWN)).toBe(false);

  const done = await started(plan({ kind: "countdown", seconds: 5 }), [
    {
      state: "running",
      text: "Waiting for pod web-1 to go",
      sending: false,
    },
    { state: "done", text: "Deleted pod web-1", undoUntil: null },
  ]);
  await act(() => vi.advanceTimersByTimeAsync(4900));
  expect(commands(done.fake)).toEqual(["command_plan"]);
  await act(() => vi.advanceTimersByTimeAsync(100));
  expect(done.fake.requests("command_execute")).toEqual([
    { plan: 7, typed: null },
  ]);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(done.outcome).resolves.toEqual({ state: "done" });
  expect(done.workbench.operations.running).toEqual([]);
});

test("a dialog runs the plan with what was typed, and its cancel drops it", async () => {
  const typed = await started(plan({ kind: "typed", text: "dev" }), [
    { state: "done", text: "Deleted pod web-1", undoUntil: null },
  ]);
  const asking = typed.workbench.operations.asking;
  expect(asking?.plan.id).toBe(7);
  act(() => {
    asking?.confirm("dev");
  });
  expect(typed.workbench.operations.asking).toBeUndefined();
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(typed.outcome).resolves.toEqual({ state: "done" });
  expect(typed.fake.requests("command_execute")).toEqual([
    { plan: 7, typed: "dev" },
  ]);

  const dropped = await started(plan({ kind: "confirm" }), []);
  act(() => {
    dropped.workbench.operations.asking?.cancel();
  });
  await expect(dropped.outcome).resolves.toEqual({ state: "cancelled" });
  expect(commands(dropped.fake)).toEqual(["command_plan", "command_cancel"]);
});

test("a dialog's close gives the focus back to what held it, else to the active editor, and leaves a focus that moved meanwhile", async () => {
  const before = document.body.appendChild(document.createElement("button"));
  before.focus();
  const asked = await started(plan({ kind: "confirm" }), []);
  const { workbench } = asked;
  workbench.editors.register({
    kind: "field",
    title: nameOf,
    component: ({ uri }) => <Field uri={uri} />,
  });
  render(<WorkbenchView workbench={workbench} />);
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(document.activeElement).toBe(
    screen.getByRole("button", { name: /^Cancel/ }),
  );
  act(() => {
    workbench.operations.asking?.cancel();
  });
  await act(() => vi.advanceTimersByTimeAsync(0));
  await expect(asked.outcome).resolves.toEqual({ state: "cancelled" });
  expect(document.activeElement).toBe(before);

  act(() => {
    workbench.editors.open("twigo://prod-eu/field/a");
  });
  before.focus();
  asked.fake.reply("command_plan", { ...plan({ kind: "confirm" }), id: 9 });
  const next = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(0));
  before.disabled = true;
  act(() => {
    workbench.operations.asking?.cancel();
  });
  await act(() => vi.advanceTimersByTimeAsync(0));
  await next;
  expect(document.activeElement).toBe(
    screen.getByLabelText("twigo://prod-eu/field/a"),
  );

  before.disabled = false;
  asked.fake.reply("command_plan", { ...plan({ kind: "confirm" }), id: 10 });
  const last = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(0));
  act(() => {
    workbench.operations.asking?.cancel();
  });
  before.focus();
  await act(() => vi.advanceTimersByTimeAsync(0));
  await last;
  expect(document.activeElement).toBe(before);
  before.remove();
});

test.each([
  [false, "Stop waiting"],
  [true, "Stop"],
])(
  "what a run says of itself shows until it ends, and its button says what a stop does (sending: %s)",
  async (sending, label) => {
    const text = "Waiting for namespace payments to go";
    const { workbench, fake } = await started(plan({ kind: "atOnce" }), [
      { state: "running", text, sending },
    ]);
    await act(() => vi.advanceTimersByTimeAsync(20));
    const [wait] = workbench.waits.list;
    expect(wait?.text).toBe(text);
    expect(wait?.action?.label).toBe(label);
    wait?.action?.run();
    expect(fake.requests("command_cancel")).toEqual([7]);
  },
);

function blocked(source: Blocked["source"]): IpcError {
  return new IpcError(
    "policy.blocked",
    "dev is read-only as Production by default, so Twigo did not send delete pods/web-1 in default",
    {
      context: "dev",
      mode: "read-only",
      source,
      class: "write",
      reason: "mode",
      verb: "delete",
      target: "pods/web-1 in default",
    },
  );
}

test("a refused plan runs nothing, and a lock the person may lift offers the unlock", async () => {
  const error = vi.spyOn(notify, "error");
  const refused = blocked({ kind: "environment", environment: "production" });
  const { fake, report, outcome } = await started(refused, []);
  await expect(outcome).resolves.toEqual({
    state: "refused",
  } satisfies Outcome);
  expect(commands(fake)).toEqual(["command_plan"]);
  expect(report).not.toHaveBeenCalled();
  const [message, options] = error.mock.calls[0] ?? [];
  expect(toastWords(message)).toBe(refused.message);
  expect(options?.action?.label).toBe("Unlock for 15 minutes");
});

const said = (text: string) =>
  screen.getAllByRole("alert").find((toast) => toast.textContent.includes(text))
    ?.textContent;

test("a policy file's lock is only said, as nothing in Twigo lifts it, and its toast leads with the space's tile", async () => {
  const error = vi.spyOn(notify, "error");
  const refused = blocked({
    kind: "policyFile",
    file: "/etc/twigo/policy.json",
    pattern: "dev",
  });
  const { workbench, report, outcome } = await started(refused, [], true);
  await expect(outcome).resolves.toEqual({ state: "refused" });
  expect(report).not.toHaveBeenCalled();
  expect(error.mock.calls.map(([, options]) => options?.action)).toEqual(
    error.mock.calls.map(() => undefined),
  );
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(said("dev is read-only")).toMatch(/^DEdev is read-only/);
});

test("a plan that fails for another reason than the gate is failed, not refused, and its toast leads with the space's tile", async () => {
  const gone = new IpcError("bus.not-waiting", "no preview 1 waits to apply");
  const { report, outcome } = await started(gone, [], true);
  await expect(outcome).resolves.toEqual({ state: "failed", done: [] });
  expect(report).not.toHaveBeenCalled();
  expect(said("no preview 1")).toMatch(/^DEno preview 1 waits/);
});

test("a run that fails says so, led by the tile of the space it ran in", async () => {
  const error = {
    code: "action.object-changed" as const,
    kind: "conflict" as const,
    message: "pod web-1 was replaced",
  };
  const { report, outcome } = await started(
    plan({ kind: "atOnce" }),
    [{ state: "failed", error, done: [] }],
    true,
  );
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(outcome).resolves.toEqual({ state: "failed", done: [] });
  expect(report).not.toHaveBeenCalled();
  expect(said("was replaced")).toMatch(/^DEpod web-1 was replaced/);
});

test("a run that ends in an internal error says it in Twigo's words and offers Report…, which opens the report", async () => {
  const error = {
    code: "internal.panic" as const,
    kind: "internal" as const,
    message: "Twigo stopped this run on an internal error",
  };
  const { workbench, fake, outcome } = await started(
    plan({ kind: "atOnce" }),
    [{ state: "failed", error, done: [] }],
    true,
  );
  fake.reply("report_problem", REPORT);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(outcome).resolves.toEqual({ state: "failed", done: [] });
  expect(said("Twigo hit an internal error")).toMatch(
    /^DETwigo hit an internal errorinternal\.panicCopy detailsReport…$/,
  );
  expect(workbench.problemReport.report).toBeUndefined();
  const toast = screen
    .getAllByRole("alert")
    .find((each) => each.textContent.includes("internal error"));
  fireEvent.click(
    within(toast ?? document.body).getByRole("button", { name: "Report…" }),
  );
  await act(() => vi.advanceTimersByTimeAsync(20));
  expect(workbench.problemReport.report).toBeDefined();
});

test("a second countdown of the same object replaces the first, and ⌘Z cancels only outside a text field", async () => {
  const first = await started(plan({ kind: "countdown", seconds: 5 }), []);
  const { workbench, fake } = first;
  const second = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(0));
  await expect(first.outcome).resolves.toEqual({ state: "cancelled" });
  expect(sent(fake).map(({ command, request }) => [command, request])).toEqual([
    ["command_plan", REQUEST],
    ["command_plan", REQUEST],
    ["command_cancel", 7],
  ]);

  /** ⌘Z pressed in `target`, through the window's dispatch as the shell wires it. */
  const undo = (target: Element) => {
    const event = new KeyboardEvent("keydown", {
      code: "KeyZ",
      key: "z",
      metaKey: true,
      cancelable: true,
      bubbles: true,
    });
    let handled = false;
    target.addEventListener(
      "keydown",
      (seen) => {
        handled = workbench.keybindings.dispatch(seen as KeyboardEvent);
      },
      { once: true },
    );
    target.dispatchEvent(event);
    return handled;
  };
  const input = document.createElement("input");
  document.body.append(input);
  expect(undo(input)).toBe(false);
  input.remove();
  expect(undo(document.body)).toBe(true);
  await expect(second).resolves.toEqual({ state: "cancelled" });
  await act(() => vi.advanceTimersByTimeAsync(5000));
  expect(commands(fake)).not.toContain("command_execute");
});

test("a second dialog cancels the first's plan", async () => {
  const first = await started(plan({ kind: "confirm" }), []);
  const second = first.workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(0));
  await expect(first.outcome).resolves.toEqual({ state: "cancelled" });
  expect(first.workbench.operations.asking?.plan.id).toBe(8);
  expect(first.fake.requests("command_cancel")).toEqual([7]);
  act(() => {
    first.workbench.operations.asking?.cancel();
  });
  await expect(second).resolves.toEqual({ state: "cancelled" });
});

test("a countdown that runs out runs its plan, though its toast's dismissal cancels", async () => {
  const { fake, outcome } = await started(
    plan({ kind: "countdown", seconds: 5 }),
    [{ state: "done", text: "Deleted pod web-1", undoUntil: null }],
    true,
  );
  await act(() => vi.advanceTimersByTimeAsync(5000));
  await act(() => vi.advanceTimersByTimeAsync(1000));
  await expect(outcome).resolves.toEqual({ state: "done" });
  expect(commands(fake)).toEqual(["command_plan", "command_execute"]);
});

test("an action's undo is offered in its space while it lasts, and a later action ends it", async () => {
  const until = Date.now() + 30_000;
  const scaled = await started(
    plan({ kind: "atOnce" }),
    [{ state: "done", text: "Scaled deployment web to 5", undoUntil: until }],
    true,
  );
  const { keys, operations } = scaled.workbench;
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(scaled.outcome).resolves.toEqual({ state: "done" });
  expect(keys.lookup(null)(UNDOABLE)).toEqual(["dev"]);
  expect(document.body.textContent).toContain("Scaled deployment web to 5");
  expect(document.body.textContent).toContain("Undo");

  const undone = operations.undo("dev");
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(undone).resolves.toEqual({ state: "done" });
  expect(scaled.fake.requests("command_plan")).toContainEqual({
    action: "undo",
    space: "dev",
  });
  expect(keys.lookup(null)(UNDOABLE)).toEqual([]);
  await expect(operations.undo("dev")).resolves.toEqual({ state: "cancelled" });
});

test("the button of a countdown's toast and of an undo's says the keys of its binding, as the keycap prints them and as aria-keyshortcuts says them", async () => {
  const countdown = vi
    .spyOn(notify, "countdown")
    .mockReturnValue({ dismiss: vi.fn() });
  const undoable = vi
    .spyOn(notify, "undoable")
    .mockReturnValue({ dismiss: vi.fn() });
  const counting = await started(plan({ kind: "countdown", seconds: 5 }), []);
  expect(countdown.mock.calls[0]?.[0].action).toMatchObject({
    label: "Cancel",
    keys: "⌘Z",
    shortcut: "Meta+Z",
  });
  act(() => {
    counting.workbench.operations.cancelCountdown();
  });
  await counting.outcome;

  const done = await started(plan({ kind: "atOnce" }), [
    {
      state: "done",
      text: "Deleted pod web-1",
      undoUntil: Date.now() + 30_000,
    },
  ]);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await done.outcome;
  expect(undoable.mock.calls[0]?.[0].action).toMatchObject({
    label: "Undo",
    keys: "⌘Z",
    shortcut: "Meta+Z",
  });
});

test("an undo nobody takes lasts its 30 s", async () => {
  vi.spyOn(notify, "undoable").mockReturnValue({ dismiss: vi.fn() });
  const until = Date.now() + 30_000;
  const scaled = await started(plan({ kind: "atOnce" }), [
    { state: "done", text: "Scaled deployment web to 5", undoUntil: until },
  ]);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await scaled.outcome;
  const { keys, operations } = scaled.workbench;
  await act(() => vi.advanceTimersByTimeAsync(29_000));
  expect(keys.lookup(null)(UNDOABLE)).toEqual(["dev"]);
  await act(() => vi.advanceTimersByTimeAsync(1_000));
  expect(keys.lookup(null)(UNDOABLE)).toEqual([]);
  await expect(operations.undo("dev")).resolves.toEqual({ state: "cancelled" });
});

test("an action without an undo ends the one before it in its space", async () => {
  const events: OperationEvent[] = [
    {
      state: "done",
      text: "Scaled deployment web to 5",
      undoUntil: Date.now() + 30_000,
    },
  ];
  const workbench = await testWorkbench(bus(plan({ kind: "atOnce" }), events));
  const scaled = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await scaled;
  expect(workbench.keys.lookup(null)(UNDOABLE)).toEqual(["dev"]);

  events.splice(0, events.length, {
    state: "done",
    text: "Restarted deployment web",
    undoUntil: null,
  });
  const restarted = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await restarted;
  expect(workbench.keys.lookup(null)(UNDOABLE)).toEqual([]);
});

test("an undo's toast goes when it ends, and a refused run leaves it", async () => {
  const dismiss = vi.fn();
  vi.spyOn(notify, "undoable").mockReturnValue({ dismiss });
  const events: OperationEvent[] = [
    {
      state: "done",
      text: "Scaled deployment web to 5",
      undoUntil: Date.now() + 30_000,
    },
  ];
  const fake = bus(plan({ kind: "atOnce" }), events);
  const workbench = await testWorkbench(fake);
  const scaled = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await scaled;

  fake.refuse("command_execute", "action.mode-changed", "dev is guarded now");
  const refused = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(refused).resolves.toEqual({ state: "failed", done: [] });
  expect(workbench.keys.lookup(null)(UNDOABLE)).toEqual(["dev"]);
  expect(dismiss).not.toHaveBeenCalled();

  await act(() => vi.advanceTimersByTimeAsync(30_000));
  expect(dismiss).toHaveBeenCalledOnce();
  expect(workbench.keys.lookup(null)(UNDOABLE)).toEqual([]);
});

test("a second ⌘Z while the undo goes does nothing", async () => {
  vi.spyOn(notify, "undoable").mockReturnValue({ dismiss: vi.fn() });
  const until = Date.now() + 30_000;
  const scaled = await started(plan({ kind: "atOnce" }), [
    { state: "done", text: "Scaled deployment web to 5", undoUntil: until },
  ]);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await scaled.outcome;
  const { operations, keys } = scaled.workbench;
  scaled.fake.hold("command_plan");
  void operations.undo("dev");
  await expect(operations.undo("dev")).resolves.toEqual({
    state: "cancelled",
  });
  expect(scaled.fake.requests("command_plan")).toHaveLength(2);
  expect(keys.lookup(null)(UNDOABLE)).toEqual(["dev"]);
});

test("⌘Z cancels a countdown before it undoes, and undoes in a list otherwise", async () => {
  const workbench = await testWorkbench();
  const execute = vi
    .spyOn(workbench.commands, "execute")
    .mockResolvedValue(true);
  workbench.keys.set("listFocus", true);
  workbench.keys.set("space.id", "dev");
  workbench.keys.set(UNDOABLE, ["dev"]);
  const press = () =>
    workbench.keybindings.dispatch(
      new KeyboardEvent("keydown", { code: "KeyZ", metaKey: true }),
    );
  press();
  expect(execute).toHaveBeenLastCalledWith(
    "workbench.action.undo",
    expect.any(Function),
    undefined,
  );
  workbench.keys.set(COUNTING_DOWN, true);
  press();
  expect(execute).toHaveBeenLastCalledWith(
    "workbench.action.cancelCountdown",
    expect.any(Function),
    undefined,
  );
});

test("the last action is the one that started last, whichever ends first", async () => {
  const offered = vi
    .spyOn(notify, "undoable")
    .mockReturnValue({ dismiss: vi.fn() });
  const until = Date.now() + 30_000;
  const done = (text: string) => ({
    state: "done" as const,
    text,
    undoUntil: until,
  });
  const fake = bus(plan({ kind: "atOnce" }), []);
  const workbench = await testWorkbench(fake);
  const first = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(1));
  const second = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(1));
  act(() => {
    fake
      .stream("command_execute", ({ plan }) => plan === 8)
      .push(done("Cordoned node n"));
  });
  await act(() => vi.advanceTimersByTimeAsync(1));
  act(() => {
    fake
      .stream("command_execute", ({ plan }) => plan === 7)
      .push(done("Scaled deployment web to 5"));
  });
  await Promise.all([first, second]);
  expect(offered.mock.calls.map(([props]) => props.message)).toEqual([
    "Cordoned node n",
  ]);
  expect(workbench.keys.lookup(null)(UNDOABLE)).toEqual(["dev"]);
});

test("an undo Rust refused leaves the undo to try again", async () => {
  vi.spyOn(notify, "undoable").mockReturnValue({ dismiss: vi.fn() });
  const until = Date.now() + 30_000;
  const scaled = await started(plan({ kind: "atOnce" }), [
    { state: "done", text: "Scaled deployment web to 5", undoUntil: until },
  ]);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await scaled.outcome;
  const { operations, keys } = scaled.workbench;
  scaled.fake.refuse(
    "command_plan",
    "action.mode-changed",
    "prod-eu is read-only now",
  );
  await expect(operations.undo("dev")).resolves.toEqual({
    state: "failed",
    done: [],
  });
  expect(keys.lookup(null)(UNDOABLE)).toEqual(["dev"]);
});

test("an undo's button takes something away only when its plan says so, and a cancel keeps the undo", async () => {
  vi.spyOn(notify, "undoable").mockReturnValue({ dismiss: vi.fn() });
  const until = Date.now() + 30_000;
  const scaled = await started(plan({ kind: "atOnce" }), [
    { state: "done", text: "Scaled deployment web to 2", undoUntil: until },
  ]);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await scaled.outcome;
  const { workbench } = scaled;
  render(<WorkbenchView workbench={workbench} />);
  const button = () => screen.getByRole("button", { name: /^Undo/ });
  for (const destructive of [true, false]) {
    scaled.fake.reply("command_plan", {
      ...plan({ kind: "confirm" }),
      id: destructive ? 9 : 10,
      confirm: "Undo",
      destructive,
    });
    const undone = workbench.operations.undo("dev");
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(button().className.includes("bg-destructive")).toBe(destructive);
    act(() => {
      workbench.operations.asking?.cancel();
    });
    await expect(undone).resolves.toEqual({ state: "cancelled" });
    expect(workbench.keys.lookup(null)(UNDOABLE)).toEqual(["dev"]);
  }
});

test("an undo's dialog closes when the undo ends", async () => {
  vi.spyOn(notify, "undoable").mockReturnValue({ dismiss: vi.fn() });
  const until = Date.now() + 30_000;
  const scaled = await started(plan({ kind: "atOnce" }), [
    { state: "done", text: "Scaled deployment web to 2", undoUntil: until },
  ]);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await scaled.outcome;
  const { operations } = scaled.workbench;
  scaled.fake.reply("command_plan", { ...plan({ kind: "confirm" }), id: 9 });
  const undone = operations.undo("dev");
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(operations.asking?.plan.id).toBe(9);
  await act(() => vi.advanceTimersByTimeAsync(30_000));
  expect(operations.asking).toBeUndefined();
  await expect(undone).resolves.toEqual({ state: "cancelled" });
});

test("an undo whose plan comes back after the undo ended asks nothing", async () => {
  vi.spyOn(notify, "undoable").mockReturnValue({ dismiss: vi.fn() });
  const until = Date.now() + 30_000;
  const scaled = await started(plan({ kind: "atOnce" }), [
    { state: "done", text: "Scaled deployment web to 2", undoUntil: until },
  ]);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await scaled.outcome;
  const { operations } = scaled.workbench;
  const planning = scaled.fake.hold("command_plan");
  const undone = operations.undo("dev");
  await act(() => vi.advanceTimersByTimeAsync(30_000));
  planning.release({ ...plan({ kind: "confirm" }), id: 9 });
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(operations.asking).toBeUndefined();
  await expect(undone).resolves.toEqual({ state: "cancelled" });
  expect(scaled.fake.requests("command_cancel")).toContain(9);
});

test("a done run whose undo is not offered still says so", async () => {
  const success = vi.spyOn(notify, "success");
  vi.spyOn(notify, "undoable").mockReturnValue({ dismiss: vi.fn() });
  const until = Date.now() + 30_000;
  const scaled = await started(plan({ kind: "atOnce" }), [
    { state: "done", text: "Scaled deployment web to 5", undoUntil: until },
  ]);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await scaled.outcome;
  expect(success).not.toHaveBeenCalled();
  const undone = scaled.workbench.operations.undo("dev");
  await act(() => vi.advanceTimersByTimeAsync(20));
  await undone;
  expect(success).toHaveBeenCalledWith(
    "Scaled deployment web to 5",
    expect.anything(),
  );
});

const SHELL: PlanRequest = {
  action: "shell",
  target: {
    space: "dev",
    namespace: "default",
    pod: "web-1",
    container: "app",
  },
  kind: "shell",
};

test("a shell's session ends its run as the outcome, with no toast, and leaves the space's undo standing", async () => {
  vi.spyOn(notify, "undoable").mockReturnValue({ dismiss: vi.fn() });
  const success = vi.spyOn(notify, "success");
  const events: OperationEvent[] = [
    {
      state: "done",
      text: "Scaled deployment web to 5",
      undoUntil: Date.now() + 30_000,
    },
  ];
  const fake = bus(plan({ kind: "atOnce" }), events);
  const workbench = await testWorkbench(fake);
  const scaled = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await scaled;
  expect(workbench.keys.lookup(null)(UNDOABLE)).toEqual(["dev"]);

  events.splice(0, events.length, {
    state: "session",
    id: 41,
    tty: false,
    stdin: false,
    debug: null,
  });
  const opened = workbench.operations.run(SHELL, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(opened).resolves.toEqual({
    state: "session",
    id: 41,
    tty: false,
    stdin: false,
    debug: null,
  });
  expect(commands(fake).slice(-2)).toEqual(["command_plan", "command_execute"]);
  expect(fake.requests("command_plan")).toEqual([REQUEST, SHELL]);
  expect(success).not.toHaveBeenCalled();
  expect(workbench.keys.lookup(null)(UNDOABLE)).toEqual(["dev"]);
});

test("a cancelled shell opens no session", async () => {
  const fake = bus(plan({ kind: "confirm" }), [
    { state: "session", id: 41, tty: false, stdin: false, debug: null },
  ]);
  const workbench = await testWorkbench(fake);
  const cancelled = workbench.operations.run(SHELL, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(0));
  act(() => {
    workbench.operations.asking?.cancel();
  });
  await expect(cancelled).resolves.toEqual({ state: "cancelled" });
  await act(() => vi.advanceTimersByTimeAsync(50));
  expect(commands(fake)).toEqual(["command_plan", "command_cancel"]);
});

const told = (text: string) =>
  screen
    .getAllByRole("status")
    .find((toast) => toast.textContent.includes(text))?.textContent;

test("a countdown's toast leads with the tile of the context's space, and keeps it when the person goes to another space", async () => {
  const counting = await started(
    plan({ kind: "countdown", seconds: 5 }),
    [],
    true,
  );
  const { workbench } = counting;
  expect(workbench.spaces.active?.id).toBe("prod-eu");
  expect(told("dev · sends in")).toMatch(/^DEDeleting pod/);

  act(() => {
    workbench.spaces.select("staging");
  });
  expect(told("dev · sends in")).toMatch(/^DEDeleting pod/);
  act(() => {
    workbench.operations.cancelCountdown();
  });
  await expect(counting.outcome).resolves.toEqual({ state: "cancelled" });
});

test("a confirmation's dialog leads with the tile of the context's space, and keeps it when the person goes to another space", async () => {
  const asked = await started(plan({ kind: "confirm" }), []);
  render(<WorkbenchView workbench={asked.workbench} />);
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(within(screen.getByRole("dialog")).getByText("DE")).toBeTruthy();

  act(() => {
    asked.workbench.spaces.select("staging");
  });
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toMatch(/^DEDevelopmentdev/);
  act(() => {
    asked.workbench.operations.asking?.cancel();
  });
  await expect(asked.outcome).resolves.toEqual({ state: "cancelled" });
});

const REVEAL: PlanRequest = { action: "reveal", object: 3, key: "token" };

const QA: PlanContext = { name: "qa", environment: null, mode: "read-write" };

test("a toast leads with the tile of the space the request is for, whatever context its plan names", async () => {
  const lone = {
    ...plan({ kind: "countdown", seconds: 5 }),
    context: QA,
  };
  const counting = await started(lone, [], true);
  expect(told("qa · sends in")).toMatch(/^DEDeleting pod/);
  act(() => {
    counting.workbench.operations.cancelCountdown();
  });
  await counting.outcome;
});

test("a request that names no space, a Reveal, has its context stand for one, and a context no space stands for has no tile", async () => {
  const revealing = await started(
    plan({ kind: "countdown", seconds: 5 }),
    [],
    true,
    REVEAL,
  );
  expect(told("dev · sends in")).toMatch(/^DEDeleting pod/);
  act(() => {
    revealing.workbench.operations.cancelCountdown();
  });
  await revealing.outcome;
  cleanup();

  const lone = {
    ...plan({ kind: "countdown", seconds: 5 }),
    context: QA,
  };
  const counting = await started(lone, [], true, REVEAL);
  expect(told("qa · sends in")).toMatch(/^Deleting pod/);
  act(() => {
    counting.workbench.operations.cancelCountdown();
  });
  await counting.outcome;
});

test("a refusal the workbench reports, as a failed command's is, leads with the tile of its context's space, and the app's own failure has none", async () => {
  const workbench = await testWorkbench(threeSpaces());
  render(<Toaster />, { wrapper: inWorkbench(workbench) });
  act(() => {
    workbench.report(
      blocked({
        kind: "policyFile",
        file: "/etc/twigo/policy.json",
        pattern: "dev",
      }),
      "Restart",
    );
    workbench.report(new Error("the clipboard is not available"));
  });
  await act(() => vi.advanceTimersByTimeAsync(0));
  expect(said("Restart:")).toMatch(/^DERestart: dev is read-only/);
  expect(said("clipboard")).toMatch(/^the clipboard/);
});

test("a run that ends says so led by the tile of the space it was asked for, whatever context its plan names, as done and as stopped", async () => {
  const lone = {
    ...plan({ kind: "atOnce" }),
    context: QA,
  };
  const done = await started(
    lone,
    [{ state: "done", text: "Deleted pod web-1", undoUntil: null }],
    true,
  );
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(done.outcome).resolves.toEqual({ state: "done" });
  expect(told("Deleted pod web-1")).toMatch(/^DEDeleted pod web-1/);
  cleanup();

  const stopped = await started(
    lone,
    [
      {
        state: "stopped",
        text: "Stopped waiting for pod web-1",
        done: TARGETS,
      },
    ],
    true,
  );
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(stopped.outcome).resolves.toEqual({
    state: "stopped",
    done: TARGETS,
  });
  expect(told("Stopped waiting")).toMatch(/^DEStopped waiting for pod web-1/);
});

test("a run says how it ended led by its space's tile though the space was closed meanwhile", async () => {
  const run = await started(plan({ kind: "atOnce" }), [], true);
  await act(() => run.workbench.spaces.close("dev"));
  run.fake
    .stream("command_execute")
    .push({ state: "done", text: "Deleted pod web-1", undoUntil: null });
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(run.outcome).resolves.toEqual({ state: "done" });
  expect(told("Deleted pod web-1")).toMatch(/^DEDeleted pod web-1/);
});

test("a run that Rust refuses to start fails, led by the tile of the space it was asked for", async () => {
  const fake = bus(plan({ kind: "atOnce" }), []);
  fake.refuse("command_execute", "bus.not-waiting", "no plan 7 waits to run");
  const workbench = await testWorkbench(fake);
  render(<Toaster />, { wrapper: inWorkbench(workbench) });
  const report = vi.spyOn(workbench, "report");
  const outcome = workbench.operations.run(REQUEST, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(20));
  await expect(outcome).resolves.toEqual({ state: "failed", done: [] });
  expect(report).not.toHaveBeenCalled();
  expect(said("no plan 7")).toMatch(/^DEno plan 7 waits/);
});

const CORDON: PlanRequest = {
  action: "cordon",
  space: "qa",
  node: "qa-node-1",
  unschedulable: true,
};

function refusal(
  context: string,
  over: Partial<Blocked> = {},
  message = `${context} refused the command`,
): IpcError {
  return new IpcError("policy.blocked", message, {
    context,
    mode: "guarded",
    source: { kind: "unmarked" },
    class: "write",
    reason: "unmarked",
    verb: "patch",
    target: "nodes/qa-node-1",
    ...over,
  });
}

function typed(text: string, over: Partial<Plan> = {}): Plan {
  return { ...plan({ kind: "typed", text }), ...over };
}

const MARKED: Partial<
  Record<Environment, { access: ContextAccess; answer: Plan | IpcError }>
> = {
  production: {
    access: ACCESS.production,
    answer: refusal("qa", {
      mode: "read-only",
      source: ACCESS.production.source,
      reason: "mode",
    }),
  },
  staging: { access: ACCESS.staging, answer: typed("qa", { id: 3 }) },
};

function markable(): FakeBackend {
  const fake = threeSpaces();
  let marked: (typeof MARKED)[Environment];
  fake.reply("command_plan", (request) => {
    if (request.action === "setEnvironment") {
      marked = request.environment ? MARKED[request.environment] : undefined;
      if (!marked) {
        throw new Error(`no marking as ${String(request.environment)}`);
      }
      return { ...plan({ kind: "atOnce" }), id: 2, context: null };
    }
    if (!marked) throw refusal("qa");
    if (marked.answer instanceof IpcError) throw marked.answer;
    return marked.answer;
  });
  fake.reply("command_execute", (request, stream) => {
    if (request.plan === 2 && marked) {
      fake.contexts(context("qa", { access: marked.access }));
    }
    stream.push({ state: "done", text: "Done", undoUntil: null });
    return null;
  });
  return fake;
}

async function inProtection(fake: FakeBackend = markable()) {
  const workbench = await testWorkbench(fake);
  return { workbench, fake };
}

test("a command that meets a context nobody marked asks what it is, marks it as the person answers, and plans the command again", async () => {
  const { workbench, fake } = await inProtection();
  const outcome = workbench.operations.run(CORDON, LOOK);
  await vi.waitFor(() => {
    expect(workbench.operations.marking?.context).toBe("qa");
  });
  expect(workbench.operations.asking).toBeUndefined();
  act(() => {
    workbench.operations.marking?.choose("staging");
  });
  await vi.waitFor(() => {
    expect(workbench.operations.asking?.plan.friction).toEqual({
      kind: "typed",
      text: "qa",
    });
  });
  expect(workbench.catalog.find("qa")?.access).toMatchObject({
    mode: "guarded",
    environment: "staging",
  });
  act(() => {
    workbench.operations.asking?.confirm("qa");
  });
  await expect(outcome).resolves.toEqual({ state: "done" });
  const planned = fake.requests("command_plan");
  expect(planned.map((request) => request.action)).toEqual([
    "cordon",
    "setEnvironment",
    "cordon",
  ]);
  expect(planned[1]).toEqual({
    action: "setEnvironment",
    context: "qa",
    environment: "staging",
  });
});

async function answerQuestion(
  workbench: Workbench,
  environment: Environment | undefined,
) {
  await vi.waitFor(() => {
    expect(workbench.operations.marking).toBeDefined();
  });
  await act(async () => {
    if (environment === undefined) workbench.operations.marking?.cancel();
    else workbench.operations.marking?.choose(environment);
    await Promise.resolve();
  });
}

test("the question what a context is stays open for the asks of processes until the command opens its own confirmation", async () => {
  const { workbench } = await inProtection();
  const gap: boolean[] = [];
  let opened = false;
  workbench.operations.changes.subscribe(() => {
    opened ||= workbench.operations.asking !== undefined;
    if (!opened) gap.push(workbench.operations.confirming);
  });
  const outcome = workbench.operations.run(CORDON, LOOK);
  await answerQuestion(workbench, "staging");
  await vi.waitFor(() => {
    expect(workbench.operations.asking).toBeDefined();
  });
  expect(gap.length).toBeGreaterThan(0);
  expect(gap).not.toContain(false);
  expect(workbench.operations.confirming).toBe(true);

  act(() => {
    workbench.operations.asking?.confirm("qa");
  });
  await expect(outcome).resolves.toEqual({ state: "done" });
  expect(workbench.operations.confirming).toBe(false);
});

test("the question what a context is stops counting as open when its command ends without a confirmation of its own", async () => {
  const production = (await inProtection()).workbench;
  const refused = production.operations.run(CORDON, LOOK);
  await answerQuestion(production, "production");
  await expect(refused).resolves.toEqual({ state: "refused" });
  expect(production.operations.confirming).toBe(false);

  const way = (await inProtection()).workbench;
  const cancelled = way.operations.run(CORDON, LOOK);
  await answerQuestion(way, undefined);
  await expect(cancelled).resolves.toEqual({ state: "cancelled" });
  expect(way.operations.confirming).toBe(false);
});

test("a change that lowers protection asks for the context's name, and a wrong name changes nothing", async () => {
  const error = vi.spyOn(notify, "error");
  const fake = threeSpaces();
  fake.action(
    typed("prod-eu", { confirm: "Make read-write", commandLine: null }),
    { refuse: "confirm.name-mismatch", message: "type prod-eu to confirm" },
  );
  const { workbench } = await inProtection(fake);
  const outcome = workbench.operations.run(
    { action: "setMode", context: "prod-eu", mode: "read-write" },
    LOOK,
  );
  await vi.waitFor(() => {
    expect(workbench.operations.asking).toBeDefined();
  });
  act(() => {
    workbench.operations.asking?.confirm("prod-e");
  });
  await expect(outcome).resolves.toEqual({ state: "failed", done: [] });
  expect(fake.requests("command_execute")).toEqual([
    { plan: 7, typed: "prod-e" },
  ]);
  expect(toastWords(error.mock.calls[0]?.[0])).toBe("type prod-eu to confirm");
  expect(workbench.catalog.find("prod-eu")?.access.mode).toBe("read-only");
});

test("the unlock a refusal offers asks in a dialog, and runs once it is confirmed", async () => {
  const error = vi.spyOn(notify, "error");
  const fake = threeSpaces();
  fake.reply("command_plan", (request) => {
    if (request.action === "unlock") return plan({ kind: "confirm" });
    throw refusal("prod-eu", {
      mode: "read-only",
      source: { kind: "environment", environment: "production" },
      reason: "mode",
      verb: "delete",
      target: "pods/web-1 in default",
    });
  });
  fake.reply("command_execute", (_request, stream) => {
    fake.contexts(
      context("prod-eu", {
        color: "red",
        access: unlocked(Date.now() + 15 * 60_000),
      }),
    );
    stream.push({ state: "done", text: "Unlocked", undoUntil: null });
    return null;
  });
  const { workbench } = await inProtection(fake);
  await workbench.operations.run(
    {
      action: "delete",
      space: "prod-eu",
      targets: REQUEST.targets,
    },
    LOOK,
  );
  const action = error.mock.calls[0]?.[1]?.action;
  expect(action?.label).toBe("Unlock for 15 minutes");
  action?.run();
  await vi.waitFor(() => {
    expect(workbench.operations.asking?.plan.friction).toEqual({
      kind: "confirm",
    });
  });
  expect(workbench.catalog.find("prod-eu")?.access.unlockedUntil).toBeNull();
  expect(fake.requests("command_plan")[1]).toEqual({
    action: "unlock",
    context: "prod-eu",
  });
  act(() => {
    workbench.operations.asking?.confirm(undefined);
  });
  await vi.waitFor(() => {
    expect(
      workbench.catalog.find("prod-eu")?.access.unlockedUntil,
    ).not.toBeNull();
  });
});

test("starting over asks for protection.json typed in a dialog that names no context, and says what it did", async () => {
  const success = vi.spyOn(notify, "success");
  const fake = threeSpaces();
  fake.action(
    typed("protection.json", {
      context: null,
      question: "Start over without the modes and types you set?",
      confirm: "Start Over",
      destructive: false,
      consequences: [
        "It moves ~/.config/twigo/protection.json, which cannot be read (expected value at line 1 column 3), to ~/.config/twigo/protection.json.unreadable, in place of any file there.",
      ],
      commandLine: null,
      doing: "Starting over",
    }),
    [
      {
        state: "done",
        text: "Started over without the modes and types you set",
        undoUntil: null,
      },
    ],
  );
  const { workbench } = await inProtection(fake);
  render(<WorkbenchView workbench={workbench} />);
  const outcome = workbench.operations.run({ action: "startOver" }, LOOK);
  await act(() => vi.advanceTimersByTimeAsync(0));
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toMatch(/^Start over without/);
  expect(dialog.textContent).toContain("protection.json.unreadable");
  const field = screen.getByLabelText("Type protection.json to confirm");
  const button = screen.getByRole("button", { name: "Start Over" });
  fireEvent.change(field, { target: { value: "prod-eu" } });
  expect(button).toHaveProperty("disabled", true);
  fireEvent.change(field, { target: { value: "protection.json" } });
  expect(button).toHaveProperty("disabled", false);
  fireEvent.click(button);
  await expect(outcome).resolves.toEqual({ state: "done" });
  expect(fake.requests("command_execute")).toEqual([
    { plan: 7, typed: "protection.json" },
  ]);
  expect(success.mock.calls[0]?.[0]).toBe(
    "Started over without the modes and types you set",
  );
});
