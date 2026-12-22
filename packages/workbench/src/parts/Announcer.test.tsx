import { act, cleanup, render, screen } from "@testing-library/react";
import { Bot } from "lucide-react";
import { afterEach, expect, test } from "vitest";
import { Changes } from "../changes";
import { testWorkbench, threeSpaces } from "../fake";
import type { SpaceConnection } from "../spaces/status";
import type { Wait } from "../waits/service";
import { WorkbenchView } from "../WorkbenchView";

afterEach(cleanup);

test("a screen reader hears how the active cluster is reached, and what comes to wait, from one region that stays", async () => {
  const workbench = await testWorkbench(threeSpaces());
  const changes = new Changes();
  const connections: Record<string, SpaceConnection> = {
    "prod-eu": { tone: "warn", label: "Connecting" },
    staging: { tone: "ok", label: "Connected" },
  };
  let asks: readonly Wait[] = [];
  workbench.spaceStatus.register({
    changes,
    status: (space) => connections[space],
  });
  workbench.waits.register({
    order: 1,
    changes: [changes],
    waits: () => asks,
  });
  render(<WorkbenchView workbench={workbench} />);
  const region = screen.getByText("prod-eu: Connecting").parentElement;
  const said = () =>
    [...(region?.children ?? [])].map(({ textContent }) => textContent);
  expect(region?.getAttribute("role")).toBe("status");
  expect(said()).toEqual(["prod-eu: Connecting"]);

  asks = [{ id: "a", icon: Bot, text: "An agent asks" }];
  connections["prod-eu"] = {
    tone: "warn",
    label: "Reconnecting: Connection refused",
    trouble: "reconnecting",
  };
  act(() => {
    changes.emit();
  });
  expect(said()).toEqual(["prod-eu: reconnecting", "An agent asks"]);

  act(() => {
    workbench.spaces.select("staging");
  });
  expect(said()).toEqual(["staging: Connected", "An agent asks"]);
  expect(region?.isConnected).toBe(true);
});
