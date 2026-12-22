import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { testWorkbench } from "../fake";
import { inWorkbench } from "../testing";
import { ChordHint } from "./ChordHint";

afterEach(cleanup);

test("a chord that waits for its next key says the keys pressed", async () => {
  const workbench = await testWorkbench();
  workbench.commands.register({
    id: "test.go",
    title: "Go",
    category: "Test",
    run: () => undefined,
  });
  workbench.keybindings.register("core", [
    { key: "ctrl+k g", command: "test.go" },
  ]);
  render(<ChordHint />, { wrapper: inWorkbench(workbench) });
  const press = (code: string, key: string, ctrlKey = false) => {
    act(() => {
      workbench.keybindings.dispatch(
        new KeyboardEvent("keydown", { code, key, ctrlKey }),
      );
    });
  };
  expect(screen.queryByRole("status")).toBeNull();
  press("KeyK", "k", true);
  expect(screen.getByRole("status").textContent).toBe("⌃K then the next key…");
  press("KeyG", "g");
  expect(screen.queryByRole("status")).toBeNull();
});
