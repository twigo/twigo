import { act } from "@testing-library/react";
import { expect, test } from "vitest";
import { testWorkbench, threeSpaces } from "./fake";
import type { Workbench } from "./services";

const enabled = (workbench: Workbench, command: string) =>
  workbench.commands.enabled(command, workbench.keys.lookup(null));

test("selectSpaceN selects the Nth space and is enabled while there is one", async () => {
  const workbench = await testWorkbench(threeSpaces());
  expect(enabled(workbench, "workbench.action.selectSpace3")).toBe(true);
  expect(enabled(workbench, "workbench.action.selectSpace4")).toBe(false);

  await act(() =>
    workbench.commands.execute(
      "workbench.action.selectSpace2",
      workbench.keys.lookup(null),
    ),
  );
  expect(workbench.spaces.active?.id).toBe("staging");

  await act(() => workbench.spaces.open("qa"));
  expect(enabled(workbench, "workbench.action.selectSpace4")).toBe(true);
  expect(enabled(workbench, "workbench.action.selectSpace5")).toBe(false);
});
