import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { Measure } from "./measure";

afterEach(cleanup);

const filled = (value: number | undefined, max: number) => {
  const { container } = render(
    <Measure value={value} max={max}>
      12m
    </Measure>,
  );
  const width = container.querySelector<HTMLElement>("[aria-hidden] > span")
    ?.style.width;
  cleanup();
  return width;
};

test("the track holds the value's share of the largest, never past it, and nothing under 4%", () => {
  expect(filled(50, 200)).toBe("25%");
  expect(filled(300, 200)).toBe("100%");
  expect(filled(8, 200)).toBe("4%");
  expect(filled(7, 200)).toBeUndefined();
  expect(filled(undefined, 200)).toBeUndefined();
  expect(filled(0, 0)).toBeUndefined();
});

test("the figure stands in words beside the track", () => {
  render(
    <Measure value={1} max={2}>
      12m
    </Measure>,
  );
  expect(screen.getByText("12m")).toBeTruthy();
});
