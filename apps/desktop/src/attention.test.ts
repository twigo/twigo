import { UserAttentionType } from "@tauri-apps/api/window";
import { expect, test, vi } from "vitest";
import { createFake, space } from "@twigo/protocol/testing";
import { testWorkbench, threeSpaces } from "@twigo/workbench/fake";
import { installAgentAttention } from "./attention";

const window = vi.hoisted(() => ({
  requestUserAttention: vi.fn<(type: number) => Promise<void>>(),
  setFocus: vi.fn<() => Promise<void>>(),
  unminimize: vi.fn<() => Promise<void>>(),
  show: vi.fn<() => Promise<void>>(),
}));

vi.mock("@tauri-apps/api/window", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/window")>()),
  getCurrentWindow: () => window,
}));

test("an agent's open asks for the person's attention once each time and never takes the window, and a refusal is reported", async () => {
  window.requestUserAttention.mockResolvedValue(undefined);
  const fake = threeSpaces(createFake());
  const workbench = await testWorkbench(fake);
  await workbench.agents.watch();
  installAgentAttention(workbench);
  const open = () => {
    fake.stream("agents_watch").push({
      event: "open",
      space: space("dev"),
      opening: {
        kind: "list",
        gvr: { group: "", version: "v1", resource: "pods" },
        namespaces: [],
      },
      label: "Claude Code",
    });
  };
  workbench.agentOpens.registerAddress(
    (space) => `twigo://${space}/list/v1/pods`,
  );
  workbench.editors.register({
    id: "test.list",
    kind: "list",
    title: () => "list",
    component: () => null,
  });
  open();
  await vi.waitFor(() => {
    expect(window.requestUserAttention).toHaveBeenCalledTimes(1);
  });
  expect(window.requestUserAttention).toHaveBeenLastCalledWith(
    UserAttentionType.Informational,
  );
  open();
  await vi.waitFor(() => {
    expect(window.requestUserAttention).toHaveBeenCalledTimes(2);
  });
  expect(window.setFocus).not.toHaveBeenCalled();
  expect(window.unminimize).not.toHaveBeenCalled();
  expect(window.show).not.toHaveBeenCalled();

  const report = vi.spyOn(workbench, "report");
  window.requestUserAttention.mockRejectedValue(new Error("no permission"));
  open();
  await vi.waitFor(() => {
    expect(report).toHaveBeenCalledTimes(1);
  });
});
