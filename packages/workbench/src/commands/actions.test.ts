import { act } from "@testing-library/react";
import { Trash2 } from "lucide-react";
import { expect, test, vi } from "vitest";
import { testWorkbench, threeSpaces } from "../fake";

async function withScale() {
  const workbench = await testWorkbench(threeSpaces());
  workbench.keys.registry.register([
    { key: "resource.kind", type: "string", description: "The kind." },
    {
      key: "resource.selected",
      type: "boolean",
      description: "A row is selected.",
    },
    {
      key: "resource.capability.*",
      type: "boolean",
      description: "A capability.",
    },
  ]);
  const run = vi.fn();
  workbench.commands.register({
    id: "scale",
    title: "Scale…",
    category: "Resource",
    enablement: "resource.selected",
    requires: [
      { when: "resource.capability.patch", reason: "You may not patch it" },
      { when: "resource.capability.scale", reason: "You may not scale it" },
    ],
    sends: "write",
    run,
  });
  workbench.commands.register({
    id: "delete",
    title: "Delete",
    category: "Resource",
    icon: Trash2,
    danger: true,
    sends: "write",
    run,
  });
  workbench.commands.register({
    id: "logs",
    title: "Logs",
    category: "Resource",
    run,
  });
  workbench.menus.append("resource/details", {
    command: "logs",
    group: "navigation",
    pin: "resource.kind == Pod",
  });
  workbench.menus.append("resource/details", {
    command: "scale",
    group: "5_actions",
    pin: "true",
  });
  workbench.menus.append("resource/details", {
    command: "delete",
    group: "9_delete",
  });
  return { workbench, run };
}

test("a menu's actions say which are pinned, why one cannot run, and which destroys", async () => {
  const { workbench } = await withScale();
  act(() => {
    workbench.spaces.select("dev");
  });
  const base = workbench.keys.lookup(null);
  const lookup = workbench.keys.overlay(base, {
    "resource.kind": "Pod",
    "resource.selected": true,
    "resource.capability.patch": true,
    "resource.capability.scale": false,
  });
  const [logs, scale, remove] = workbench.actions("resource/details", lookup);
  expect(logs?.[0]).toMatchObject({ id: "logs", pinned: true });
  expect(scale?.[0]).toMatchObject({
    id: "scale",
    pinned: true,
    disabled: true,
    reason: "You may not scale it",
  });
  expect(scale?.[0]?.locked).toBeUndefined();
  expect(remove?.[0]).toMatchObject({ id: "delete", danger: true });
  expect(remove?.[0]?.pinned).toBeUndefined();
  expect(remove?.[0]?.locked).toBeUndefined();

  const node = workbench.keys.overlay(lookup, { "resource.kind": "Node" });
  expect(workbench.actions("resource/details", node)[0]?.[0]?.pinned).toBe(
    undefined,
  );
  expect(
    workbench.commands.enabled(
      "scale",
      workbench.keys.overlay(lookup, { "resource.capability.scale": true }),
    ),
  ).toBe(true);
});

test("on a read-only context what sends a write is locked and still runs, what sends nothing is not, and what cannot run says its own reason", async () => {
  const { workbench, run } = await withScale();
  act(() => {
    workbench.spaces.select("prod-eu");
  });
  const base = workbench.keys.lookup(null);
  const allowed = workbench.keys.overlay(base, {
    "resource.selected": true,
    "resource.capability.patch": true,
    "resource.capability.scale": true,
  });
  const [[logs] = [], [scale] = [], [remove] = []] = workbench.actions(
    "resource/details",
    allowed,
  );
  expect(logs).toMatchObject({ id: "logs", disabled: false });
  expect(logs?.locked).toBeUndefined();
  expect(logs?.reason).toBeUndefined();
  expect(scale).toMatchObject({
    locked: true,
    disabled: false,
    reason: "prod-eu is read-only",
  });
  expect(remove).toMatchObject({
    locked: true,
    reason: "prod-eu is read-only",
  });
  scale?.run();
  await vi.waitFor(() => {
    expect(run).toHaveBeenCalledOnce();
  });

  const refused = workbench.keys.overlay(allowed, {
    "resource.capability.patch": false,
  });
  const [, [held] = []] = workbench.actions("resource/details", refused);
  expect(held).toMatchObject({
    disabled: true,
    reason: "You may not patch it",
  });
  expect(held?.locked).toBeUndefined();
});
