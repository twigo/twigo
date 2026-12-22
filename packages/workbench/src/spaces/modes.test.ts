import { act } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { ContextAccess, Lock } from "@twigo/protocol";
import {
  ACCESS,
  context,
  createFake,
  createFrames,
  plan,
  unlocked,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { notify } from "@twigo/ui";
import { registerCore } from "../core";
import { testWorkbench, threeSpaces } from "../fake";
import { Workbench } from "../services";
import { StateStore } from "../state/store";
import { confirmAsking, toastWords } from "../testing";
import {
  RELOCK_CONTEXT,
  SET_CONTEXT_ENVIRONMENT,
  SET_CONTEXT_MODE,
  UNLOCK_CONTEXT,
} from "./modeCommands";
import {
  chipLabel,
  chipLead,
  countdown,
  describeAccess,
  describeSource,
} from "./modes";

afterEach(() => {
  vi.restoreAllMocks();
});

function access(fields: Partial<ContextAccess>): ContextAccess {
  return { ...ACCESS.unmarked, mode: "read-write", ...fields };
}

test("a context nobody marked has a quiet chip", () => {
  expect(chipLabel(ACCESS.unmarked)).toBe("Not marked");
});

test("the chip says the type and the mode", () => {
  const production = access({
    environment: "production",
    mode: "read-only",
  });
  expect(chipLabel(production)).toBe("Production · read-only");
  expect(chipLabel(access({ environment: "staging", mode: "guarded" }))).toBe(
    "Staging · guarded",
  );
  const chosen = { kind: "user", overrides: null } as const;
  expect(chipLabel(access({ mode: "read-only", source: chosen }))).toBe(
    "Read-only",
  );
  expect(chipLabel(access({ mode: "guarded", source: chosen }))).toBe(
    "Guarded",
  );
});

test("a read-write that somebody chose is said, as it may override a lock", () => {
  expect(chipLabel(access({ source: { kind: "user", overrides: null } }))).toBe(
    "Read-write",
  );
  expect(chipLabel(access({ source: { kind: "kubeconfig" } }))).toBe(
    "Read-write",
  );
});

test("read-write goes unsaid, unless the context is Production", () => {
  expect(chipLabel(access({ environment: "development" }))).toBe("Development");
  expect(chipLabel(access({ environment: "local" }))).toBe("Local");
  expect(chipLabel(access({ environment: "production" }))).toBe(
    "Production · read-write",
  );
});

test("an unlocked context says so", () => {
  const unlocked = {
    mode: "guarded",
    unlockedUntil: 1000,
  } as const;
  expect(chipLabel(access({ ...unlocked, environment: "production" }))).toBe(
    "Production · unlocked",
  );
  expect(chipLabel(access(unlocked))).toBe("Unlocked");
});

test("the first of the chip's words is the type, and the mode only of a context with no type", () => {
  expect(
    chipLead(access({ environment: "production", mode: "read-only" })),
  ).toBe("Production");
  expect(
    chipLead(access({ mode: "guarded", source: { kind: "kubeconfig" } })),
  ).toBe("Guarded");
  expect(chipLead(ACCESS.unmarked)).toBe("Not marked");
});

test("each source is named in words", () => {
  expect(
    describeSource({
      kind: "policyFile",
      file: "/etc/twigo/policy.json",
      pattern: "prod-*",
    }),
  ).toBe(
    "prod-* in /etc/twigo/policy.json sets this. Twigo cannot change or unlock it.",
  );
  expect(
    describeSource({
      kind: "policyFile",
      file: "/etc/twigo/policy.json",
      pattern: null,
    }),
  ).toContain("cannot be read");
  expect(
    describeSource({
      kind: "policyFile",
      file: "/etc/twigo/policy.json",
      pattern: null,
      reason: "it is not JSON at line 3, column 1",
    }),
  ).toBe(
    "/etc/twigo/policy.json cannot be read (it is not JSON at line 3, column 1), so every context is read-only until an admin fixes it and Twigo restarts.",
  );
  expect(
    describeSource({
      kind: "protectionUnreadable",
      file: "/data/protection.json",
      reason: "it is not JSON at line 1, column 2",
    }),
  ).toBe(
    "/data/protection.json, which holds the modes and types you set, cannot be read (it is not JSON at line 1, column 2), so every context an admin's policy file sets no mode for is read-only until you start over, which moves it aside, or restore it and restart Twigo.",
  );
  expect(describeSource({ kind: "user", overrides: null })).toBe(
    "You set this.",
  );
  const over = (lock: Lock) =>
    describeSource({ kind: "user", overrides: lock });
  expect(over({ mode: "read-only", source: { kind: "kubeconfig" } })).toBe(
    "You set this, over its kubeconfig's read-only.",
  );
  expect(
    over({
      mode: "guarded",
      source: { kind: "environment", environment: "staging" },
    }),
  ).toBe("You set this, over the guarded default for Staging.");
  expect(describeSource({ kind: "kubeconfig" })).toContain("twigo.readOnly");
  expect(describeSource({ kind: "environment", environment: "staging" })).toBe(
    "The default for Staging.",
  );
  expect(describeSource({ kind: "unlisted" })).toContain("No source lists");
  expect(describeSource({ kind: "moved" })).toContain("another cluster");
  expect(describeSource({ kind: "unmarked" })).toContain(
    "Nobody has said what this context is",
  );
});

test("the countdown rounds up and stops at zero", () => {
  expect(countdown(15 * 60 * 1000)).toBe("15:00");
  expect(countdown(14 * 60 * 1000 + 1)).toBe("14:01");
  expect(countdown(61_000)).toBe("1:01");
  expect(countdown(1)).toBe("0:01");
  expect(countdown(-5)).toBe("0:00");
});

const QUARTER_HOUR = 15 * 60_000;

const PRODUCTION = context("prod-eu", {
  color: "red",
  access: ACCESS.production,
});

function protecting(): FakeBackend {
  const fake = threeSpaces();
  fake.action(plan({ question: "Unlock prod-eu?", confirm: "Unlock" }));
  fake.reply("context_relock", () => {
    fake.contexts(PRODUCTION);
    return null;
  });
  return fake;
}

const unlock = (fake: FakeBackend) => {
  act(() => {
    fake.contexts(
      context("prod-eu", {
        color: "red",
        access: unlocked(Date.now() + QUARTER_HOUR),
      }),
    );
  });
};

const LOCAL: ContextAccess = {
  mode: "read-write",
  source: { kind: "environment", environment: "local" },
  environment: "local",
  unlockedUntil: null,
};

const AT_ONCE = plan({ friction: { kind: "atOnce" } });

test("context keys follow the mode and an unlock", async () => {
  const fake = protecting();
  const workbench = await testWorkbench(fake);
  const { keys, commands, catalog, spaces } = workbench;
  const key = (name: string) => keys.lookup(null)(name);
  const lookup = () => keys.lookup(null);
  await act(() => Promise.resolve());
  expect(spaces.active?.id).toBe("prod-eu");
  expect(key("context.mode")).toBe("read-only");
  expect(key("context.readOnly")).toBe(true);
  expect(key("context.unlocked")).toBe(false);

  const asked = commands.execute(UNLOCK_CONTEXT, lookup());
  await confirmAsking(workbench);
  await act(() => asked);
  expect(fake.requests("command_plan")).toEqual([
    { action: "unlock", context: "prod-eu" },
  ]);
  unlock(fake);
  expect(key("context.mode")).toBe("guarded");
  expect(key("context.readOnly")).toBe(false);
  expect(key("context.unlocked")).toBe(true);
  expect(catalog.find("prod-eu")?.access.unlockedUntil).not.toBeNull();

  await act(() => commands.execute(RELOCK_CONTEXT, lookup()));
  expect(fake.requests("context_relock")).toEqual(["prod-eu"]);
  expect(key("context.mode")).toBe("read-only");
  expect(key("context.unlocked")).toBe(false);

  act(() => {
    spaces.select("dev");
  });
  expect(key("context.mode")).toBe("read-write");
  expect(key("context.readOnly")).toBe(false);
});

test("the relock the core sends by itself reaches the context keys", async () => {
  const fake = protecting();
  const workbench = await testWorkbench(fake);
  const { keys, commands } = workbench;
  const key = (name: string) => keys.lookup(null)(name);
  await act(() => Promise.resolve());
  const asked = commands.execute(UNLOCK_CONTEXT, keys.lookup(null));
  await confirmAsking(workbench);
  await act(() => asked);
  unlock(fake);
  expect(key("context.unlocked")).toBe(true);
  act(() => {
    fake.contexts(PRODUCTION);
  });
  expect(key("context.unlocked")).toBe(false);
  expect(key("context.readOnly")).toBe(true);
});

test("unlocking and relocking follow enablement, whatever the mode", async () => {
  const fake = protecting();
  const workbench = await testWorkbench(fake);
  const { commands, keys } = workbench;
  await act(() => Promise.resolve());
  const enabled = (id: string) => commands.enabled(id, keys.lookup(null));
  expect(enabled(UNLOCK_CONTEXT)).toBe(true);
  expect(enabled(RELOCK_CONTEXT)).toBe(false);
  unlock(fake);
  expect(enabled(UNLOCK_CONTEXT)).toBe(false);
  expect(enabled(RELOCK_CONTEXT)).toBe(true);
});

test("the mode command sets the mode outright, or asks and plans what was picked", async () => {
  const fake = threeSpaces();
  fake.action(
    AT_ONCE,
    undefined,
    (request) => request.action === "setMode" && request.context === "qa",
  );
  fake.action(plan({ id: 5 }));
  const workbench = await testWorkbench(fake);
  const { commands, keys, quickAccess } = workbench;
  await act(() => Promise.resolve());
  await act(() =>
    commands.execute(SET_CONTEXT_MODE, keys.lookup(null), {
      context: "qa",
      value: "guarded",
    }),
  );
  expect(fake.requests("command_plan")).toEqual([
    { action: "setMode", context: "qa", mode: "guarded" },
  ]);

  const asked = commands.execute(SET_CONTEXT_MODE, keys.lookup(null));
  await act(() => Promise.resolve());
  const pick = quickAccess.session?.pick;
  expect(pick?.items.map((item) => item.id)).toEqual([
    "read-write",
    "guarded",
    "read-only",
    "none",
  ]);
  act(() => {
    pick?.resolve(pick.items.find((item) => item.id === "read-write"));
  });
  await confirmAsking(workbench);
  await act(() => asked);
  expect(fake.requests("command_plan")).toEqual([
    { action: "setMode", context: "qa", mode: "guarded" },
    { action: "setMode", context: "prod-eu", mode: "read-write" },
  ]);
});

test("the palette's Default and None send no value, and the current None sends nothing", async () => {
  const fake = threeSpaces();
  fake.action(plan());
  const workbench = await testWorkbench(fake);
  const { commands, keys, catalog, quickAccess } = workbench;
  await act(() => Promise.resolve());
  const pickFrom = async (command: string, id: string, asks = false) => {
    const run = commands.execute(command, keys.lookup(null));
    await act(() => Promise.resolve());
    const pick = quickAccess.session?.pick;
    act(() => {
      pick?.resolve(pick.items.find((item) => item.id === id));
    });
    if (asks) await confirmAsking(workbench);
    await act(() => run);
  };

  await pickFrom(SET_CONTEXT_MODE, "guarded", true);
  await pickFrom(SET_CONTEXT_MODE, "none", true);
  await pickFrom(SET_CONTEXT_ENVIRONMENT, "none", true);
  expect(fake.requests("command_plan")).toEqual([
    { action: "setMode", context: "prod-eu", mode: "guarded" },
    { action: "setMode", context: "prod-eu", mode: null },
    { action: "setEnvironment", context: "prod-eu", environment: null },
  ]);

  act(() => {
    fake.contexts(
      context("prod-eu", {
        color: "red",
        access: { ...ACCESS.production, environment: null },
      }),
    );
  });
  expect(catalog.find("prod-eu")?.access.environment).toBeNull();
  await pickFrom(SET_CONTEXT_ENVIRONMENT, "none");
  expect(fake.requests("command_plan")).toHaveLength(3);
});

test("a space's menu offers the mode and the type", async () => {
  const { menus } = await testWorkbench();
  const commands = menus
    .groups("space/context")
    .flat()
    .map((item) => item.command);
  expect(commands).toContain(SET_CONTEXT_MODE);
  expect(commands).toContain(SET_CONTEXT_ENVIRONMENT);
});

test("before the catalog is read the commands are off, rather than doing nothing", async () => {
  const fake = createFake();
  fake.hold("contexts_watch");
  const state = await StateStore.load(fake, () => undefined);
  const workbench = new Workbench(
    fake,
    "mac",
    { id: "us", keys: {} },
    state,
    createFrames(),
    true,
  );
  registerCore(workbench);
  void workbench.catalog.watch();
  await act(() => workbench.spaces.load());
  const { commands, keys } = workbench;
  const enabled = (id: string) => commands.enabled(id, keys.lookup(null));
  expect(enabled(SET_CONTEXT_MODE)).toBe(false);
  expect(enabled(SET_CONTEXT_ENVIRONMENT)).toBe(false);
});

test("marking a context sets its colour from the type it is given", async () => {
  const fake = threeSpaces();
  fake.action(AT_ONCE);
  const workbench = await testWorkbench(fake);
  const { commands, keys, catalog, colors } = workbench;
  await act(() => Promise.resolve());
  expect(catalog.find("qa")?.access.environment).toBeNull();
  expect(colors.source("qa")).toBe("automatic");

  await act(() =>
    commands.execute(SET_CONTEXT_ENVIRONMENT, keys.lookup(null), {
      context: "qa",
      value: "production",
    }),
  );
  expect(fake.requests("command_plan")).toEqual([
    { action: "setEnvironment", context: "qa", environment: "production" },
  ]);
  act(() => {
    fake.contexts(context("qa", { access: ACCESS.production }));
  });
  expect(colors.of("qa")).toBe("red");
  expect(colors.source("qa")).toBe("environment");

  colors.choose("qa", "blue");
  expect(colors.of("qa")).toBe("blue");
  expect(colors.source("qa")).toBe("chosen");
});

test("a policy file that cannot be read makes every context read-only, and each says why in the file's reason", async () => {
  const fake = createFake();
  fake.contexts(
    context("dev", {
      access: {
        mode: "read-only",
        source: {
          kind: "policyFile",
          file: "/Library/Application Support/Twigo/policy.json",
          pattern: null,
          reason: "it is not JSON at line 3, column 1",
        },
        environment: null,
        unlockedUntil: null,
      },
    }),
  );
  const workbench = await testWorkbench(fake);
  const access = workbench.catalog.find("dev")?.access;
  expect(access?.mode).toBe("read-only");
  expect(access && describeAccess(access)).toBe(
    "/Library/Application Support/Twigo/policy.json cannot be read (it is not JSON at line 3, column 1), so every context is read-only until an admin fixes it and Twigo restarts.",
  );
});

test("a protection file that cannot be read makes every context read-only, says why and takes no change", async () => {
  const error = vi.spyOn(notify, "error");
  const fake = createFake();
  fake.contexts(
    context("dev", {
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
  fake.refuse(
    "command_plan",
    "protection.unreadable",
    "/data/protection.json cannot be read, so Twigo keeps read-only every context the policy file sets no mode for, and changes none",
  );
  const workbench = await testWorkbench(fake);
  const { commands, keys, catalog } = workbench;
  await act(() => Promise.resolve());
  const access = catalog.find("dev")?.access;
  expect(access?.mode).toBe("read-only");
  expect(access && describeAccess(access)).toContain(
    "protection.json, which holds the modes and types you set, cannot be read",
  );

  await act(() =>
    commands.execute(SET_CONTEXT_MODE, keys.lookup(null), {
      context: "dev",
      value: "read-write",
    }),
  );
  await act(() =>
    commands.execute(SET_CONTEXT_ENVIRONMENT, keys.lookup(null), {
      context: "dev",
      value: "development",
    }),
  );
  await act(() => commands.execute(UNLOCK_CONTEXT, keys.lookup(null)));
  expect(fake.requests("command_plan")).toEqual([
    { action: "setMode", context: "dev", mode: "read-write" },
    { action: "setEnvironment", context: "dev", environment: "development" },
    { action: "unlock", context: "prod-eu" },
  ]);
  expect(catalog.find("dev")?.access).toEqual(access);
  expect(error).toHaveBeenCalledTimes(3);
  for (const [message] of error.mock.calls) {
    expect(toastWords(message)).toContain("protection.json cannot be read");
  }
});

test("a policy file's entry cannot be changed and says who set it", async () => {
  const error = vi.spyOn(notify, "error");
  const fake = createFake();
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
  fake.refuse(
    "command_plan",
    "policy.file-sets-mode",
    "prod-* in /Library/Application Support/Twigo/policy.json sets this context's mode, which Twigo cannot change",
  );
  const workbench = await testWorkbench(fake);
  const { commands, keys, catalog } = workbench;
  await act(() => Promise.resolve());
  const source = catalog.find("prod-eu")?.access.source;
  expect(source?.kind).toBe("policyFile");

  await act(() =>
    commands.execute(SET_CONTEXT_MODE, keys.lookup(null), {
      context: "prod-eu",
      value: "read-write",
    }),
  );
  await act(() => commands.execute(UNLOCK_CONTEXT, keys.lookup(null)));
  expect(fake.requests("command_plan")).toEqual([
    { action: "setMode", context: "prod-eu", mode: "read-write" },
    { action: "unlock", context: "prod-eu" },
  ]);
  expect(catalog.find("prod-eu")?.access.mode).toBe("read-only");
  expect(error).toHaveBeenCalledTimes(2);
  for (const [message] of error.mock.calls) {
    expect(toastWords(message)).toContain("prod-*");
  }
});

test("a space's menu sets the mode and the type of that space", async () => {
  const fake = threeSpaces();
  fake.action(AT_ONCE);
  const { commands, keys, quickAccess } = await testWorkbench(fake);
  await act(() => Promise.resolve());
  const pickFrom = async (command: string, id: string) => {
    const run = commands.execute(command, keys.lookup(null), "dev");
    await act(() => Promise.resolve());
    const pick = quickAccess.session?.pick;
    act(() => {
      pick?.resolve(pick.items.find((item) => item.id === id));
    });
    await act(() => run);
  };
  await pickFrom(SET_CONTEXT_MODE, "read-only");
  await pickFrom(SET_CONTEXT_ENVIRONMENT, "staging");
  expect(fake.requests("command_plan")).toEqual([
    { action: "setMode", context: "dev", mode: "read-only" },
    { action: "setEnvironment", context: "dev", environment: "staging" },
  ]);
});

test("picking the guarded of an unlock in the palette leaves the unlock alone", async () => {
  const fake = protecting();
  const workbench = await testWorkbench(fake);
  const { commands, keys, quickAccess } = workbench;
  await act(() => Promise.resolve());
  unlock(fake);
  const run = commands.execute(SET_CONTEXT_MODE, keys.lookup(null));
  await act(() => Promise.resolve());
  const pick = quickAccess.session?.pick;
  act(() => {
    pick?.resolve(pick.items.find((item) => item.id === "guarded"));
  });
  await act(() => run);
  expect(fake.requests("command_plan")).toEqual([]);
});

test("picking the guarded of a context nobody marked plans it, as no mode is current there", async () => {
  const fake = threeSpaces();
  fake.action(AT_ONCE);
  const workbench = await testWorkbench(fake);
  const { commands, keys, quickAccess, spaces } = workbench;
  await act(() => spaces.open("qa"));
  const run = commands.execute(SET_CONTEXT_MODE, keys.lookup(null));
  await act(() => Promise.resolve());
  const pick = quickAccess.session?.pick;
  expect(pick?.items.map((item) => item.description)).not.toContain("Current");
  act(() => {
    pick?.resolve(pick.items.find((item) => item.id === "guarded"));
  });
  await act(() => run);
  expect(fake.requests("command_plan")).toEqual([
    { action: "setMode", context: "qa", mode: "guarded" },
  ]);
});

test("a person's None goes to Rust, and the context's colour follows the catalog once the type is gone", async () => {
  const fake = threeSpaces();
  fake.contexts(context("kind-local", { access: LOCAL }));
  fake.action(AT_ONCE);
  const { commands, keys, colors } = await testWorkbench(fake);
  await act(() => Promise.resolve());
  expect(colors.source("kind-local")).toBe("environment");
  await act(() =>
    commands.execute(SET_CONTEXT_ENVIRONMENT, keys.lookup(null), {
      context: "kind-local",
      value: null,
    }),
  );
  expect(fake.requests("command_plan")).toEqual([
    { action: "setEnvironment", context: "kind-local", environment: null },
  ]);
  act(() => {
    fake.contexts(context("kind-local", { access: ACCESS.unmarked }));
  });
  expect(colors.source("kind-local")).toBe("automatic");
});

test("an unlocked context says what it goes back to", () => {
  const source = { kind: "environment", environment: "production" } as const;
  expect(
    describeAccess(access({ source, mode: "guarded", unlockedUntil: 1000 })),
  ).toBe(
    "You unlocked it for now; then it is read-only again. The default for Production.",
  );
  expect(describeAccess(access({ source, mode: "read-only" }))).toBe(
    "The default for Production.",
  );
});
