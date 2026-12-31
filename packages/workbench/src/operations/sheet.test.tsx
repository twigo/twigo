import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { RefreshCw } from "lucide-react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  IpcError,
  type ActionForm,
  type Blocked,
  type FormField,
  type FormInput,
  type LineMark,
  type Plan,
} from "@twigo/protocol";
import { ACCESS, context, type FakeBackend } from "@twigo/protocol/testing";
import { testWorkbench, threeSpaces } from "../fake";
import { inWorkbench } from "../testing";
import { ConfirmHost } from "./ConfirmHost";
import { TYPING_PAUSE_MS } from "./sheet";

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const GVR = { group: "example.com", version: "v1", resource: "widgets" };

const target = (name: string) => ({
  gvr: GVR,
  namespaced: true,
  namespace: "shop",
  name,
});

const ASKED = {
  space: "dev",
  targets: [target("web")],
  extension: "widgets",
  name: "sync",
};

function input(
  name: string,
  title: string,
  field: FormField,
  rest: Partial<FormInput> = {},
): FormInput {
  return { name, title, required: false, field, problem: null, ...rest };
}

const REVISION = input("revision", "Revision", { kind: "text", value: "HEAD" });
const PRUNE = input("prune", "Prune", { kind: "flag", value: false });
const SCOPE = input("scope", "Objects", {
  kind: "choice",
  value: "all",
  options: [
    { value: "all", text: "All", detail: null },
    { value: "some", text: "Choose", detail: null },
  ],
});

const form = (
  inputs: FormInput[],
  rest: Partial<ActionForm> = {},
): ActionForm => ({
  question: "Sync: widget web in shop on dev",
  refused: null,
  inputs,
  faults: [],
  ready: true,
  ...rest,
});

function change(name: string, lines: [LineMark, string][]) {
  return {
    object: {
      group: GVR.group,
      version: GVR.version,
      kind: "Widget",
      namespace: "shop",
      name,
    },
    creates: false,
    lines: lines.map(([mark, text]) => ({ mark, text })),
  };
}

function planned(id: number, line: string, rest: Partial<Plan> = {}): Plan {
  return {
    id,
    context: { name: "dev", environment: "development", mode: "read-write" },
    friction: { kind: "confirm" },
    question: "Sync: widget web in shop on dev",
    confirm: "Sync",
    destructive: false,
    consequences: [],
    affected: [],
    commandLine: null,
    doing: "Sync: widget web",
    dryRun: { changes: [change("web", [["added", line]])], warnings: [] },
    ...rest,
  };
}

function asked<C extends "extension_action_form" | "command_plan">(
  fake: FakeBackend,
  command: C,
) {
  type Answer = C extends "command_plan" ? Plan : ActionForm;
  const calls: {
    request: unknown;
    answer: (value: Answer) => void;
    fail: (error: IpcError) => void;
  }[] = [];
  fake.reply(
    command,
    ((request: unknown) =>
      new Promise((answer, fail) => {
        calls.push({ request, answer, fail });
      })) as never,
  );
  const nth = (at: number) => {
    const call = calls[at];
    if (!call) throw new Error(`${command} was not asked ${String(at + 1)}`);
    return call;
  };
  return {
    get count() {
      return calls.length;
    },
    request: (at: number) => nth(at).request,
    answer: (at: number, value: Answer) =>
      act(async () => {
        nth(at).answer(value);
        await vi.advanceTimersByTimeAsync(0);
      }),
    fail: (at: number, error: IpcError) =>
      act(async () => {
        nth(at).fail(error);
        await vi.advanceTimersByTimeAsync(0);
      }),
  };
}

const settle = () => act(() => vi.advanceTimersByTimeAsync(0));
const pause = () => act(() => vi.advanceTimersByTimeAsync(TYPING_PAUSE_MS));

async function opened({
  asks = true,
  inputs = {},
  targets = [target("web")],
}: {
  asks?: boolean;
  inputs?: Record<string, unknown>;
  targets?: ReturnType<typeof target>[];
} = {}) {
  const fake = threeSpaces();
  const forms = asked(fake, "extension_action_form");
  const plans = asked(fake, "command_plan");
  fake.reply("command_cancel", null);
  fake.reply("command_execute", (_, stream) => {
    stream.push({ state: "done", text: "Synced", undoUntil: null });
    return null;
  });
  const workbench = await testWorkbench(fake);
  render(<ConfirmHost />, { wrapper: inWorkbench(workbench) });
  const outcome = act(async () => {
    const running = workbench.operations.act(
      { ...ASKED, targets },
      { title: "Sync", asks, icon: RefreshCw },
      inputs,
    );
    await vi.advanceTimersByTimeAsync(0);
    return { running };
  });
  const { running } = await outcome;
  return { workbench, fake, forms, plans, outcome: running };
}

