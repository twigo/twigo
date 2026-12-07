import { createElement } from "react";
import { act, cleanup, render } from "@testing-library/react";
import { expect, test } from "vitest";
import {
  ACCESS,
  context,
  createFake,
  space,
  wire,
  type FakeBackend,
} from "@twigo/protocol/testing";
import { Changes } from "../changes";
import { BROKEN_FILE, LOCKED_FILE, testWorkbench } from "../fake";
import { WorkbenchView } from "../WorkbenchView";
import type { QuickAccessContext, QuickPickItem } from "./registry";

const NOWHERE: QuickAccessContext = { lookup: () => undefined };

function catalog(): FakeBackend {
  const fake = createFake();
  fake.contexts(
    context("prod-eu", {
      color: "red",
      access: ACCESS.production,
      server: "https://4f2a9c1e7b.gr7.eu-west-1.eks.amazonaws.com",
    }),
    context("staging", { color: "orange", access: ACCESS.staging }),
    context("dev", { color: "green" }),
    context("qa", {
      server: "https://qa.internal:6443",
      access: ACCESS.unmarked,
    }),
    context("analytics", { namespace: "batch" }),
    context("kind-local", { source: "~/.kube/kind.yaml" }),
  );
  fake.reply("spaces_list", [space("prod-eu"), space("staging"), space("dev")]);
  fake.reply("space_open", (name) => space(name));
  return fake;
}

async function items(prefix: string, filter = "", at = NOWHERE) {
  const workbench = await testWorkbench(catalog());
  const resolved = workbench.quickAccess.resolve(prefix + filter);
  if (!resolved) throw new Error(`no provider for ${prefix}`);
  const found = await resolved.provider.items(resolved.filter, at);
  return { workbench, found, provider: resolved.provider };
}

const labels = (found: readonly QuickPickItem[]) =>
  found.map((item) => item.label);

test("> lists enabled commands with their keys and filters them", async () => {
  const { found } = await items(">");
  const toggle = found.find(
    (item) => item.id === "workbench.action.toggleSidebarVisibility",
  );
  expect(toggle).toMatchObject({
    label: "View: Toggle Primary Side Bar",
    keybinding: { label: "⌘B", shortcut: "Meta+B" },
  });
  expect(
    found.some((item) => item.id === "workbench.action.closeActiveEditor"),
  ).toBe(false);
  const { found: some } = await items(">", "panel");
  expect(labels(some)).toContain("View: Toggle Panel");
  expect(labels(some)).not.toContain("Go: Show All Commands");
});

test("> hides what a commandPalette item hides", async () => {
  const workbench = await testWorkbench(createFake());
  workbench.menus.append("commandPalette", {
    command: "workbench.action.togglePanel",
    when: "false",
  });
  const resolved = workbench.quickAccess.resolve(">");
  const found = (await resolved?.provider.items("", NOWHERE)) ?? [];
  expect(found.some((item) => item.id === "workbench.action.togglePanel")).toBe(
    false,
  );
});

test("> leaves out an internal command", async () => {
  const workbench = await testWorkbench(createFake());
  workbench.commands.register({
    id: "test.internal",
    title: "Internal",
    category: "Test",
    internal: true,
    run: () => undefined,
  });
  const resolved = workbench.quickAccess.resolve(">");
  const found = (await resolved?.provider.items("", NOWHERE)) ?? [];
  expect(found.some((item) => item.id === "test.internal")).toBe(false);
  expect(workbench.commands.get("test.internal")).toBeDefined();
});

test("> puts what ran last first and remembers it in the backend", async () => {
  const fake = createFake();
  const workbench = await testWorkbench(fake);
  const resolved = workbench.quickAccess.resolve(">");
  if (!resolved) throw new Error("no provider for >");
  const { provider } = resolved;
  const panel = {
    id: "workbench.action.togglePanel",
    label: "View: Toggle Panel",
  };
  await act(() => provider.accept(panel, "", NOWHERE));
  const found = await provider.items("", NOWHERE);
  expect(found[0]?.id).toBe("workbench.action.togglePanel");
  expect(workbench.spaces.state("prod-eu").parts.panel.visible).toBe(true);
  await workbench.state.settled();
  const stored = fake
    .requests("state_set")
    .flat()
    .filter(({ key }) => key === "quickaccess/history");
  expect(stored[stored.length - 1]).toEqual({
    space: null,
    key: "quickaccess/history",
    value: JSON.stringify({
      version: 1,
      value: ["workbench.action.togglePanel"],
    }),
  });
});

