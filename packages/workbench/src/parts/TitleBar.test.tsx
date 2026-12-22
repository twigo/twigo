import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { Bot } from "lucide-react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  ACCESS,
  context,
  plan,
  space,
  unlocked,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { testWorkbench, threeSpaces } from "../fake";
import type { Platform } from "../keybindings/chord";
import { Changes } from "../changes";
import type { EditorScope } from "../editors/registry";
import type { SpaceConnection } from "../spaces/status";
import { confirmAsking, inWorkbench, nameOf, tabOf } from "../testing";
import { EditorArea } from "./EditorArea";
import { TitleBar } from "./TitleBar";
import { TRAFFIC_LIGHTS } from "./titleBarStage";

const unsized = globalThis.ResizeObserver;
const watching = new Set<{
  target: Element;
  report: ResizeObserverCallback;
  observer: ResizeObserver;
}>();

beforeEach(() => {
  globalThis.ResizeObserver = class {
    constructor(private readonly report: ResizeObserverCallback) {}
    observe(target: Element) {
      watching.add({ target, report: this.report, observer: this });
    }
    unobserve() {
      return undefined;
    }
    disconnect() {
      for (const each of watching) {
        if (each.observer === this) watching.delete(each);
      }
    }
  };
});

afterEach(() => {
  cleanup();
  watching.clear();
  globalThis.ResizeObserver = unsized;
});

const COPIES = {
  crumbs: 400,
  "end 0": 110,
  "end 1": 60,
  "end 2": 60,
  "end 3": 60,
};

function measure(width: number, copies: Partial<typeof COPIES> = COPIES) {
  const sizes: Record<string, number> = { ...COPIES, ...copies };
  act(() => {
    for (const { target, report, observer } of watching) {
      const size =
        target.tagName === "HEADER"
          ? width
          : target.childElementCount === 0
            ? 0
            : sizes[target.getAttribute("data-copy") ?? ""];
      if (size === undefined) continue;
      report(
        [{ target, contentRect: { width: size } } as ResizeObserverEntry],
        observer,
      );
    }
  });
}

const settled = () =>
  act(
    () =>
      new Promise<void>((resolve) => {
        setTimeout(resolve, 0);
      }),
  );

const QUARTER_HOUR = 15 * 60_000;

const UNLOCKED = context("prod-eu", {
  color: "red",
  access: unlocked(Date.now() + QUARTER_HOUR),
});

const PRODUCTION = context("prod-eu", {
  color: "red",
  access: ACCESS.production,
});

function protecting(): FakeBackend {
  const fake = threeSpaces();
  fake.action(plan(), undefined, (request) => request.action === "unlock");
  fake.reply("context_relock", () => {
    fake.contexts(PRODUCTION);
    return null;
  });
  return fake;
}

/** A workbench whose side bar is hidden, so that the bar says the space. */
async function bare(fake: FakeBackend, platform?: Platform) {
  const workbench = await testWorkbench(fake, platform);
  workbench.sideBar.show(false);
  return workbench;
}

async function mounted(fake: FakeBackend = threeSpaces()) {
  const workbench = await bare(fake);
  const view = render(<TitleBar />, { wrapper: inWorkbench(workbench) });
  return { workbench, ...view };
}

test("the whole title bar drags the window, its controls excepted", async () => {
  const { container } = await mounted();
  expect(
    container.querySelector('header[data-tauri-drag-region="deep"]'),
  ).not.toBeNull();
});

test("with the side bar shown the bar says neither the space, its mode nor its colour, and keeps no room; hidden, it says them after the window's buttons and the button that shows the side bar", async () => {
  const workbench = await testWorkbench(threeSpaces());
  workbench.spaces.select("staging");
  const { container } = render(<TitleBar />, {
    wrapper: inWorkbench(workbench),
  });
  await settled();
  const header = () => container.querySelector("header");
  const room = () =>
    (header()?.firstElementChild as HTMLElement).style.paddingLeft;
  const said = () => [
    screen.queryByRole("button", { name: /^Switch cluster/ }) !== null,
    screen.queryByRole("button", { name: /^Mode of/ }) !== null,
    header()?.getAttribute("data-color") ?? null,
    screen.queryByRole("button", { name: "Show the side bar" }) !== null,
  ];
  expect(said()).toEqual([false, false, null, false]);
  expect(room()).toBe("0px");
  expect(
    screen.getByRole("button", { name: /^Select namespace/ }),
  ).not.toBeNull();

  act(() => {
    workbench.sideBar.show(false);
  });
  expect(said()).toEqual([true, true, "orange", true]);
  expect(room()).toBe(`${String(TRAFFIC_LIGHTS)}px`);

  fireEvent.click(screen.getByRole("button", { name: "Show the side bar" }));
  expect(workbench.sideBar.shown).toBe(true);
  expect(said()).toEqual([false, false, null, false]);
});