const confirm = () => screen.getByRole("button", { name: "Sync" });
const dialog = () => screen.getByRole("dialog");
const cancelled = (fake: FakeBackend) => fake.requests("command_cancel");
const executed = (fake: FakeBackend) => fake.requests("command_execute");
const lines = () =>
  [...dialog().querySelectorAll("[data-mark]")].map((line) => line.textContent);

function write(label: string, value: string) {
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
}

test("the dialog opens with the title before any answer, and draws that it waits only where the answer takes long", async () => {
  const { forms } = await opened();
  expect(within(dialog()).getByRole("heading").textContent).toBe("Sync");
  expect(confirm()).toHaveProperty("disabled", true);
  expect(screen.queryByRole("status")).toBeNull();
  await act(() => vi.advanceTimersByTimeAsync(400));
  expect(screen.getByRole("status").getAttribute("aria-label")).toBe(
    "Asking what it would write",
  );
  expect(forms.request(0)).toEqual({ ...ASKED, inputs: {} });
});

test("the dialog is as wide before its form comes as with it, and keeps the form's place", async () => {
  for (const asks of [true, false]) {
    const { forms, plans } = await opened({ asks });
    const drawn = () => [
      dialog().className.includes("max-w-[760px]"),
      dialog().querySelector('[class*="1.1fr"]') !== null,
    ];
    expect(drawn()).toEqual([asks, asks]);
    await forms.answer(0, form(asks ? [REVISION] : []));
    await plans.answer(0, planned(1, "revision: HEAD"));
    expect(drawn()).toEqual([asks, asks]);
    cleanup();
  }
});

test("the plan is asked once the form is ready, and confirming it runs that plan alone", async () => {
  const { fake, forms, plans, outcome } = await opened();
  expect(plans.count).toBe(0);
  await forms.answer(0, form([REVISION]));
  expect(screen.getByLabelText("Revision")).toHaveProperty("value", "HEAD");
  expect(plans.request(0)).toEqual({
    action: "extension",
    ...ASKED,
    inputs: {},
  });
  await plans.answer(0, planned(1, "revision: HEAD"));
  expect(lines()).toEqual(["+ revision: HEAD"]);
  expect(confirm()).toHaveProperty("disabled", false);
  fireEvent.click(confirm());
  await expect(outcome).resolves.toEqual({ state: "done" });
  expect(executed(fake)).toEqual([{ plan: 1, typed: null }]);
  expect(cancelled(fake)).toEqual([]);
});

test("while the values on screen have no plan yet the old lines stay dimmed and nothing confirms them, whatever order the answers come in", async () => {
  const { fake, forms, plans } = await opened();
  await forms.answer(0, form([REVISION]));
  await plans.answer(0, planned(1, "revision: HEAD"));

  write("Revision", "v1");
  expect(confirm()).toHaveProperty("disabled", true);
  expect(cancelled(fake)).toEqual([1]);
  expect(forms.count).toBe(1);
  await pause();
  write("Revision", "v2");
  await pause();
  expect(forms.count).toBe(3);
  expect(forms.request(2)).toEqual({ ...ASKED, inputs: { revision: "v2" } });

  await forms.answer(2, form([REVISION]));
  await forms.answer(1, form([REVISION]));
  expect(plans.count).toBe(2);
  expect(lines()).toEqual(["+ revision: HEAD"]);
  expect(dialog().querySelector("[aria-busy='true']")).not.toBeNull();
  const question = within(dialog()).getByRole("heading", { level: 2 });
  expect(question.className).toContain("opacity-50");
  fireEvent.submit(dialog().querySelector("form") ?? dialog());
  fireEvent.click(confirm());
  expect(executed(fake)).toEqual([]);

  await plans.answer(1, planned(3, "revision: v2"));
  expect(lines()).toEqual(["+ revision: v2"]);
  expect(question.className).not.toContain("opacity-50");
  expect(confirm()).toHaveProperty("disabled", false);
});

