import { expect, test, vi } from "vitest";
import { createFake, space } from "@twigo/protocol/testing";
import { testWorkbench, threeSpaces } from "@twigo/workbench/fake";
import { installAgentFocus } from "./focus";

const window = vi.hoisted(() => ({
  unminimize: vi.fn<() => Promise<void>>(),
  setFocus: vi.fn<() => Promise<void>>(),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => window,
}));

test("an agent's open restores the window and then focuses it, each time, and a refusal is reported", async () => {
  window.unminimize.mockResolvedValue(undefined);
  window.setFocus.mockResolvedValue(undefined);
  const fake = threeSpaces(createFake());
  const workbench = await testWorkbench(fake);
  await workbench.agents.watch();
  installAgentFocus(workbench);
  const open = () => {
    fake.stream("agents_watch").push({
      event: "open",
      space: space("dev"),
      address: "twigo://dev/list/v1/pods",
    });
  };
  workbench.editors.register({
    id: "test.list",
    kind: "list",
    title: () => "list",
    component: () => null,
  });
  open();
  await vi.waitFor(() => {
    expect(window.setFocus).toHaveBeenCalledTimes(1);
  });
  expect(window.unminimize.mock.invocationCallOrder[0]).toBeLessThan(
    window.setFocus.mock.invocationCallOrder[0] ?? 0,
  );
  open();
  await vi.waitFor(() => {
    expect(window.setFocus).toHaveBeenCalledTimes(2);
  });

  const report = vi.spyOn(workbench, "report");
  window.setFocus.mockRejectedValue(new Error("no permission"));
  open();
  await vi.waitFor(() => {
    expect(report).toHaveBeenCalledTimes(1);
  });
});