test("> forgets a command that no longer exists when it remembers the next", async () => {
  const fake = createFake();
  const workbench = await testWorkbench(fake);
  const gone = workbench.commands.register({
    id: "test.gone",
    title: "Gone",
    category: "Test",
    run: () => undefined,
  });
  const resolved = workbench.quickAccess.resolve(">");
  if (!resolved) throw new Error("no provider for >");
  const { provider } = resolved;
  await act(() =>
    provider.accept({ id: "test.gone", label: "Test: Gone" }, "", NOWHERE),
  );
  gone();
  await act(() =>
    provider.accept(
      { id: "workbench.action.togglePanel", label: "View: Toggle Panel" },
      "",
      NOWHERE,
    ),
  );
  await workbench.state.settled();
  const stored = fake
    .requests("state_set")
    .flat()
    .filter(({ key }) => key === "quickaccess/history");
  expect(stored[stored.length - 1]?.value).toBe(
    JSON.stringify({
      version: 1,
      value: ["workbench.action.togglePanel"],
    }),
  );
});

test("ctx lists the open spaces, then the other contexts by the file that defines them, in their colours", async () => {
  const { found, workbench, provider } = await items("ctx ");
  expect(found.map((item) => [item.group, item.label])).toEqual([
    ["Open spaces", "prod-eu"],
    ["Open spaces", "staging"],
    ["Open spaces", "dev"],
    ["~/.kube/config", "qa"],
    ["~/.kube/config", "analytics"],
    ["~/.kube/kind.yaml", "kind-local"],
  ]);
  expect(found[0]).toMatchObject({
    tile: { name: "prod-eu", color: "red" },
    description: "4f2a9c1e7b.gr7.eu-west-1.eks.amazonaws.com",
    keybinding: { label: "⌘1", shortcut: "Meta+1" },
  });
  expect(found[3]).toMatchObject({
    tile: { name: "qa", color: workbench.colors.of("qa") },
    description: "qa.internal:6443",
  });
  expect(found[3]?.keybinding).toBeUndefined();
  workbench.colors.choose("qa", "purple");
  const again = await provider.items("", NOWHERE);
  expect(again.find((item) => item.label === "qa")?.tile).toEqual({
    name: "qa",
    color: "purple",
  });
  expect(provider.acceptLabel).toBe("Switch");
  const local = found.find((item) => item.label === "kind-local");
  if (!local) throw new Error("no kind-local");
  await act(() => provider.accept(local, "", NOWHERE));
  expect(workbench.spaces.active?.id).toBe("kind-local");
});

test("ctx says each open space's connection, the version alone while connected", async () => {
  const { workbench, provider } = await items("ctx ");
  workbench.spaceStatus.register({
    changes: new Changes(),
    status: (space) =>
      (
        ({
          "prod-eu": { tone: "ok", label: "Connected", version: "v1.33.4" },
          staging: { tone: "warn", label: "Reconnecting", version: "v1.35.2" },
        }) as const
      )[space],
  });
  const found = await provider.items("", NOWHERE);
  expect(found.slice(0, 3).map((item) => item.state)).toEqual([
    { tone: "ok", label: "v1.33.4" },
    { tone: "warn", label: "Reconnecting" },
    undefined,
  ]);
});

async function contexts(fake: FakeBackend) {
  const workbench = await testWorkbench(fake);
  const resolved = workbench.quickAccess.resolve("ctx ");
  if (!resolved) throw new Error("no ctx provider");
  return resolved.provider.items(resolved.filter, NOWHERE);
}

