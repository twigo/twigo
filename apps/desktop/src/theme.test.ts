import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createFake, settings } from "@twigo/protocol/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { startTheme } from "./theme";

const host = vi.hoisted(() => ({
  app: false,
  setTheme: vi.fn<(theme: "light" | "dark" | null) => Promise<void>>(),
}));

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  isTauri: () => host.app,
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ setTheme: host.setTheme }),
}));

const system = { matches: false, listeners: new Set<() => void>() };

beforeEach(() => {
  system.matches = false;
  system.listeners.clear();
  vi.stubGlobal("matchMedia", () => ({
    get matches() {
      return system.matches;
    },
    addEventListener: (_type: string, listener: () => void) =>
      system.listeners.add(listener),
  }));
  host.setTheme.mockResolvedValue(undefined);
});

afterEach(() => {
  vi.unstubAllGlobals();
  host.app = false;
  host.setTheme.mockReset();
  document.documentElement.classList.remove("dark");
});

const isDark = () => document.documentElement.classList.contains("dark");

function turnSystem(dark: boolean) {
  system.matches = dark;
  for (const listener of system.listeners) listener();
}

async function started(theme: "system" | "light" | "dark") {
  const fake = createFake();
  fake.reply("settings_watch", (_request, stream) => {
    stream.push(settings({ "workbench.colorTheme": theme }));
    return null;
  });
  const workbench = await testWorkbench(fake);
  const send = (next: "system" | "light" | "dark") => {
    fake
      .stream("settings_watch")
      .push(settings({ "workbench.colorTheme": next }));
  };
  return { workbench, send };
}

test("before the workbench exists the page follows the system", () => {
  startTheme();
  expect(isDark()).toBe(false);
  turnSystem(true);
  expect(isDark()).toBe(true);
  turnSystem(false);
  expect(isDark()).toBe(false);
});

test("a setting of light or dark holds the page against the system, and system follows it again", async () => {
  const install = startTheme();
  turnSystem(true);
  const { workbench, send } = await started("light");
  install(workbench);
  expect(isDark()).toBe(false);

  turnSystem(false);
  send("dark");
  expect(isDark()).toBe(true);
  turnSystem(true);
  expect(isDark()).toBe(true);

  send("system");
  expect(isDark()).toBe(true);
  turnSystem(false);
  expect(isDark()).toBe(false);
});

test("in a browser no window is told", async () => {
  const install = startTheme();
  const { workbench, send } = await started("dark");
  install(workbench);
  send("light");
  await new Promise((resolve) => setTimeout(resolve));
  expect(host.setTheme).not.toHaveBeenCalled();
});

test("in the app the window takes the setting once and again at each change, system as none", async () => {
  host.app = true;
  const install = startTheme();
  const { workbench, send } = await started("dark");
  install(workbench);
  send("dark");
  send("light");
  send("system");
  await vi.waitFor(() => {
    expect(host.setTheme.mock.calls).toEqual([["dark"], ["light"], [null]]);
  });
});
