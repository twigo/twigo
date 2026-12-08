import { act } from "@testing-library/react";
import type { ApprovalAsk, KeyboardLayout } from "@twigo/protocol";
import { createFake, createFrames, wire } from "@twigo/protocol/testing";
import { expect, test, vi } from "vitest";
import { createWorkbench, type Workbench } from "./services";

const US: KeyboardLayout = { id: "us", keys: {} };
const DVORAK: KeyboardLayout = {
  id: "dvorak",
  keys: {
    KeyN: { value: "b", withShift: "B", withAltGr: "", withShiftAltGr: "" },
  },
};

const sidebarKey = (workbench: Workbench) =>
  workbench.keybindings.primary("workbench.action.toggleSidebarVisibility")
    ?.presses[0].code;

test("a layout sent before the watch answers wins over its answer, and later ones follow", async () => {
  const fake = createFake();
  fake.reply("keyboard_layout_watch", (_request, stream) => {
    stream.push(DVORAK);
    return US;
  });
  const workbench = await act(() =>
    createWorkbench(fake, "mac", createFrames(), true),
  );
  expect(sidebarKey(workbench)).toBe("KeyN");
  fake.stream("keyboard_layout_watch").push(US);
  expect(sidebarKey(workbench)).toBe("KeyB");
});

test("the window follows the approval broker from startup", async () => {
  const fake = createFake();
  const ask: ApprovalAsk = {
    id: 1,
    context: "staging",
    process: "Terminal 1",
    command: null,
    verb: "patch",
    class: "write",
    target: "deployments/web in default",
    impersonate: null,
    detail: { kind: "delete", propagation: null },
    typed: false,
    lastingMinutes: 15,
    unmarked: false,
  };
  const workbench = await act(() =>
    createWorkbench(fake, "mac", createFrames(), true),
  );
  fake.stream("approvals_watch").push({ event: "asked", ask });
  expect(workbench.approvals.asks).toEqual([ask]);
});

test("the window follows the problems of Twigo's own files from the start", async () => {
  const fake = createFake();
  fake.reply("problems_watch", [
    wire("state.set-aside", "set aside"),
    wire("audit.off", "off"),
  ]);
  const workbench = await act(() =>
    createWorkbench(fake, "mac", createFrames(), true),
  );
  await vi.waitFor(() => {
    expect(workbench.problems.list.map(({ code }) => code)).toEqual([
      "state.set-aside",
      "audit.off",
    ]);
  });
});