test("a production context lights the bar in its colour, whether the side bar shows or not, and no other does", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const { container } = render(<TitleBar />, {
    wrapper: inWorkbench(workbench),
  });
  const light = () => {
    const header = container.querySelector("header");
    return header?.dataset.strong === undefined
      ? "none"
      : header.style.getPropertyValue("--twigo-context");
  };
  for (const shown of [true, false]) {
    act(() => {
      workbench.sideBar.show(shown);
      workbench.spaces.select("prod-eu");
    });
    expect(light()).toBe("var(--context-red)");
    act(() => {
      workbench.spaces.select("staging");
    });
    expect(light()).toBe("none");
  }
});

test("only macOS keeps room for the window's buttons", async () => {
  const workbench = await bare(threeSpaces(), "linux");
  const { container } = render(<TitleBar />, {
    wrapper: inWorkbench(workbench),
  });
  expect(
    (container.querySelector("header")?.firstElementChild as HTMLElement).style
      .paddingLeft,
  ).toBe("0px");
});

test("the breadcrumb names the space and its scope and opens their pickers", async () => {
  const { workbench } = await mounted();
  const space = screen.getByRole("button", { name: "Switch cluster, prod-eu" });
  expect(space.textContent).toBe("prod-eu");
  expect(space.querySelector("[data-color]")).toBeNull();
  expect(
    screen.getByRole("button", { name: "Select namespace, All namespaces" })
      .textContent,
  ).toBe("All namespaces");
  fireEvent.click(space);
  expect(workbench.quickAccess.session?.value).toBe("ctx ");
  act(() => {
    workbench.quickAccess.hide();
  });
  fireEvent.click(
    screen.getByRole("button", { name: "Select namespace, All namespaces" }),
  );
  expect(workbench.quickAccess.session?.value).toBe("ns ");
});

test("the breadcrumb follows the space and its namespace scope", async () => {
  const { workbench } = await mounted();
  act(() => {
    workbench.spaces.select("staging");
    workbench.spaces.update("staging", (state) => ({
      ...state,
      namespaces: ["payments"],
    }));
  });
  const space = screen.getByRole("button", { name: "Switch cluster, staging" });
  expect(space.textContent).toBe("staging");
  expect(
    screen.getByRole("button", { name: "Select namespace, payments" })
      .textContent,
  ).toBe("payments");
});

test("several namespaces read as the first name and how many follow, with every name in the tooltip and a name that holds what is shown", async () => {
  const { workbench, container } = await mounted();
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["auth", "checkout", "payments"],
    }));
  });
  const scope = screen.getByRole("button", {
    name: "Select namespace, auth +2",
  });
  expect(scope.textContent).toBe("auth+2");
  const copy = container.querySelector('[data-copy="crumbs"]')?.textContent;
  expect(copy).toContain("auth+2");
  expect(copy).not.toContain("checkout");
  fireEvent.focus(scope);
  expect(
    await screen.findAllByText("Namespaces: auth, checkout, payments"),
  ).not.toHaveLength(0);
  fireEvent.click(scope);
  expect(workbench.quickAccess.session?.value).toBe("ns ");
});

test("the bar is tinted with the active context's colour, an automatic or a chosen one too", async () => {
  const { workbench, container } = await mounted();
  const header = () => container.querySelector("header");
  const tint = () => ({
    color: header()?.getAttribute("data-color"),
    variable: header()?.style.getPropertyValue("--twigo-context"),
  });
  expect(tint()).toEqual({ color: "red", variable: "var(--context-red)" });

  await act(() => workbench.spaces.open("qa"));
  const automatic = workbench.colors.of("qa");
  expect(workbench.colors.source("qa")).toBe("automatic");
  expect(tint()).toEqual({
    color: automatic,
    variable: `var(--context-${automatic})`,
  });

  act(() => {
    workbench.colors.choose("qa", "yellow");
  });
  expect(tint()).toEqual({
    color: "yellow",
    variable: "var(--context-yellow)",
  });
});