function failing(): FakeBackend {
  const fake = catalog();
  const contexts = fake.contexts(
    context("orphan", {
      access: ACCESS.unmarked,
      problem: wire(
        "context.missing-user",
        'no kubeconfig defines the user "orphan-admin"',
      ),
    }),
  );
  fake.reply("contexts_watch", {
    contexts: [...contexts],
    failures: [BROKEN_FILE, LOCKED_FILE],
  });
  return fake;
}

test("ctx says a context's problem in its words on its row, and the context may still be chosen", async () => {
  const found = await contexts(failing());
  const orphan = found.find(({ id }) => id === "context:orphan");
  expect(orphan?.state).toMatchObject({ tone: "warn" });
  expect(orphan?.code).toBe("context.missing-user");
  expect(orphan?.state?.label).toContain(
    'no kubeconfig defines the user "orphan-admin"',
  );
  expect(orphan?.disabled).toBeUndefined();
});

test("ctx lists a file that failed as a group of its own with one row that cannot be chosen, under its name from ~", async () => {
  const found = await contexts(failing());
  const broken = found.filter(({ group }) => group === "~/.kube/broken.yaml");
  expect(broken).toEqual([
    expect.objectContaining({
      label:
        "The file cannot be parsed: expected sequence start at line 7, column 10",
      code: "kubeconfig.unparsable",
      iconTone: "warn",
      disabled: true,
    }),
  ]);
  expect(
    found.find(({ group }) => group === "~/.kube/work/locked.yaml"),
  ).toMatchObject({ code: "kubeconfig.unreadable", disabled: true });
});

test("ctx of a catalog that lost no file has no row that cannot be chosen, and a good file's rows say no problem", async () => {
  const found = await contexts(catalog());
  expect(found.some(({ disabled }) => disabled)).toBe(false);
  expect(
    found.find(({ id }) => id === "context:kind-local"),
  ).not.toHaveProperty("state");
});

test("ctx keeps its sections in order as it filters, best first in each", async () => {
  const { provider } = await items("ctx ");
  const found = await provider.items("l", NOWHERE);
  expect(found.map((item) => [item.group, item.label])).toEqual([
    ["~/.kube/config", "analytics"],
    ["~/.kube/kind.yaml", "kind-local"],
  ]);
  expect(found[1]?.matches).toEqual([{ start: 5, end: 6 }]);
  const some = await provider.items("a", NOWHERE);
  expect(some.map((item) => [item.group, item.label])).toEqual([
    ["Open spaces", "staging"],
    ["~/.kube/config", "analytics"],
    ["~/.kube/config", "qa"],
    ["~/.kube/kind.yaml", "kind-local"],
  ]);
});

test("? lists the prefixes and the bound commands", async () => {
  const { found } = await items("?");
  const prefixes = found
    .filter((item) => item.group === "Prefixes")
    .map((item) => item.label);
  expect(prefixes).toEqual(expect.arrayContaining([">", "ctx ", "@"]));
  expect(
    found.find((item) => item.label === "Go: Show All Commands"),
  ).toMatchObject({
    group: "Keybindings",
    keybinding: { label: "⇧⌘P", shortcut: "Shift+Meta+P" },
  });
});

test("@ lists the symbols the active editor publishes", async () => {
  const { workbench, provider } = await items("@");
  expect(await provider.items("", NOWHERE)).toEqual([]);
  let revealed = "";
  workbench.editors.register({
    id: "test",
    kind: "note",
    title: () => "note",
    component: () => null,
  });
  render(createElement(WorkbenchView, { workbench }));
  act(() => {
    workbench.editors.open("twigo://prod-eu/note/a");
  });
  workbench.editors.publishSymbols("twigo://prod-eu/note/a", [
    { label: "metadata", reveal: () => (revealed = "metadata") },
    { label: "spec", detail: "line 12", reveal: () => (revealed = "spec") },
  ]);
  const found = await provider.items("spe", NOWHERE);
  expect(found).toEqual([
    {
      id: "1",
      label: "spec",
      description: "line 12",
      matches: [{ start: 0, end: 3 }],
    },
  ]);
  await provider.accept(found[0] ?? { id: "", label: "" }, "spe", NOWHERE);
  expect(revealed).toBe("spec");
  cleanup();
});
