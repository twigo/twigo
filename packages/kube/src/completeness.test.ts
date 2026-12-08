import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { createFake } from "@twigo/protocol/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { firstPresses } from "@twigo/workbench/testing";
import dvorak from "../../../crates/twigo-keyboard/layouts/dvorak.json";
import french from "../../../crates/twigo-keyboard/layouts/french.json";
import german from "../../../crates/twigo-keyboard/layouts/german.json";
import ukrainian from "../../../crates/twigo-keyboard/layouts/ukrainian.json";
import us from "../../../crates/twigo-keyboard/layouts/us.json";
import { markKeys } from "./rollout/keys";
import {
  parseWhen,
  keysOf,
  type Lookup,
  type Platform,
  type Workbench,
} from "@twigo/workbench";
import type { Forward } from "@twigo/protocol";
import { forward, stopped } from "../test/forward";
import { createEdits, editKeys } from "./edit/services";
import { forwardKeys, withForward } from "./forward/keys";
import { registerKube } from "./register";
import { rolloutKeys } from "./rollout/keys";
import { ROW_STATE_KEYS } from "./rowState";

const COMMAND = /^[a-z][A-Za-z0-9]*(\.[a-z][A-Za-z0-9]*)+$/;
const VIEW = /^[a-z][a-z0-9]*(-[a-z0-9]+)*$/;

async function app(platform?: Platform): Promise<Workbench> {
  const workbench = await testWorkbench(createFake(), platform);
  registerKube(workbench);
  return workbench;
}

function readBy(workbench: Workbench): string[] {
  const { commands, menus, views, keybindings } = workbench;
  const whens = [
    ...commands
      .all()
      .flatMap(({ enablement, requires }) => [
        ...(enablement === undefined ? [] : [enablement]),
        ...(requires ?? []).map(({ when }) => when),
      ]),
    ...menus
      .ids()
      .flatMap((menu) => menus.groups(menu).flat())
      .flatMap(({ when, pin }) => [
        ...(when === undefined ? [] : [when]),
        ...(pin === undefined ? [] : [pin]),
      ]),
    ...views.whens(),
  ];
  return [
    ...whens.flatMap((when) => keysOf(parseWhen(when))),
    ...(["core", "builtin", "extension"] as const).flatMap((weight) =>
      keybindings
        .rules(weight)
        .flatMap(({ when }) => (when === undefined ? [] : keysOf(when))),
    ),
  ];
}

test("every context key a built-in when reads is registered", async () => {
  const workbench = await app();
  const read = [...new Set(readBy(workbench))];
  expect(read.length).toBeGreaterThan(60);
  expect(read.filter((key) => !workbench.keys.registry.get(key))).toEqual([]);
});

test("every context key that a family answers is registered", async () => {
  const workbench = await app();
  const edits = createEdits(workbench);
  const uri = "twigo://dev/object//v1/configmaps/default/settings";
  const answered = [
    ...Object.keys(editKeys(edits, uri)),
    ...Object.keys(rolloutKeys(edits, uri)),
    ...Object.keys(markKeys("page", 1)),
    ...Object.keys(forwardKeys(forward())),
    ...ROW_STATE_KEYS,
  ];
  expect(answered.length).toBeGreaterThan(25);
  expect(answered.filter((key) => !workbench.keys.registry.get(key))).toEqual(
    [],
  );
});

test("every built-in binding and menu item names a registered command", async () => {
  const workbench = await app();
  const { commands, menus, keybindings } = workbench;
  const named = [
    ...(["core", "builtin", "extension"] as const).flatMap((weight) =>
      keybindings.rules(weight).map(({ command }) => command),
    ),
    ...menus
      .ids()
      .flatMap((menu) => menus.groups(menu).flat())
      .map(({ command }) => command),
  ];
  expect(named.length).toBeGreaterThan(150);
  expect(named.filter((id) => !commands.get(id))).toEqual([]);
});