test("Go to opens quick access with an empty field, and the bar has no part toggles", async () => {
  const { workbench } = await mounted();
  fireEvent.click(screen.getByRole("button", { name: "Go to" }));
  expect(workbench.quickAccess.session?.value).toBe("");
  expect(screen.queryByRole("button", { name: /Toggle/ })).toBeNull();
});

test("the chip follows the context's name and opens what set its mode", async () => {
  const fake = protecting();
  const { workbench } = await mounted(fake);
  await settled();
  const chip = screen.getByRole("button", {
    name: "Mode of prod-eu: Production · read-only",
  });
  expect(chip.textContent).toBe("Production · read-only");

  fireEvent.click(chip);
  expect(screen.getByText("The default for Production.")).toBeTruthy();
  fireEvent.click(
    screen.getByRole("button", { name: /Unlock for 15 minutes/ }),
  );
  await confirmAsking(workbench);
  expect(fake.requests("command_plan")).toEqual([
    { action: "unlock", context: "prod-eu" },
  ]);
  act(() => {
    fake.contexts(UNLOCKED);
  });
  expect(
    screen.getByRole("button", {
      name: "Mode of prod-eu: Production · unlocked",
    }),
  ).toBeTruthy();
});

test("pressing what is already pressed changes nothing, so an unlock keeps its relock", async () => {
  const fake = protecting();
  const { workbench } = await mounted(fake);
  await settled();
  fireEvent.click(screen.getByRole("button", { name: /^Mode of prod-eu/ }));
  fireEvent.click(screen.getByRole("button", { name: "Read-only" }));
  fireEvent.click(screen.getByRole("button", { name: "Production" }));
  await settled();
  expect(fake.requests("command_plan")).toEqual([]);

  fireEvent.click(
    screen.getByRole("button", { name: /Unlock for 15 minutes/ }),
  );
  await confirmAsking(workbench);
  act(() => {
    fake.contexts(UNLOCKED);
  });
  fireEvent.click(screen.getByRole("button", { name: "Guarded" }));
  await settled();
  expect(fake.requests("command_plan")).toEqual([
    { action: "unlock", context: "prod-eu" },
  ]);
  expect(screen.getByText(/You unlocked it for now/)).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Lock now" }));
  await settled();
  expect(fake.requests("context_relock")).toEqual(["prod-eu"]);
  expect(
    screen.getByRole("button", {
      name: "Mode of prod-eu: Production · read-only",
    }),
  ).toBeTruthy();
});

test("the popover takes the focus itself, so a second Enter cannot open up production", async () => {
  await mounted();
  await settled();
  const chip = screen.getByRole("button", { name: /^Mode of prod-eu/ });
  chip.focus();
  fireEvent.click(chip);
  await settled();
  expect(document.activeElement).toBe(
    screen.getByRole("dialog", { name: "Mode of prod-eu" }),
  );

  fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
  await settled();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(chip);
});

test("a popover left open on one context does not stay open on the next", async () => {
  const { workbench } = await mounted();
  await settled();
  fireEvent.click(screen.getByRole("button", { name: /^Mode of prod-eu/ }));
  expect(screen.getByRole("dialog", { name: "Mode of prod-eu" })).toBeTruthy();
  act(() => {
    workbench.spaces.select("staging");
  });
  await settled();
  expect(screen.queryByRole("dialog")).toBeNull();
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  await settled();
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a choice of the person can go back to the default", async () => {
  const fake = threeSpaces();
  fake.action(plan());
  const { workbench } = await mounted(fake);
  await settled();
  fireEvent.click(screen.getByRole("button", { name: /^Mode of prod-eu/ }));
  fireEvent.click(screen.getByRole("button", { name: "Guarded" }));
  await confirmAsking(workbench);
  act(() => {
    fake.contexts(
      context("prod-eu", {
        color: "red",
        access: {
          ...ACCESS.production,
          mode: "guarded",
          source: {
            kind: "user",
            overrides: {
              mode: "read-only",
              source: { kind: "environment", environment: "production" },
            },
          },
        },
      }),
    );
  });
  fireEvent.click(screen.getByRole("button", { name: "Use the default" }));
  await confirmAsking(workbench);
  expect(fake.requests("command_plan")).toEqual([
    { action: "setMode", context: "prod-eu", mode: "guarded" },
    { action: "setMode", context: "prod-eu", mode: null },
  ]);
});