test("a plan that comes after a newer change is cancelled, and never shown", async () => {
  const { fake, forms, plans } = await opened();
  await forms.answer(0, form([PRUNE]));
  fireEvent.click(screen.getByRole("checkbox", { name: "Prune" }));
  await forms.answer(1, form([PRUNE]));
  expect(plans.count).toBe(2);

  await plans.answer(1, planned(2, "prune: true"));
  await plans.answer(0, planned(1, "prune: false"));
  expect(lines()).toEqual(["+ prune: true"]);
  expect(cancelled(fake)).toEqual([1]);

  fireEvent.click(confirm());
  await settle();
  expect(executed(fake)).toEqual([{ plan: 2, typed: null }]);
});

test("a refusal that comes after a newer change leaves the newer plan on screen", async () => {
  const { forms, plans } = await opened();
  await forms.answer(0, form([PRUNE]));
  fireEvent.click(screen.getByRole("checkbox", { name: "Prune" }));
  await forms.answer(1, form([PRUNE]));
  await plans.answer(1, planned(2, "prune: true"));
  await plans.fail(0, new IpcError("server.unavailable", "no route"));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(lines()).toEqual(["+ prune: true"]);
  expect(confirm()).toHaveProperty("disabled", false);
});

test("an earlier plan that answers first neither shows nor enables", async () => {
  const { fake, forms, plans } = await opened();
  await forms.answer(0, form([PRUNE]));
  fireEvent.click(screen.getByRole("checkbox", { name: "Prune" }));
  await forms.answer(1, form([PRUNE]));
  await plans.answer(0, planned(1, "prune: false"));
  expect(lines()).toEqual([]);
  expect(confirm()).toHaveProperty("disabled", true);
  expect(cancelled(fake)).toEqual([1]);
});

test("an input that another brings is asked with it, and only what the person touched is sent", async () => {
  const which = (value: unknown[]) =>
    input(
      "objects",
      "Which",
      {
        kind: "choices",
        value,
        options: [
          { value: { name: "api" }, text: "api", detail: "Deployment" },
          { value: { name: "cache" }, text: "cache", detail: "Service" },
        ],
      },
      { required: true },
    );
  const { forms, plans } = await opened();
  await forms.answer(0, form([REVISION, SCOPE]));
  await plans.answer(0, planned(1, "scope: all"));
  expect(screen.queryByRole("group", { name: /Which/ })).toBeNull();

  fireEvent.click(screen.getByRole("button", { name: "Choose" }));
  expect(forms.request(1)).toEqual({ ...ASKED, inputs: { scope: "some" } });
  await forms.answer(1, form([REVISION, SCOPE, which([])], { ready: false }));
  expect(plans.count).toBe(1);
  expect(lines()).toEqual([]);
  expect(confirm()).toHaveProperty("disabled", true);
  expect(dialog().textContent).toContain(
    "What it would write shows once the form is filled in.",
  );
  expect(within(dialog()).getByRole("heading").textContent).toBe(
    "Sync: widget web in shop on dev",
  );

  const list = screen.getByRole("group", { name: "Which required" });
  fireEvent.click(within(list).getByRole("checkbox", { name: /api/ }));
  expect(forms.request(2)).toEqual({
    ...ASKED,
    inputs: { scope: "some", objects: [{ name: "api" }] },
  });
  await forms.answer(2, form([REVISION, SCOPE, which([{ name: "api" }])]));
  expect(screen.getByRole("group", { name: "Which 1 of 2" })).toBeDefined();
});