test("the forward commands are public, and the palette offers them only where a forward is in hand, Open only from the Port forwards view", async () => {
  const workbench = await app();
  const own = [
    "k8s.forward.openTab",
    "k8s.forward.openInBrowser",
    "k8s.forward.copyAddress",
    "k8s.forward.stop",
    "k8s.forward.start",
    "k8s.forward.changeLocal",
    "k8s.forward.remove",
  ];
  const found = own.map((id) => workbench.commands.get(id));
  expect(found.every((command) => command && !command.internal)).toBe(true);
  const provider = workbench.quickAccess.resolve(">")?.provider;
  const offered = async (lookup: Lookup) =>
    (await provider?.items("", { lookup }))
      ?.map(({ id }) => id)
      .filter((id) => own.includes(id))
      .sort();
  const without = (...ids: string[]) =>
    own.filter((id) => !ids.includes(id)).sort();
  const inView = (live: Forward) =>
    workbench.keys.overlay(withForward(workbench.keys, live), {
      forwardsFocus: true,
    });
  expect(await offered(workbench.keys.lookup(null))).toEqual([]);
  expect(await offered(withForward(workbench.keys, forward()))).toEqual(
    without("k8s.forward.start", "k8s.forward.openTab"),
  );
  expect(await offered(inView(forward()))).toEqual(
    without("k8s.forward.start"),
  );
  expect(await offered(inView(stopped(forward())))).toEqual(
    without("k8s.forward.stop", "k8s.forward.openInBrowser"),
  );
});

test("every command id has the shape of a dotted camelCase name", async () => {
  const { commands } = await app();
  expect(
    commands
      .all()
      .map(({ id }) => id)
      .filter((id) => !COMMAND.test(id)),
  ).toEqual([]);
});

test("every view id is lower case with hyphens", async () => {
  const { views } = await app();
  const ids = views.allViews().map(({ id }) => id);
  expect(ids.length).toBeGreaterThan(1);
  expect(ids.filter((id) => !VIEW.test(id))).toEqual([]);
});

function publicKeys(): string {
  const architecture = readFileSync(
    join(import.meta.dirname, "../../../docs/ARCHITECTURE.md"),
    "utf8",
  );
  return architecture.slice(
    architecture.indexOf("The public keys:"),
    architecture.indexOf("### 5.2 Keybindings"),
  );
}

test("ARCHITECTURE 5.1 lists every public context key", async () => {
  const { keys } = await app();
  const section = publicKeys();
  const shown = keys.registry.all().filter(({ internal }) => !internal);
  expect(shown.length).toBeGreaterThan(70);
  expect(
    shown
      .map(({ key }) => key)
      .filter((key) => !section.includes(`\`${key}\``)),
  ).toEqual([]);
});

test("ARCHITECTURE 5.1's list of public keys names no internal key, a member of an internal family included", async () => {
  const { keys } = await app();
  const named = [...publicKeys().matchAll(/`([^`]+)`/g)].map(
    (found) => found[1] ?? "",
  );
  expect(named.length).toBeGreaterThan(70);
  expect(named.filter((name) => keys.registry.get(name)?.internal)).toEqual([]);
});

test.each<Platform>(["mac", "linux", "win"])(
  "on %s the terminal's keys, which stay on the physical Backquote, share their first press with no other built-in binding on any recorded layout",
  async (platform) => {
    const workbench = await app(platform);
    const terminal = ["k8s.terminal.new", "k8s.terminal.toggle"];
    for (const [name, layout] of Object.entries({
      us,
      german,
      french,
      ukrainian,
      dvorak,
    })) {
      const presses = firstPresses(workbench, layout);
      const own = presses.filter(({ command }) => terminal.includes(command));
      expect(own.length, name).toBe(2);
      expect(new Set(own.map(({ press }) => press)).size, name).toBe(2);
      const others = presses.filter(
        ({ command }) => !terminal.includes(command),
      );
      expect(others.length, name).toBeGreaterThan(60);
      expect(
        others.filter(({ press }) => own.some((mine) => mine.press === press)),
        name,
      ).toEqual([]);
    }
  },
);