test("under a policy file the popover names the rule and offers no way around it", async () => {
  const fake = threeSpaces();
  fake.contexts(
    context("prod-eu", {
      color: "red",
      access: {
        mode: "read-only",
        source: {
          kind: "policyFile",
          file: "/Library/Application Support/Twigo/policy.json",
          pattern: "prod-*",
        },
        environment: "production",
        unlockedUntil: null,
      },
    }),
  );
  const workbench = await bare(fake);
  render(<TitleBar />, { wrapper: inWorkbench(workbench) });
  await settled();
  fireEvent.click(screen.getByRole("button", { name: /^Mode of prod-eu/ }));
  expect(screen.getByText(/prod-\* in .*policy\.json sets this/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Read-write" })).toBeNull();
  expect(screen.queryByRole("button", { name: /Unlock/ })).toBeNull();
  expect(screen.queryByRole("button", { name: "Start Over…" })).toBeNull();
});

test("while the person's protection file cannot be read the popover says why and offers no change but Start Over…, which plans and runs one", async () => {
  const fake = threeSpaces();
  fake.contexts(
    context("prod-eu", {
      color: "red",
      access: {
        mode: "read-only",
        source: {
          kind: "protectionUnreadable",
          file: "/data/protection.json",
          reason: "it is not JSON at line 1, column 2",
        },
        environment: null,
        unlockedUntil: null,
      },
    }),
  );
  fake.action(
    plan({
      question: "Start over?",
      confirm: "Start over",
      friction: { kind: "typed", text: "protection.json" },
    }),
  );
  const workbench = await bare(fake);
  render(<TitleBar />, { wrapper: inWorkbench(workbench) });
  await settled();
  fireEvent.click(screen.getByRole("button", { name: /^Mode of prod-eu/ }));
  expect(
    screen.getByText(/protection\.json, which holds the modes and types/),
  ).toBeTruthy();
  for (const offered of ["Read-write", "Guarded", "Staging", "None"]) {
    expect(screen.queryByRole("button", { name: offered })).toBeNull();
  }
  expect(screen.queryByRole("button", { name: /Unlock/ })).toBeNull();

  fireEvent.click(screen.getByRole("button", { name: "Start Over…" }));
  await confirmAsking(workbench);
  expect(fake.requests("command_plan")).toEqual([{ action: "startOver" }]);
  expect(fake.requests("command_execute")).toEqual([
    { plan: 1, typed: "protection.json" },
  ]);
  act(() => {
    fake.contexts(PRODUCTION);
  });
  expect(screen.getByRole("button", { name: "Read-write" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Start Over…" })).toBeNull();
});

test("a context nobody marked has a quiet chip that opens the choices of any other, where the variant shows it", async () => {
  const fake = threeSpaces();
  fake.action(plan({ friction: { kind: "atOnce" } }));
  const { workbench } = await mounted(fake);
  await act(() => workbench.spaces.open("qa"));
  fireEvent.click(
    screen.getByRole("button", { name: "Mode of qa: Not marked" }),
  );
  expect(screen.getByText(/Nobody has said what this context is/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Start Over…" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Staging" }));
  await act(() => Promise.resolve());
  expect(fake.requests("command_plan")).toEqual([
    { action: "setEnvironment", context: "qa", environment: "staging" },
  ]);
  act(() => {
    fake.contexts(context("qa", { access: ACCESS.staging }));
  });
  await screen.findByRole("button", { name: "Mode of qa: Staging · guarded" });
});

test("no mode is the choice of a context nobody marked, so pressing the guarded it shows plans it", async () => {
  const fake = threeSpaces();
  fake.action(plan({ friction: { kind: "atOnce" } }));
  const { workbench } = await mounted(fake);
  await act(() => workbench.spaces.open("qa"));
  fireEvent.click(
    screen.getByRole("button", { name: "Mode of qa: Not marked" }),
  );
  expect(
    screen
      .getByRole("button", { name: "Guarded" })
      .getAttribute("aria-pressed"),
  ).toBe("false");
  fireEvent.click(screen.getByRole("button", { name: "Guarded" }));
  await act(() => Promise.resolve());
  expect(fake.requests("command_plan")).toEqual([
    { action: "setMode", context: "qa", mode: "guarded" },
  ]);
  act(() => {
    fake.contexts(
      context("qa", {
        access: {
          mode: "guarded",
          source: { kind: "user", overrides: null },
          environment: null,
          unlockedUntil: null,
        },
      }),
    );
  });
  await screen.findByRole("button", { name: "Mode of qa: Guarded" });
});

test("a type other than Production has its chip", async () => {
  const { workbench } = await mounted();
  act(() => {
    workbench.spaces.select("dev");
  });
  await settled();
  expect(
    screen.getByRole("button", { name: "Mode of dev: Development" }),
  ).toBeTruthy();
});

test("Go to folds to its icon and its key, which still open quick access", async () => {
  const { workbench } = await mounted();
  const goTo = () => screen.getByRole("button", { name: "Go to" });
  measure(1280);
  expect(goTo().textContent).toBe("Go to⌘P");

  measure(590);
  expect(goTo().textContent).toBe("⌘P");
  fireEvent.click(goTo());
  expect(workbench.quickAccess.session?.value).toBe("");

  measure(1280);
  expect(goTo().textContent).toBe("Go to⌘P");
});

test("Go to is named by what it shows, its text or, folded, its icon as an image, and its keys are a shortcut that aria-keyshortcuts says", async () => {
  await mounted();
  const goTo = () => screen.getByRole("button", { name: "Go to" });
  for (const width of [1280, 590]) {
    measure(width);
    expect(goTo().hasAttribute("aria-label")).toBe(false);
    expect(goTo().getAttribute("aria-keyshortcuts")).toBe("Meta+P");
    expect(goTo().querySelector("kbd")?.getAttribute("aria-hidden")).toBe(
      "true",
    );
  }
  expect(goTo().querySelector("[role=img]")?.getAttribute("aria-label")).toBe(
    "Go to",
  );
});

test("the chip folds to its icon last, its words kept for the tooltip and the popover", async () => {
  await mounted();
  await settled();
  const chip = () =>
    screen.getByRole("button", {
      name: "Mode of prod-eu: Production · read-only",
    });
  measure(1100);
  expect(chip().textContent).toBe("Production · read-only");
  measure(590);
  expect(chip().textContent).toBe("Production · read-only");

  measure(500);
  expect(chip().textContent).toBe("");
  expect(chip().querySelector("svg")).not.toBeNull();
  fireEvent.focus(chip());
  expect(screen.getByRole("tooltip").textContent).toBe(
    "Production · read-only",
  );
  fireEvent.click(chip());
  expect(screen.getByRole("dialog", { name: "Mode of prod-eu" })).toBeTruthy();
});

test("a folded chip of a type with no icon of its own still shows one", async () => {
  const { workbench } = await mounted();
  act(() => {
    workbench.spaces.select("dev");
  });
  await settled();
  measure(500);
  const chip = screen.getByRole("button", { name: "Mode of dev: Development" });
  expect(chip.textContent).toBe("");
  expect(chip.querySelector("svg")).not.toBeNull();
  measure(1440);
  expect(chip.querySelector("svg")).toBeNull();
});

test("Go to folds before the chip does, and both come back as the bar widens", async () => {
  await mounted();
  await settled();
  const goTo = () => screen.getByRole("button", { name: "Go to" }).textContent;
  const words = () =>
    screen.getByRole("button", { name: /^Mode of prod-eu/ }).textContent;
  measure(1440);
  expect([goTo(), words()]).toEqual(["Go to⌘P", "Production · read-only"]);
  measure(590);
  expect([goTo(), words()]).toEqual(["⌘P", "Production · read-only"]);
  measure(500);
  expect([goTo(), words()]).toEqual(["⌘P", ""]);
  measure(1440);
  expect([goTo(), words()]).toEqual(["Go to⌘P", "Production · read-only"]);
});

test("what waits keeps its words longer than the sessions do, and folds before the chip", async () => {
  const { workbench } = await mounted();
  await settled();
  const waits = new Changes();
  workbench.waits.register({
    order: 1,
    changes: [waits],
    waits: () => [
      {
        id: "a",
        icon: Bot,
        text: "An agent asks",
        action: { label: "Show", run: () => undefined },
      },
    ],
  });
  vi.spyOn(workbench.spaces, "state").mockReturnValue({
    ...workbench.spaces.state("prod-eu"),
    panel: { visible: false, maximized: false },
  });
  vi.spyOn(workbench.editors, "sessionsIn").mockReturnValue(2);
  act(() => {
    waits.emit();
    workbench.editors.changes.emit();
  });
  const said = (width: number) => {
    measure(width, { "end 0": 300, "end 1": 250, "end 2": 200, "end 3": 90 });
    return [
      screen.getByRole("button", { name: "Go to" }),
      within(screen.getByRole("button", { name: "2 sessions" })).getByText(
        "sessions",
      ),
      screen.getByRole("button", { name: "An agent asks" }),
      screen.getByRole("button", { name: /^Mode of prod-eu/ }),
    ].map((part) =>
      part.classList.contains("sr-only") ? "" : part.textContent,
    );
  };
  const MODE = "Production · read-only";
  expect(said(1280)).toEqual(["Go to⌘P", "sessions", "An agent asks", MODE]);
  expect(said(820)).toEqual(["⌘P", "sessions", "An agent asks", MODE]);
  expect(said(760)).toEqual(["⌘P", "", "An agent asks", MODE]);
  expect(said(640)).toEqual(["⌘P", "", "", MODE]);
  expect(said(590)).toEqual(["⌘P", "", "", ""]);
});

test("a cluster that is not reached says so after its type, in the mode's place, and why on hover and in the popover", async () => {
  const { workbench } = await mounted();
  await settled();
  const changes = new Changes();
  let status: SpaceConnection = { tone: "ok", label: "Connected" };
  workbench.spaceStatus.register({ changes, status: () => status });
  const chip = () => screen.getByRole("button", { name: /^Mode of prod-eu/ });
  expect(chip().textContent).toBe("Production · read-only");
  status = {
    tone: "warn",
    label: "Reconnecting: connection refused",
    trouble: "reconnecting",
  };
  act(() => {
    changes.emit();
  });
  expect(chip().textContent).toBe("Production · reconnecting");
  expect(chip().getAttribute("aria-label")).toBe(
    "Mode of prod-eu: Production · reconnecting",
  );
  fireEvent.focus(chip());
  expect(screen.getByRole("tooltip").textContent).toBe(status.label);
  fireEvent.click(chip());
  expect(
    screen.getByRole("dialog", { name: "Mode of prod-eu" }).textContent,
  ).toContain(status.label);

  measure(500);
  expect(chip().textContent).toBe("");
  expect(chip().querySelector("svg")).toBeNull();
  expect(chip().querySelector(".animate-pulse")).not.toBeNull();
});

test("a bar that has not been measured shows Go to and the chip whole", async () => {
  await mounted();
  await settled();
  expect(screen.getByRole("button", { name: "Go to" }).textContent).toBe(
    "Go to⌘P",
  );
  expect(
    screen.getByRole("button", { name: /^Mode of prod-eu/ }).textContent,
  ).toBe("Production · read-only");
});

async function inLongSpace() {
  const fake = threeSpaces();
  fake.contexts(context("kind-local"));
  fake.reply("spaces_list", [
    space("all", ["prod-eu", "staging", "dev", "qa", "kind-local"]),
  ]);
  const workbench = await bare(fake);
  render(<TitleBar />, { wrapper: inWorkbench(workbench) });
  return workbench;
}

const named = (label: string) =>
  screen.getByRole("button", { name: new RegExp(`^${label}`) });

const parts = (label: string) =>
  [...(named(label).firstElementChild?.children ?? [])].map(
    (part) => part.textContent,
  );

test("a long name is cut in the middle: the first characters and the end stay, 28 in all, and a short one is whole", async () => {
  await inLongSpace();
  const name = "prod-eu + staging + dev + qa + kind-local";
  expect(named("Switch cluster").textContent).toBe(name);
  expect(parts("Switch cluster")).toEqual([
    "prod-eu + stagin",
    "g + dev + qa ",
    "+ kind-local",
  ]);
  cleanup();

  await mounted();
  expect(parts("Switch cluster")).toEqual([]);
  expect(named("Switch cluster").textContent).toBe("prod-eu");
});

test("the first namespace is cut in the middle too, its end staying, and All namespaces is never cut", async () => {
  const { workbench } = await mounted();
  expect(parts("Select namespace")).toEqual([]);
  act(() => {
    workbench.spaces.update("prod-eu", (state) => ({
      ...state,
      namespaces: ["platform-observability-eu", "search"],
    }));
  });
  expect(named("Select namespace").textContent).toBe(
    "platform-observability-eu+1",
  );
  expect(parts("Select namespace")).toEqual([
    "platform-obser",
    "vability-",
    "eu",
  ]);
});

test("with no active space the bar shows Go to whole, whatever the last space's breadcrumb took", async () => {
  const { workbench } = await mounted();
  const goTo = () => screen.getByRole("button", { name: "Go to" });
  measure(590);
  expect(goTo().textContent).toBe("⌘P");
  vi.spyOn(workbench.spaces, "active", "get").mockReturnValue(undefined);
  act(() => {
    workbench.spaces.changes.emit();
  });
  measure(590);
  expect(screen.queryByRole("button", { name: /^Switch cluster/ })).toBeNull();
  expect(goTo().textContent).toBe("Go to⌘P");
});

let shown: EditorScope | undefined;
const scoped = new Changes();

async function withEditors() {
  const workbench = await bare(threeSpaces());
  workbench.editors.register({
    kind: "note",
    title: nameOf,
    component: ({ uri }) => <p>{uri}</p>,
  });
  workbench.editors.register({
    kind: "placed",
    title: nameOf,
    scope: () => shown,
    scopeChanges: scoped,
    component: ({ uri }) => <p>{uri}</p>,
  });
  const view = render(
    <>
      <TitleBar />
      <EditorArea />
    </>,
    { wrapper: inWorkbench(workbench) },
  );
  return { workbench, ...view };
}

const NOTE = (name: string) => `twigo://prod-eu/note/${name}`;

const editorCrumb = (container: HTMLElement) =>
  container.querySelector("header > div:first-child > span");

const lastCrumb = (container: HTMLElement) =>
  container.querySelector("header > div:first-child > span:last-child");

test("the breadcrumb ends with the active editor's title, a fact in the strong role that follows the active editor and its renames", async () => {
  const { workbench, container } = await withEditors();
  expect(editorCrumb(container)).toBeNull();
  expect(
    screen.getByRole("button", { name: "Select namespace, All namespaces" })
      .nextElementSibling,
  ).toBeNull();

  act(() => {
    workbench.editors.open(NOTE("deployments"));
  });
  const crumb = editorCrumb(container);
  expect(crumb?.textContent).toBe("deployments");
  expect(crumb?.tagName).toBe("SPAN");
  expect(crumb?.classList.contains("text-strong")).toBe(true);
  expect(crumb?.classList.contains("font-medium")).toBe(true);
  expect(crumb?.previousElementSibling?.tagName).toBe("svg");

  act(() => {
    workbench.editors.open(NOTE("pods"));
  });
  expect(editorCrumb(container)?.textContent).toBe("pods");

  act(() => {
    workbench.editors.setTitle(NOTE("pods"), "Pods · checkout");
  });
  expect(editorCrumb(container)?.textContent).toBe("Pods · checkout");

  act(() => {
    workbench.editors.close(NOTE("pods"));
    workbench.editors.close(NOTE("deployments"));
  });
  expect(editorCrumb(container)).toBeNull();
});

test("the editor's title is cut in the middle at its floor, its end staying, and a short one is whole", async () => {
  const { workbench, container } = await withEditors();
  act(() => {
    workbench.editors.open(NOTE("checkout-api-7f9d8c6b5-x2x9z"));
  });
  const shown = () => [
    ...(editorCrumb(container)?.firstElementChild?.children ?? []),
  ];
  expect(shown().map((part) => part.textContent)).toEqual([
    "checkout-ap",
    "i-7f9d8c6b5-",
    "x2x9z",
  ]);
  act(() => {
    workbench.editors.open(NOTE("pods"));
  });
  expect(shown()).toEqual([]);
  expect(editorCrumb(container)?.textContent).toBe("pods");
});

const PLACED = "twigo://prod-eu/placed/deployments";
const SAYS = "This list shows payments, auth whatever the cluster's scope is";

test("an editor with namespaces of its own puts them in the breadcrumb as a fact marked with a pin, in place of the space's scope, and its tab says them", async () => {
  shown = { namespaces: ["payments", "auth"], tooltip: SAYS, own: true };
  const { workbench } = await withEditors();
  act(() => {
    workbench.editors.open(PLACED);
  });
  const fact = screen.getByRole("group", { name: SAYS });
  expect(fact.textContent).toBe("payments+1");
  expect(fact.querySelector("svg")).not.toBeNull();
  expect(fact.tabIndex).toBe(0);
  expect(
    screen.queryByRole("button", { name: /^Select namespace/ }),
  ).toBeNull();
  expect(tabOf(PLACED).querySelector(".twigo-tab-title")?.textContent).toBe(
    "deployments · payments, auth",
  );
  expect(
    screen.getByRole("tab", { name: "deployments · payments, auth" }),
  ).toBe(tabOf(PLACED));
  expect(
    screen.getByRole("button", { name: "Close deployments · payments, auth" }),
  ).toBeTruthy();

  fireEvent.click(fact);
  expect(workbench.quickAccess.session).toBeUndefined();
  act(() => {
    fact.focus();
  });
  expect(screen.getByRole("tooltip").textContent).toBe(SAYS);
});

test("an editor whose namespaces are where its subject is says them with no pin and leaves its title as it is", async () => {
  shown = {
    namespaces: ["payments"],
    tooltip: "checkout-api is in payments",
    own: false,
  };
  const { workbench } = await withEditors();
  act(() => {
    workbench.editors.open(PLACED);
  });
  const fact = screen.getByRole("group", {
    name: "checkout-api is in payments",
  });
  expect(fact.textContent).toBe("payments");
  expect(fact.querySelector("svg")).toBeNull();
  expect(tabOf(PLACED).querySelector(".twigo-tab-title")?.textContent).toBe(
    "deployments",
  );
});

test("the scope crumb is the space's again where the editor says nothing of its own or another editor is active, and follows what the editor says as it changes", async () => {
  shown = undefined;
  const { workbench } = await withEditors();
  act(() => {
    workbench.editors.open(PLACED);
  });
  const picker = () =>
    screen.queryByRole("button", { name: "Select namespace, All namespaces" });
  expect(picker()).not.toBeNull();

  shown = { namespaces: ["payments"], tooltip: SAYS, own: true };
  act(() => {
    scoped.emit();
  });
  expect(picker()).toBeNull();
  expect(screen.getByRole("group", { name: SAYS })).toBeTruthy();

  act(() => {
    workbench.editors.open(NOTE("pods"));
  });
  expect(picker()).not.toBeNull();
  expect(screen.queryByRole("group", { name: SAYS })).toBeNull();
});

test("a tab's name is the words it shows, and the breadcrumb ends with the title without the namespaces its scope crumb says", async () => {
  shown = { namespaces: ["payments"], tooltip: SAYS, own: true };
  const { workbench, container } = await withEditors();
  const other = "twigo://prod-eu/placed/pods";
  act(() => {
    workbench.editors.open(PLACED);
    workbench.editors.open(other);
  });
  expect(screen.getByRole("tab", { name: "deployments · payments" })).toBe(
    tabOf(PLACED),
  );
  expect(screen.getByRole("tab", { name: "pods · payments" })).toBe(
    tabOf(other),
  );
  expect(lastCrumb(container)?.textContent).toBe("pods");
  expect(workbench.editors.title(PLACED)).toBe("deployments");

  act(() => {
    workbench.editors.setTitle(other, "Pods");
  });
  expect(screen.getByRole("tab", { name: "Pods · payments" })).toBe(
    tabOf(other),
  );
  expect(lastCrumb(container)?.textContent).toBe("Pods");
});

test("a tab takes the namespaces into its name as its editor's scope changes, and drops them when the scope is the space's", async () => {
  shown = undefined;
  const { workbench } = await withEditors();
  act(() => {
    workbench.editors.open(PLACED);
  });
  expect(tabOf(PLACED).getAttribute("aria-label")).toBe("deployments");

  shown = { namespaces: ["payments"], tooltip: SAYS, own: true };
  act(() => {
    scoped.emit();
  });
  expect(tabOf(PLACED).getAttribute("aria-label")).toBe(
    "deployments · payments",
  );
  expect(tabOf(PLACED).querySelector(".twigo-tab-title")?.textContent).toBe(
    "deployments · payments",
  );

  shown = undefined;
  act(() => {
    scoped.emit();
  });
  expect(tabOf(PLACED).getAttribute("aria-label")).toBe("deployments");
});