test("a long list counts what is chosen past its filter, whose Enter confirms nothing and whose first Escape only empties it", async () => {
  const options = Array.from({ length: 60 }, (_, at) => ({
    value: at,
    text: `part-${String(at)}`,
    detail: null,
  }));
  const { forms, plans } = await opened();
  const which = input("parts", "Parts", {
    kind: "choices",
    value: [7],
    options,
  });
  await forms.answer(0, form([which]));
  await plans.answer(0, planned(1, "parts: 7"));
  const list = () => screen.getByRole("group", { name: /^Parts/ });
  const filter = screen.getByLabelText("Filter Parts");
  expect(list().textContent).toContain("Parts 1 of 60");

  write("Filter Parts", "part-5");
  fireEvent.click(within(list()).getByRole("checkbox", { name: "part-55" }));
  expect(within(list()).queryByRole("checkbox", { name: "part-7" })).toBeNull();
  expect(list().textContent).toContain("Parts 2 of 60");

  expect(fireEvent.keyDown(filter, { key: "Enter" })).toBe(false);
  fireEvent.keyDown(filter, { key: "Escape" });
  expect(filter).toHaveProperty("value", "");
  expect(screen.queryByRole("dialog")).not.toBeNull();
  fireEvent.keyDown(filter, { key: "Escape" });
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a refusal stands where the lines would, the form stays, and a good plan follows", async () => {
  const { forms, plans } = await opened();
  await forms.answer(0, form([REVISION]));
  await plans.fail(
    0,
    new IpcError(
      "action.no-change",
      "Sync: nothing would change in widget web",
    ),
  );
  expect(screen.getByRole("alert").textContent).toContain(
    "nothing would change in widget web",
  );
  expect(screen.getByLabelText("Revision")).toBeTruthy();
  expect(confirm()).toHaveProperty("disabled", true);

  write("Revision", "v2");
  await pause();
  await forms.answer(1, form([REVISION]));
  await plans.answer(1, planned(2, "revision: v2"));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(lines()).toEqual(["+ revision: v2"]);
  expect(confirm()).toHaveProperty("disabled", false);
});

test("Try Again asks the same values anew", async () => {
  const { forms, plans } = await opened();
  await forms.answer(0, form([]));
  await plans.fail(0, new IpcError("server.unavailable", "no route"));
  fireEvent.click(screen.getByRole("button", { name: "Try Again" }));
  await forms.answer(1, form([]));
  await plans.answer(1, planned(2, "a: 1"));
  expect(lines()).toEqual(["+ a: 1"]);
});

test("what the form refuses and the faults it finds are said in the dialog", async () => {
  const { forms, plans } = await opened();
  await forms.answer(
    0,
    form([], {
      ready: false,
      refused: "Sync: not offered for widget web now",
    }),
  );
  expect(screen.getByRole("alert").textContent).toContain(
    "not offered for widget web now",
  );
  expect(plans.count).toBe(0);
  expect(confirm()).toHaveProperty("disabled", true);
  cleanup();

  const wrong = await opened();
  await wrong.forms.answer(
    0,
    form([{ ...REVISION, problem: "Revision is no commit" }], {
      ready: false,
      faults: ["widget web: patch: no such key: tier"],
    }),
  );
  expect(screen.getByRole("alert").textContent).toContain(
    "widget web: patch: no such key: tier",
  );
  const said = screen
    .getByLabelText("Revision")
    .getAttribute("aria-describedby");
  expect(document.getElementById(said ?? "")?.textContent).toBe(
    "Revision is no commit",
  );
});

test("what the plan says beside its lines is in the dialog", async () => {
  const { forms, plans } = await opened();
  await forms.answer(0, form([]));
  await plans.answer(
    0,
    planned(1, "a: 1", {
      consequences: ["Its pods start again."],
      affected: [
        { title: "Goes with it", objects: [change("gear", []).object] },
      ],
      commandLine: "kubectl patch widgets.example.com web",
    }),
  );
  const said = dialog().textContent;
  expect(said).toContain("Its pods start again.");
  expect(said).toContain("Goes with it");
  expect(said).toContain("gear");
  expect(said).toContain("kubectl patch widgets.example.com web");
});

test.each(["production", "staging", "development"] as const)(
  "a strip along the top is for production alone: %s",
  async (environment) => {
    const { fake } = await opened();
    act(() => {
      fake.contexts(context("dev", { access: ACCESS[environment] }));
    });
    await settle();
    const strip = dialog().querySelector("[aria-hidden][style*='background']");
    expect(strip !== null).toBe(environment === "production");
  },
);

const BLOCKED: Blocked = {
  context: "dev",
  mode: "guarded",
  source: { kind: "unmarked" },
  class: "write",
  reason: "unmarked",
  verb: "patch",
  target: "widgets/web in shop",
};

test("an unmarked context is asked what it is, and the same form comes back with its values", async () => {
  const { forms, plans } = await opened();
  await forms.answer(0, form([REVISION]));
  await plans.fail(
    0,
    new IpcError("policy.blocked", "dev is not marked", BLOCKED),
  );
  const question = screen.getByRole("dialog");
  expect(within(question).getByRole("heading").textContent).toBe(
    "What is dev?",
  );
  fireEvent.click(
    within(question).getByRole("button", { name: /Development/ }),
  );
  await settle();
  expect(plans.request(1)).toEqual({
    action: "setEnvironment",
    context: "dev",
    environment: "development",
  });
  await plans.answer(
    1,
    planned(9, "environment", { friction: { kind: "atOnce" } }),
  );
  await forms.answer(1, form([REVISION]));
  await plans.answer(2, planned(2, "revision: HEAD"));
  expect(lines()).toEqual(["+ revision: HEAD"]);
  expect(confirm()).toHaveProperty("disabled", false);
});

