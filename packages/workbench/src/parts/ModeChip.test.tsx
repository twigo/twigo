import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import {
  ACCESS,
  context,
  plan,
  unlocked,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { Changes } from "../changes";
import { testWorkbench, threeSpaces } from "../fake";
import type { SpaceConnection } from "../spaces/status";
import { confirmAsking, inWorkbench } from "../testing";
import { ModeChip, type Words } from "./ModeChip";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const QUARTER_HOUR = 15 * 60_000;

const production = () =>
  context("prod-eu", { color: "red", access: ACCESS.production });

const unlockedNow = () =>
  context("prod-eu", {
    color: "red",
    access: unlocked(Date.now() + QUARTER_HOUR),
  });

function protecting(): FakeBackend {
  const fake = threeSpaces();
  fake.action(plan(), undefined, (request) => request.action === "unlock");
  fake.reply("context_relock", () => {
    fake.contexts(production());
    return null;
  });
  return fake;
}

async function mounted(
  fake: FakeBackend = threeSpaces(),
  props: { words?: Words; ticking?: boolean } = {},
) {
  const workbench = await testWorkbench(fake);
  const view = render(<ModeChip {...props} />, {
    wrapper: inWorkbench(workbench),
  });
  return { workbench, ...view };
}

const chip = () => screen.getByRole("button", { name: /^Mode of/ });

/** What the chip shows beside what only a screen reader reads. */
const shown = () => chip().querySelector(".truncate")?.textContent;

const settled = () =>
  act(
    () =>
      new Promise<void>((resolve) => {
        setTimeout(resolve, 0);
      }),
  );

test("the chip follows the context's name and opens what set its mode", async () => {
  const fake = protecting();
  const { workbench } = await mounted(fake);
  expect(chip()).toBe(
    screen.getByRole("button", {
      name: "Mode of prod-eu: Production · read-only",
    }),
  );
  expect(shown()).toBe("Production · read-only");

  fireEvent.click(chip());
  expect(screen.getByText("The default for Production.")).toBeTruthy();
  fireEvent.click(
    screen.getByRole("button", { name: /Unlock for 15 minutes/ }),
  );
  await confirmAsking(workbench);
  expect(fake.requests("command_plan")).toEqual([
    { action: "unlock", context: "prod-eu" },
  ]);
  act(() => {
    fake.contexts(unlockedNow());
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
  fireEvent.click(chip());
  fireEvent.click(screen.getByRole("button", { name: "Read-only" }));
  fireEvent.click(screen.getByRole("button", { name: "Production" }));
  await settled();
  expect(fake.requests("command_plan")).toEqual([]);

  fireEvent.click(
    screen.getByRole("button", { name: /Unlock for 15 minutes/ }),
  );
  await confirmAsking(workbench);
  act(() => {
    fake.contexts(unlockedNow());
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
  const button = chip();
  button.focus();
  fireEvent.click(button);
  await settled();
  expect(document.activeElement).toBe(
    screen.getByRole("dialog", { name: "Mode of prod-eu" }),
  );

  fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
  await settled();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(button);
});

test("a popover left open on one context does not stay open on the next", async () => {
  const { workbench } = await mounted();
  fireEvent.click(chip());
  expect(screen.getByRole("dialog", { name: "Mode of prod-eu" })).toBeTruthy();
  act(() => {
    workbench.spaces.select("staging");
  });
  expect(screen.queryByRole("dialog")).toBeNull();
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a choice of the person can go back to the default", async () => {
  const fake = threeSpaces();
  fake.action(plan());
  const { workbench } = await mounted(fake);
  fireEvent.click(chip());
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
  await mounted(fake);
  fireEvent.click(chip());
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
  const { workbench } = await mounted(fake);
  fireEvent.click(chip());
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
    fake.contexts(production());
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
  expect(
    screen.getByRole("button", { name: "Mode of dev: Development" }),
  ).toBeTruthy();
});

/** Says of prod-eu's cluster what `now` answers, until the test says it anew. */
function saying(
  workbench: Awaited<ReturnType<typeof mounted>>["workbench"],
  now: () => SpaceConnection,
) {
  const changes = new Changes();
  workbench.spaceStatus.register({ changes, status: now });
  return () => {
    act(() => {
      changes.emit();
    });
  };
}

const RECONNECTING: SpaceConnection = {
  tone: "warn",
  label: "Reconnecting: connection refused",
  trouble: "reconnecting",
};

test("a cluster that is not reached says so after its type, in the mode's place, and why on hover and in the popover", async () => {
  const { workbench } = await mounted();
  let status: SpaceConnection = { tone: "ok", label: "Connected" };
  const changed = saying(workbench, () => status);
  expect(shown()).toBe("Production · read-only");
  status = RECONNECTING;
  changed();
  expect(shown()).toBe("Production · reconnecting");
  expect(chip()).toBe(
    screen.getByRole("button", {
      name: "Mode of prod-eu: Production · reconnecting",
    }),
  );
  fireEvent.focus(chip());
  expect(screen.getByRole("tooltip").textContent).toBe(status.label);
  fireEvent.click(chip());
  expect(
    screen.getByRole("dialog", { name: "Mode of prod-eu" }).textContent,
  ).toContain(status.label);
});

test("without its words the chip is an icon, a type's with none of its own too, or a dot for the cluster's trouble, named by the words that its tooltip says", async () => {
  const { workbench } = await mounted(threeSpaces(), { words: "none" });
  const folded = (name: string) => {
    const button = screen.getByRole("button", { name });
    expect(button.querySelector(".truncate")).toBeNull();
    fireEvent.focus(button);
    const told = screen.getByRole("tooltip").textContent;
    fireEvent.blur(button);
    return {
      told,
      icon: button.querySelector("svg") !== null,
      dot: button.querySelector(".animate-pulse") !== null,
    };
  };
  expect(folded("Mode of prod-eu: Production · read-only")).toEqual({
    told: "Production · read-only",
    icon: true,
    dot: false,
  });
  act(() => {
    workbench.spaces.select("dev");
  });
  expect(folded("Mode of dev: Development")).toEqual({
    told: "Development",
    icon: true,
    dot: false,
  });
  saying(workbench, () => RECONNECTING)();
  expect(folded("Mode of dev: Development · reconnecting")).toEqual({
    told: `Development · reconnecting${RECONNECTING.label}`,
    icon: false,
    dot: true,
  });
});

test("where only a mode to notice has its words, production, an unlock and a cluster that is not reached have them and any other is its icon", async () => {
  const fake = threeSpaces();
  const { workbench } = await mounted(fake, { words: "notable" });
  let status: SpaceConnection = { tone: "ok", label: "Connected" };
  const changed = saying(workbench, () => status);
  expect(shown()).toBe("Production · read-only");
  act(() => {
    workbench.spaces.select("staging");
  });
  expect(shown()).toBeUndefined();
  status = RECONNECTING;
  changed();
  expect(shown()).toBe("Staging · reconnecting");
  status = { tone: "ok", label: "Connected" };
  changed();
  expect(shown()).toBeUndefined();
  act(() => {
    fake.contexts(
      context("staging", {
        color: "orange",
        access: {
          ...ACCESS.staging,
          unlockedUntil: Date.now() + QUARTER_HOUR,
        },
      }),
    );
  });
  expect(shown()).toBe("Staging · unlocked");
});

test("a chip that ticks ends in what is left of an unlock, in its name too, and starts anew with a new one", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const fake = threeSpaces();
  fake.contexts(unlockedNow());
  await mounted(fake, { ticking: true });
  expect(shown()).toBe("Production · unlocked 15:00");
  await act(() => vi.advanceTimersByTimeAsync(60_000));
  expect(
    screen.getByRole("button", {
      name: "Mode of prod-eu: Production · unlocked 14:00",
    }),
  ).toBe(chip());
  act(() => {
    fake.contexts(unlockedNow());
  });
  expect(shown()).toBe("Production · unlocked 15:00");
  act(() => {
    fake.contexts(production());
  });
  expect(shown()).toBe("Production · read-only");
});
