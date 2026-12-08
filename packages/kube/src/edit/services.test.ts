import { expect, test, vi } from "vitest";
import { testWorkbench } from "@twigo/workbench/fake";
import { createEdits } from "./services";

test("an editor that closes keeps its copy", async () => {
  const workbench = await testWorkbench();
  const onClose = vi.spyOn(workbench.editors, "onClose");
  const edits = createEdits(workbench);
  const listener = onClose.mock.calls[0]?.[0];
  if (!listener) throw new Error("the edits do not listen for a close");

  const uri = "twigo://dev/object//v1/configmaps/default/settings";
  edits.copies.edit(uri, "data: {}\n", {
    space: "dev",
    base: "{}",
    lock: "7",
  });
  listener(uri);
  expect(edits.copies.get(uri)?.text).toBe("data: {}\n");
});