test("in a read-only context the refusal offers the unlock, and what it lifts asks again", async () => {
  const { forms, plans, workbench } = await opened();
  const lifted = vi
    .spyOn(workbench.operations, "unlock")
    .mockResolvedValue({ state: "done" });
  await forms.answer(0, form([]));
  await plans.fail(
    0,
    new IpcError("policy.blocked", "dev is read-only", {
      ...BLOCKED,
      reason: "mode",
      mode: "read-only",
      source: ACCESS.production.source,
    }),
  );
  await act(async () => {
    fireEvent.click(
      screen.getByRole("button", { name: "Unlock for 15 minutes" }),
    );
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(lifted).toHaveBeenCalledWith("dev");
  await forms.answer(1, form([]));
  await plans.answer(1, planned(2, "a: 1"));
  expect(lines()).toEqual(["+ a: 1"]);
});

test("several objects have their own titles, the values that differ are kept, and a destroying one takes the context's name", async () => {
  const { forms, plans, fake, outcome } = await opened({
    targets: [target("web"), target("api")],
  });
  await forms.answer(
    0,
    form([
      input("revision", "Revision", { kind: "text", value: null }),
      input("parts", "Parts", { kind: "choices", value: null, options: [] }),
    ]),
  );
  expect(
    screen.getByRole("group", { name: "Parts Each keeps its own" }),
  ).toBeTruthy();
  expect(screen.getByLabelText("Revision")).toHaveProperty(
    "placeholder",
    "Each keeps its own",
  );
  await plans.answer(
    0,
    planned(1, "a", {
      question: "Sync: 2 widgets in shop on dev",
      friction: { kind: "typed", text: "dev" },
      destructive: true,
      dryRun: {
        changes: [
          change("web", [["removed", "replicas: 1"]]),
          change("api", [["kept", "spec:"]]),
        ],
        warnings: ["widgets.example.com is deprecated"],
      },
    }),
  );
  expect(
    screen.getByRole("heading", { name: "Writes to 2 objects 1 line" }),
  ).toBeTruthy();
  expect(dialog().querySelectorAll("summary")).toHaveLength(2);
  expect(dialog().querySelectorAll("details[open]")).toHaveLength(2);
  expect(lines()).toEqual(["- replicas: 1", "  spec:"]);
  expect(dialog().textContent).toContain("widgets.example.com is deprecated");
  expect(confirm()).toHaveProperty("disabled", true);
  write("Type dev to confirm", "dev");
  fireEvent.click(confirm());
  await expect(outcome).resolves.toEqual({ state: "done" });
  expect(executed(fake)).toEqual([{ plan: 1, typed: "dev" }]);
});

test("a default that failed is no value that each object keeps", async () => {
  const { forms } = await opened();
  const options = ["api", "cache"].map((text) => ({
    value: text,
    text,
    detail: "Deployment",
  }));
  const problem = "no such key: revision";
  await forms.answer(
    0,
    form(
      [
        input("revision", "Revision", { kind: "text", value: null }),
        input("scope", "Scope", { kind: "choice", value: null, options }),
        input("parts", "Parts", { kind: "choices", value: null, options }),
      ].map((each) => ({ ...each, problem })),
      { ready: false },
    ),
  );
  expect(screen.getAllByText(problem)).toHaveLength(3);
  expect(screen.getByLabelText("Revision")).toHaveProperty("placeholder", "");
  expect(dialog().textContent).not.toContain("Each keeps its own");
});

test("the heading counts the lines that change, and a long line goes on under its own text", async () => {
  const { forms, plans } = await opened();
  await forms.answer(0, form([]));
  const changed = change("web", [
    ["kept", "spec:"],
    ["removed", "  size: 1"],
    ["added", "  size: 2"],
    ["added", `${" ".repeat(200)}far`],
  ]);
  const dryRun = { changes: [changed], warnings: [] };
  await plans.answer(0, planned(1, "", { dryRun }));
  const box = screen.getByRole("group", {
    name: "Writes to Widget web 3 lines",
  });
  const hangs = [...box.querySelectorAll<HTMLElement>("[data-mark]")].map(
    ({ style }) => style.textIndent,
  );
  expect(hangs).toEqual(["-2ch", "-4ch", "-4ch", "-26ch"]);
});

test("past the first few, an object's lines stand folded", async () => {
  const names = ["a", "b", "c", "d"];
  const { forms, plans } = await opened({ targets: names.map(target) });
  await forms.answer(0, form([]));
  await plans.answer(
    0,
    planned(1, "a", {
      dryRun: {
        changes: names.map((name) => change(name, [["added", "x: 1"]])),
        warnings: [],
      },
    }),
  );
  expect(dialog().querySelectorAll("details")).toHaveLength(4);
  expect(dialog().querySelectorAll("details[open]")).toHaveLength(3);
});

test("what a table's row fills in goes with the first ask", async () => {
  const { forms } = await opened({ inputs: { revision: "abc123" } });
  expect(forms.request(0)).toEqual({
    ...ASKED,
    inputs: { revision: "abc123" },
  });
  await forms.answer(0, form([REVISION]));
  expect(screen.getByLabelText("Revision")).toHaveProperty("value", "abc123");
});

test("a name is typed for one plan alone, its field comes and goes with the plan, and the focus stays where it was", async () => {
  const typedPlan = (id: number) =>
    planned(id, "prune: true", {
      friction: { kind: "typed", text: "web" },
      destructive: true,
    });
  const { forms, plans } = await opened();
  await forms.answer(0, form([PRUNE]));
  await plans.answer(0, planned(1, "prune: false"));
  const prune = () => screen.getByRole("checkbox", { name: "Prune" });
  const toggle = async (plan: Plan, at: number) => {
    prune().focus();
    fireEvent.click(prune());
    await forms.answer(at, form([PRUNE]));
    await plans.answer(at, plan);
  };
  expect(screen.queryByLabelText("Type web to confirm")).toBeNull();

  await toggle(typedPlan(2), 1);
  expect(document.activeElement).toBe(prune());
  write("Type web to confirm", "web");
  expect(confirm()).toHaveProperty("disabled", false);

  await toggle(typedPlan(3), 2);
  expect(screen.getByLabelText("Type web to confirm")).toHaveProperty(
    "value",
    "",
  );
  expect(confirm()).toHaveProperty("disabled", true);
  expect(document.activeElement).toBe(prune());

  await toggle(planned(4, "prune: false"), 3);
  expect(screen.queryByLabelText("Type web to confirm")).toBeNull();
  expect(document.activeElement).toBe(prune());
});

test("leaving the dialog cancels the plan on screen, and an answer still on its way is cancelled as it comes", async () => {
  const first = await opened();
  await first.forms.answer(0, form([]));
  await first.plans.answer(0, planned(1, "a: 1"));
  fireEvent.click(screen.getByRole("button", { name: /Cancel/ }));
  await expect(first.outcome).resolves.toEqual({ state: "cancelled" });
  expect(cancelled(first.fake)).toEqual([1]);
  expect(screen.queryByRole("dialog")).toBeNull();
  cleanup();

  const second = await opened();
  await second.forms.answer(0, form([]));
  fireEvent.keyDown(dialog(), { key: "Escape" });
  await second.plans.answer(0, planned(7, "a: 1"));
  await expect(second.outcome).resolves.toEqual({ state: "cancelled" });
  expect(cancelled(second.fake)).toEqual([7]);
  expect(executed(second.fake)).toEqual([]);
});

test("an action asked while another's dialog stands takes its place, and the plan there is cancelled", async () => {
  const { workbench, fake, forms, plans, outcome } = await opened();
  await forms.answer(0, form([]));
  await plans.answer(0, planned(1, "a: 1"));
  await act(async () => {
    void workbench.operations.act(
      { ...ASKED, name: "stop" },
      { title: "Stop", asks: false, icon: RefreshCw },
    );
    await vi.advanceTimersByTimeAsync(0);
  });
  await expect(outcome).resolves.toEqual({ state: "cancelled" });
  expect(cancelled(fake)).toEqual([1]);
  expect(within(dialog()).getByRole("heading").textContent).toBe("Stop");
});

test("the dialog keeps the processes' asks waiting while it stands", async () => {
  const { workbench } = await opened();
  expect(workbench.operations.confirming).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: /Cancel/ }));
  await settle();
  expect(workbench.operations.confirming).toBe(false);
});
