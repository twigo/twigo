import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { Checkbox } from "./checkbox";

afterEach(() => {
  cleanup();
});

test("its label names it and presses it, and one that is neither on nor off goes on", () => {
  const onChange = vi.fn();
  const boxes = (checked: boolean | null) => (
    <label>
      <Checkbox checked={checked} onChange={onChange} />
      Prune
    </label>
  );
  const { rerender } = render(boxes(null));
  const box = screen.getByRole("checkbox", { name: "Prune" });
  expect(box).toHaveProperty("indeterminate", true);
  fireEvent.click(screen.getByText("Prune"));
  expect(onChange).toHaveBeenLastCalledWith(true);

  rerender(boxes(true));
  expect(box).toHaveProperty("indeterminate", false);
  expect(box).toHaveProperty("checked", true);
  fireEvent.click(box);
  expect(onChange).toHaveBeenLastCalledWith(false);
});
